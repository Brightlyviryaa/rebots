//! Connections to services outside: through the operator's proxy where one is set, and only to
//! addresses the caller lets through. Mirrors `packages/adapters/src/network/`.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http::Uri;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tower_service::Service;
use url::Url;

use crate::hosts::{
    address, is_cloud_metadata_host, is_link_local_address, is_non_public_ip, normalize,
};
use crate::js::{is_space, trim};
use crate::logging::error_code;
use crate::sites::is_public_suffix;
use crate::upstream::KEEPALIVE;

/// How long each address of a host with several gets before the next is tried.
const ATTEMPT: Duration = Duration::from_secs(2);
/// How long the whole way to a service may take, where nothing else is said.
pub const CONNECT: Duration = Duration::from_secs(30);
/// The longest head a proxy answers a request for a tunnel with.
const MAX_HEAD: usize = 16 * 1024;
const BY_NAME: &str = "RAKAZO_PROXY_CONNECT_BY_HOSTNAME_HOSTS";

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A destination that must not be asked, and why.
#[derive(Debug)]
pub struct Refused {
    pub host: String,
    pub reason: &'static str,
}

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason)
    }
}

impl std::error::Error for Refused {}

/// An address that did not take the connection.
#[derive(Debug)]
pub struct Unreached {
    pub address: SocketAddr,
    error: io::Error,
}

impl fmt::Display for Unreached {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = error_code(&self.error);
        write!(formatter, "connect {code} {}", at(&self.address))
    }
}

impl std::error::Error for Unreached {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// An address as Node writes it, without the brackets of IPv6.
fn at(address: &SocketAddr) -> String {
    format!("{}:{}", address.ip(), address.port())
}

/// No way to the service was open in time.
#[derive(Debug)]
pub struct TooSlow {
    host: String,
    port: u16,
    limit: Duration,
}

impl fmt::Display for TooSlow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let limit = self.limit.as_millis();
        let Self { host, port, .. } = self;
        write!(
            formatter,
            "Connect Timeout Error (attempted address: {host}:{port}, timeout: {limit}ms)"
        )
    }
}

impl std::error::Error for TooSlow {}

/// Says why none of a host's addresses may be connected to.
pub type Check = fn(&str, &[IpAddr]) -> Result<(), &'static str>;

fn models(addresses: &[IpAddr]) -> Result<(), &'static str> {
    if addresses.is_empty() {
        return Err("Model server did not resolve to an address");
    }
    let is_metadata = |address: &IpAddr| is_cloud_metadata_host(&address.to_string());
    if addresses.iter().any(is_metadata) {
        return Err("Model server hostname resolved to a blocked metadata address");
    }
    Ok(())
}

/// Lets through what a model server of the operator's own network may be on.
pub fn private_models(_: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    models(addresses)?;
    let is_outside = |address: &IpAddr| {
        !is_non_public_ip(*address) || is_link_local_address(&address.to_string())
    };
    if addresses.iter().any(is_outside) {
        return Err("Local model server hostname resolved outside the private network");
    }
    Ok(())
}

/// Lets a model provider's public addresses through, and nothing on this server's own network.
pub fn public_models(_: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    models(addresses)?;
    if addresses.iter().copied().any(is_non_public_ip) {
        return Err("Public model server hostname resolved to a private address");
    }
    Ok(())
}

/// Lets through what anybody can reach, for an address that a person, a model or a page gave.
pub fn public_pages(_: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    // What a proxy that answers names itself gives out in their place.
    let is_stand_in = |address: &IpAddr| match address {
        IpAddr::V4(address) => matches!(address.octets(), [198, 18 | 19, ..]),
        IpAddr::V6(_) => false,
    };
    if addresses.iter().any(is_stand_in) {
        return Err(
            "URL resolves to a private address. Answers in 198.18.0.0/15 usually come from a proxy's Fake-IP DNS; set it to return real addresses.",
        );
    }
    if addresses.is_empty() || addresses.iter().copied().any(is_non_public_ip) {
        return Err("URL resolves to a private address");
    }
    Ok(())
}

/// A name in a list of hosts, for itself or for all under it.
#[derive(Debug, PartialEq)]
struct Named {
    under: bool,
    host: String,
}

impl Named {
    /// One the operator lets the proxy look up by name.
    fn trusted(given: &str) -> Result<Option<Self>, String> {
        let lower = trim(given).to_lowercase();
        let entry = lower.strip_suffix('.').unwrap_or(&lower);
        if entry.is_empty() {
            return Ok(None);
        }
        if entry == "*" {
            return Err(format!(
                "{BY_NAME} rejects \"*\": list the hosts to tunnel by name"
            ));
        }
        let (under, name) = match entry.strip_prefix("*.") {
            Some(rest) => (true, rest),
            None => (false, entry),
        };
        let name = name.strip_suffix('.').unwrap_or(name);
        let allowed = |letter: char| {
            letter.is_ascii_lowercase()
                || letter.is_ascii_digit()
                || matches!(letter, '.' | '-' | '\u{80}'..='\u{ffff}')
        };
        let ascii = name.chars().all(allowed).then(|| {
            let url = Url::parse(&format!("http://{name}/")).ok()?;
            Some(url.domain()?.to_owned())
        });
        let is_label = |label: &str| {
            (1..=63).contains(&label.len()) && !label.starts_with('-') && !label.ends_with('-')
        };
        let ascii = ascii.flatten().filter(|host| {
            host.len() <= 253 && host.split('.').all(is_label) && address(host).is_none()
        });
        let given = trim(given);
        let Some(host) = ascii else {
            return Err(format!("{BY_NAME} has an invalid host pattern \"{given}\""));
        };
        if is_public_suffix(&host) {
            return Err(format!(
                "{BY_NAME} rejects \"{given}\": a public suffix matches hosts the operator did not name"
            ));
        }
        Ok(Some(Self { under, host }))
    }

    fn covers(&self, host: &str) -> bool {
        match host.strip_suffix(self.host.as_str()) {
            Some("") => !self.under,
            Some(rest) => self.under && rest.ends_with('.'),
            None => false,
        }
    }
}

/// A host that is reached without the proxy.
#[derive(Debug, PartialEq)]
struct Direct {
    /// Nothing stands for every host.
    host: Option<String>,
    port: Option<u16>,
    /// Only the names under it.
    under: bool,
}

impl Direct {
    fn read(entry: &str) -> Self {
        let bare = |host: &str| {
            let inner = host.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
            inner.unwrap_or(host).to_owned()
        };
        let split = entry.rsplit_once(':').filter(|(host, port)| {
            let one = !host.contains(':') || (host.starts_with('[') && host.ends_with(']'));
            one && !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
        });
        let (host, port) = match split {
            Some((host, port)) => (bare(host), port.parse().ok().filter(|port| *port != 0)),
            None => (bare(entry), None),
        };
        let host = host.to_lowercase();
        let named = host.strip_prefix("*.").or_else(|| host.strip_prefix('.'));
        let named = named.unwrap_or(&host);
        let named = named.strip_suffix('.').unwrap_or(named);
        Self {
            under: host.starts_with('*'),
            host: (host != "*").then(|| named.to_owned()),
            port,
        }
    }

    fn covers(&self, host: &str, port: u16) -> bool {
        if self.port.is_some_and(|own| own != port) {
            return false;
        }
        let Some(own) = &self.host else {
            return true;
        };
        match host.strip_suffix(own.as_str()) {
            Some("") => !self.under,
            Some(rest) => rest.ends_with('.'),
            None => false,
        }
    }
}

/// The operator's proxies, as `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` name them.
#[derive(Debug, Default)]
pub struct Proxies {
    http: Option<Url>,
    https: Option<Url>,
    direct: Vec<Direct>,
    by_name: Vec<Named>,
}

impl Proxies {
    pub fn from_env(env: Env) -> Result<Self, String> {
        let either = |lower: &str, upper: &str| env(lower).or_else(|| env(upper));
        let proxy = |given: Option<String>| -> Result<Option<Url>, String> {
            let Some(given) = given.filter(|given| !given.is_empty()) else {
                return Ok(None);
            };
            let url = Url::parse(&given).ok();
            let url = url.filter(|url| matches!(url.scheme(), "http" | "https"));
            url.map(Some)
                .ok_or_else(|| "Only HTTP proxies are supported".into())
        };
        let list = either("no_proxy", "NO_PROXY").unwrap_or_default();
        let direct = list.split(|letter| letter == ',' || is_space(letter));
        let named = env(BY_NAME).unwrap_or_default();
        let named: Result<Vec<_>, _> = named.split(',').map(Named::trusted).collect();
        let http = proxy(either("http_proxy", "HTTP_PROXY"))?;
        Ok(Self {
            https: proxy(either("https_proxy", "HTTPS_PROXY"))?.or_else(|| http.clone()),
            http,
            direct: direct
                .filter(|entry| !entry.is_empty())
                .map(Direct::read)
                .collect(),
            by_name: named?.into_iter().flatten().collect(),
        })
    }

    /// The proxies Node's own `fetch` uses, which it only does when asked to.
    pub fn of_node(env: Env) -> Result<Self, String> {
        let options = env("NODE_OPTIONS").unwrap_or_default();
        let asked = options
            .split(is_space)
            .any(|flag| flag == "--use-env-proxy");
        if asked || env("NODE_USE_ENV_PROXY").as_deref() == Some("1") {
            Self::from_env(env)
        } else {
            Ok(Self::default())
        }
    }

    fn of(&self, secure: bool, host: &str, port: u16) -> Option<&Url> {
        let host = normalize(host);
        if self.direct.iter().any(|direct| direct.covers(&host, port)) {
            return None;
        }
        if secure { &self.https } else { &self.http }.as_ref()
    }

    fn sends_name(&self, secure: bool, host: &str) -> bool {
        let host = normalize(host);
        secure && self.by_name.iter().any(|named| named.covers(&host))
    }
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// An open way to a service.
pub struct Way(TokioIo<Box<dyn Io>>);

impl Connection for Way {
    fn connected(&self) -> Connected {
        Connected::new()
    }
}

impl Read for Way {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(context, buffer)
    }
}

impl Write for Way {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(context)
    }
}

type Failed = Box<dyn std::error::Error + Send + Sync>;

/// Connects to services outside.
#[derive(Clone)]
pub struct Egress {
    pub proxies: Arc<Proxies>,
    pub check: Option<Check>,
    /// How long a way to a service may take.
    pub limit: Duration,
    /// How a proxy that is itself behind HTTPS is spoken to.
    pub tls: Arc<rustls::ClientConfig>,
}

/// The addresses a name stands for, or the one it is.
pub async fn resolve(host: &str) -> io::Result<Vec<IpAddr>> {
    if let Some(address) = address(host) {
        return Ok(vec![address]);
    }
    // Test machines often cannot resolve names outside. A fake proxy never looks at the address.
    #[cfg(debug_assertions)]
    if let Some(fixed) = std::env::var("RAKAZO_TEST_RESOLVES_TO")
        .ok()
        .filter(|_| host != "localhost")
        .and_then(|fixed| fixed.parse().ok())
    {
        return Ok(vec![fixed]);
    }
    let found = tokio::net::lookup_host((host, 0)).await?;
    Ok(found.map(|found| found.ip()).collect())
}

async fn dial(addresses: &[IpAddr], port: u16) -> Result<TcpStream, Failed> {
    let mut first = None;
    for (index, address) in addresses.iter().enumerate() {
        let address = SocketAddr::new(*address, port);
        let connecting = TcpStream::connect(address);
        // The last address gets all the time that is left.
        let connected = if index + 1 == addresses.len() {
            connecting.await
        } else {
            let late = |_| Err(io::ErrorKind::TimedOut.into());
            timeout(ATTEMPT, connecting).await.unwrap_or_else(late)
        };
        match connected {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                let keepalive = socket2::TcpKeepalive::new().with_time(KEEPALIVE);
                socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive)?;
                return Ok(stream);
            }
            Err(error) => first = first.or(Some(Unreached { address, error })),
        }
    }
    Err(match first {
        Some(unreached) => unreached.into(),
        None => io::Error::from(io::ErrorKind::HostUnreachable).into(),
    })
}

/// Asks a proxy for a tunnel. Nothing else has been sent, so nothing may follow its answer yet.
async fn tunnel(stream: &mut dyn Io, authority: &str, proxy: &Url) -> Result<(), Failed> {
    let mut head = format!("CONNECT {authority} HTTP/1.1\r\nhost: {authority}\r\n");
    if !proxy.username().is_empty() {
        let plain = |part: &str| {
            percent_encoding::percent_decode_str(part)
                .decode_utf8_lossy()
                .into_owned()
        };
        let user = plain(proxy.username());
        let word = plain(proxy.password().unwrap_or_default());
        let sign_in = STANDARD.encode(format!("{user}:{word}"));
        head.push_str(&format!("proxy-authorization: Basic {sign_in}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.flush().await?;
    let mut answer = Vec::with_capacity(256);
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() >= MAX_HEAD {
            return Err("The proxy's answer is too long".into());
        }
        answer.push(stream.read_u8().await?);
    }
    let line = answer.split(|byte| *byte == b'\r').next();
    let status = line.and_then(|line| std::str::from_utf8(line).ok()?.split(' ').nth(1));
    let status = status.unwrap_or_default();
    if status == "200" {
        return Ok(());
    }
    Err(format!("Proxy response ({status}) !== 200 when HTTP Tunneling").into())
}

impl Egress {
    async fn connect(self, uri: Uri) -> Result<Way, Failed> {
        let host = uri.host().ok_or("The address has no host")?;
        let secure = uri.scheme_str() == Some("https");
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let proxy = self.proxies.of(secure, bare, port);
        // A proxy may resolve a name only where nothing needs its address checked.
        let addresses = match (proxy, self.check) {
            (Some(_), None) => Vec::new(),
            _ => resolve(bare).await?,
        };
        if let Some(check) = self.check {
            check(bare, &addresses).map_err(|reason| Refused {
                host: bare.into(),
                reason,
            })?;
        }
        let Some(proxy) = proxy else {
            let stream = dial(&addresses, port).await?;
            return Ok(Way(TokioIo::new(Box::new(stream))));
        };
        let named = self.check.is_none() || self.proxies.sends_name(secure, bare);
        let authority = match addresses.first().filter(|_| !named) {
            Some(address) => SocketAddr::new(*address, port).to_string(),
            None => format!("{host}:{port}"),
        };
        let near = proxy.host_str().unwrap_or_default();
        let near = near.trim_start_matches('[').trim_end_matches(']');
        let near_port = proxy.port_or_known_default().unwrap_or(80);
        let addresses = match address(near) {
            Some(address) => vec![address],
            None => tokio::net::lookup_host((near, 0))
                .await?
                .map(|found| found.ip())
                .collect(),
        };
        let stream = dial(&addresses, near_port).await?;
        let mut stream: Box<dyn Io> = if proxy.scheme() == "https" {
            let name = ServerName::try_from(near.to_owned())?;
            let tls = TlsConnector::from(self.tls.clone());
            Box::new(tls.connect(name, stream).await?)
        } else {
            Box::new(stream)
        };
        tunnel(&mut *stream, &authority, proxy).await?;
        Ok(Way(TokioIo::new(stream)))
    }
}

impl Service<Uri> for Egress {
    type Response = Way;
    type Error = Failed;
    type Future = Pin<Box<dyn Future<Output = Result<Way, Failed>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Failed>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let egress = self.clone();
        let limit = self.limit;
        let late = TooSlow {
            host: uri.host().unwrap_or_default().to_owned(),
            port: uri
                .port_u16()
                .unwrap_or(if uri.scheme_str() == Some("https") {
                    443
                } else {
                    80
                }),
            limit,
        };
        Box::pin(async move {
            match timeout(limit, egress.connect(uri)).await {
                Ok(connected) => connected,
                Err(_) => Err(late.into()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxies(given: &[(&str, &str)]) -> Result<Proxies, String> {
        let env = |name: &str| {
            let found = given.iter().find(|(own, _)| *own == name);
            found.map(|(_, value)| (*value).to_owned())
        };
        Proxies::from_env(&env)
    }

    #[test]
    fn only_hosts_outside_the_list_go_through_the_proxy() {
        let list = "localhost,.corp.test, *.lan.test example.com:8443,[::1]:80,::2";
        let given = [("HTTPS_PROXY", "http://proxy:3128"), ("NO_PROXY", list)];
        let proxies = proxies(&given).unwrap();
        let through = |host: &str, port| proxies.of(true, host, port).is_some();
        assert!(through("api.test", 443));
        assert!(!through("localhost", 443) && !through("a.localhost.", 443));
        assert!(!through("corp.test", 443) && !through("A.corp.test", 443));
        assert!(through("lan.test", 443) && !through("a.lan.test", 443));
        assert!(through("example.com", 443) && !through("example.com", 8443));
        assert!(!through("::1", 80) && through("::1", 443) && !through("::2", 443));
        assert!(proxies.of(false, "api.test", 80).is_none());
        let everywhere = self::proxies(&[("https_proxy", "http://p"), ("no_proxy", "a,*")]);
        assert!(everywhere.unwrap().of(true, "api.test", 443).is_none());
    }

    #[test]
    fn a_proxy_looks_up_only_the_names_it_is_trusted_with() {
        let named = |list: &str| proxies(&[(BY_NAME, list)]);
        let listed = named("api.test, *.Example.com.").unwrap();
        assert!(listed.sends_name(true, "api.test") && !listed.sends_name(false, "api.test"));
        assert!(listed.sends_name(true, "a.example.com"));
        assert!(!listed.sends_name(true, "example.com"));
        for wrong in [
            "*",
            "*.com",
            "co.uk",
            "example.com:443",
            "1.2.3.4",
            "a_b.test",
        ] {
            assert!(named(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_public_addresses_serve_a_public_name() {
        let check = |address: &str| public_models("a.test", &[address.parse().unwrap()]);
        assert!(check("93.184.216.34").is_ok());
        for near in ["127.0.0.1", "10.0.0.8", "169.254.169.254", "::1", "fd00::1"] {
            assert!(check(near).is_err(), "{near}");
        }
        assert!(public_models("a.test", &[]).is_err());
        let check = |address: &str| private_models("a.test", &[address.parse().unwrap()]);
        assert!(check("10.0.0.8").is_ok() && check("::1").is_ok());
        for far in ["93.184.216.34", "169.254.169.254", "169.254.1.1", "fe80::1"] {
            assert!(check(far).is_err(), "{far}");
        }
    }
}
