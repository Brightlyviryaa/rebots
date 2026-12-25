//! The caller's address. Mirrors `apps/api/src/http/client-ip.ts`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use futures_util::future::join_all;
use http::HeaderMap;
use http::header::HeaderName;
use rakazo_core::headers::joined;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Loopback and every network this process has an interface on. In Compose those are the stack's
/// own networks. Bot computers sit on networks the API is never attached to, so they cannot vouch
/// for an address.
const LOCAL_NETWORKS: &str = "local-networks";
/// A `TRUSTED_PROXIES` that believes no forwarded header.
const NO_PROXIES: &str = "none";
const HOST_TTL: Duration = Duration::from_secs(30);

/// What an unset `TRUSTED_PROXIES` trusts. In a container, its own networks are the stack's; on a
/// host they can be a whole LAN of direct clients, so only loopback is trusted.
fn default_proxies() -> Vec<String> {
    let contained = Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists();
    if contained {
        vec![LOCAL_NETWORKS.into()]
    } else {
        vec!["127.0.0.1".into(), "::1".into()]
    }
}

/// Addresses that share their first bits.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    base: IpAddr,
    bits: u8,
}

impl Range {
    fn holds(self, address: IpAddr) -> bool {
        match (self.base, address) {
            (IpAddr::V4(base), IpAddr::V4(address)) => {
                let shift = 32 - u32::from(self.bits);
                let differ = base.to_bits() ^ address.to_bits();
                differ.checked_shr(shift).unwrap_or(0) == 0
            }
            (IpAddr::V6(base), IpAddr::V6(address)) => {
                let shift = 128 - u32::from(self.bits);
                let differ = base.to_bits() ^ address.to_bits();
                differ.checked_shr(shift).unwrap_or(0) == 0
            }
            _ => false,
        }
    }
}

enum Proxy {
    Range(Range),
    Host(String),
}

fn proxy(entry: &str) -> Option<Proxy> {
    let (address, bits) = match entry.split_once('/') {
        Some((address, bits)) => (address, Some(bits)),
        None => (entry, None),
    };
    if let Ok(base) = address.parse::<IpAddr>() {
        let most = if base.is_ipv4() { 32 } else { 128 };
        let bits = match bits {
            Some(bits) if bits.bytes().all(|digit| digit.is_ascii_digit()) => bits.parse().ok()?,
            Some(_) => return None,
            None => most,
        };
        return (bits <= most).then_some(Proxy::Range(Range { base, bits }));
    }
    let inner = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-');
    let edge = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
    let bytes = entry.as_bytes();
    let host = bits.is_none()
        && bytes.iter().copied().all(inner)
        && edge(bytes.first())
        && edge(bytes.last());
    host.then(|| Proxy::Host(entry.to_owned()))
}

fn local_networks() -> Result<Vec<Range>, String> {
    let interfaces = if_addrs::get_if_addrs()
        .map_err(|error| format!("could not list this machine's networks: {error}"))?;
    let ranges = interfaces
        .into_iter()
        .map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(address) => Range {
                base: address.ip.into(),
                bits: address.prefixlen,
            },
            if_addrs::IfAddr::V6(address) => Range {
                base: address.ip.into(),
                bits: address.prefixlen,
            },
        });
    Ok(ranges.collect())
}

#[derive(Default)]
struct Resolved {
    at: Option<Instant>,
    addresses: HashMap<String, Vec<IpAddr>>,
}

pub struct ClientIp {
    header: HeaderName,
    ranges: Vec<Range>,
    hosts: Vec<String>,
    resolved: Mutex<Resolved>,
}

impl ClientIp {
    /// `proxies` are the reverse proxies allowed to report the caller in `header`: IPs, CIDR
    /// ranges, or hostnames.
    pub fn new(proxies: Vec<String>, header: HeaderName) -> Result<Self, String> {
        let proxies = if proxies.is_empty() {
            default_proxies()
        } else {
            proxies
        };
        let mut ranges = Vec::new();
        let mut hosts = Vec::new();
        for entry in proxies {
            match entry.as_str() {
                NO_PROXIES => {}
                LOCAL_NETWORKS => ranges.extend(local_networks()?),
                _ => match proxy(&entry) {
                    Some(Proxy::Range(range)) => ranges.push(range),
                    Some(Proxy::Host(host)) => hosts.push(host),
                    None => {
                        return Err(format!(
                            "TRUSTED_PROXIES entry is not an IP, CIDR range, or hostname: {entry}"
                        ));
                    }
                },
            }
        }
        Ok(Self {
            header,
            ranges,
            hosts,
            resolved: Mutex::default(),
        })
    }

    pub fn header(&self) -> &HeaderName {
        &self.header
    }

    /// The addresses the trusted hostnames have now. One caller looks them up for all.
    async fn host_addresses(&self) -> Vec<IpAddr> {
        if self.hosts.is_empty() {
            return Vec::new();
        }
        let mut resolved = self.resolved.lock().await;
        if resolved.at.is_none_or(|at| at.elapsed() >= HOST_TTL) {
            let lookups = self.hosts.iter().map(|host| async move {
                let found = tokio::net::lookup_host((host.as_str(), 0)).await.ok()?;
                let addresses: Vec<IpAddr> =
                    found.map(|address| address.ip().to_canonical()).collect();
                Some((host.clone(), addresses))
            });
            // A failed lookup keeps the last answer instead of untrusting a proxy mid-deploy.
            let found = join_all(lookups).await;
            resolved.addresses.extend(found.into_iter().flatten());
            resolved.at = Some(Instant::now());
        }
        resolved.addresses.values().flatten().copied().collect()
    }

    /// The socket's peer is the answer unless it is a trusted proxy. Only then is the forwarded
    /// header read, right to left, skipping trusted hops, so a caller cannot choose its own
    /// address by sending the header.
    pub async fn resolve(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.to_canonical();
        let hosts = self.host_addresses().await;
        let trusted = |address: IpAddr| {
            self.ranges.iter().any(|range| range.holds(address)) || hosts.contains(&address)
        };
        let forwarded = joined(headers, &self.header).filter(|chain| !chain.is_empty());
        let Some(chain) = forwarded.filter(|_| trusted(peer)) else {
            return peer;
        };
        let mut first = peer;
        for hop in chain.rsplit(',') {
            match hop_address(hop) {
                // A malformed chain is not evidence of anything; the hop this server saw is.
                None => return peer,
                Some(hop) if !trusted(hop) => return hop,
                Some(hop) => first = hop,
            }
        }
        first
    }
}

/// An address, with brackets and a trailing port stripped.
fn hop_address(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let address = if let Some(rest) = text.strip_prefix('[') {
        let (address, port) = rest.split_once(']')?;
        let digits =
            |port: &str| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
        if !port.is_empty() && !port.strip_prefix(':').is_some_and(digits) {
            return None;
        }
        address
    } else {
        match text.split_once(':') {
            Some((address, port))
                if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                if address.parse::<std::net::Ipv4Addr>().is_ok() {
                    address
                } else {
                    text
                }
            }
            _ => text,
        }
    };
    Some(address.parse::<IpAddr>().ok()?.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn resolver(proxies: &[&str]) -> ClientIp {
        let proxies = proxies.iter().map(|&proxy| proxy.to_owned()).collect();
        ClientIp::new(proxies, HeaderName::from_static("x-forwarded-for")).unwrap()
    }

    async fn told(resolver: &ClientIp, peer: &str, chain: &[&'static str]) -> String {
        let mut headers = HeaderMap::new();
        for part in chain {
            headers.append("x-forwarded-for", HeaderValue::from_static(part));
        }
        let address = resolver.resolve(peer.parse().unwrap(), &headers).await;
        address.to_string()
    }

    #[tokio::test]
    async fn believes_only_what_trusted_hops_report() {
        let one = resolver(&["10.0.0.0/8", "::1"]);
        // Someone who is no proxy cannot choose their address.
        assert_eq!(told(&one, "9.9.9.9", &["1.1.1.1"]).await, "9.9.9.9");
        assert_eq!(told(&one, "10.0.0.2", &[]).await, "10.0.0.2");
        // What the caller sent itself stands left of what the proxies saw.
        let spoofed = ["6.6.6.6", "8.8.8.8, 10.1.1.1"];
        assert_eq!(told(&one, "::ffff:10.0.0.2", &spoofed).await, "8.8.8.8");
        let all_trusted = ["10.3.3.3, 10.4.4.4"];
        assert_eq!(told(&one, "::1", &all_trusted).await, "10.3.3.3");
        assert_eq!(told(&one, "::1", &["8.8.8.8, unknown"]).await, "::1");
        let ports = ["[2001:DB8::5]:443, 10.0.0.9:80"];
        assert_eq!(told(&one, "::1", &ports).await, "2001:db8::5");
        assert_eq!(told(&resolver(&["none"]), "::1", &["8.8.8.8"]).await, "::1");
        assert_eq!(
            told(&resolver(&["0.0.0.0/0"]), "9.9.9.9", &["::1"]).await,
            "::1"
        );
        let named = resolver(&["localhost"]);
        assert_eq!(told(&named, "127.0.0.1", &["8.8.8.8"]).await, "8.8.8.8");
    }

    #[test]
    fn refuses_entries_that_name_nothing() {
        for entry in [
            "10.0.0.0/33",
            "10.0.0.0/8/1",
            "proxy/8",
            "-proxy",
            "a b",
            "::1/x",
            "",
        ] {
            let header = HeaderName::from_static("x-forwarded-for");
            assert!(
                ClientIp::new(vec![entry.into()], header).is_err(),
                "{entry}"
            );
        }
    }
}
