//! Where a screen is, as the API's authority names it, and how to reach it.

use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::header::{HOST, ORIGIN};
use http::{HeaderMap, HeaderName, HeaderValue, Request, Response, Uri};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower_service::Service;

use crate::host::is_localhost_or_loopback;
use crate::server::App;
use rakazo_core::body::{Body, BoxError, OwnedTask};

const TUNNEL_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const REACHABLE_TIMEOUT: Duration = Duration::from_secs(1);
/// How much of a tunnel's traffic waits in memory, each way, before its sender is held back.
const TUNNEL_BUFFER: usize = 64 * 1024;

/// All the computer gets of a browser's request. Anything else, such as credentials an access
/// proxy in front of this server expects, stays here.
const FORWARDED: [&str; 20] = [
    "accept",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "connection",
    "content-length",
    "content-type",
    "if-modified-since",
    "if-none-match",
    "if-range",
    "origin",
    "pragma",
    "range",
    "sec-websocket-extensions",
    "sec-websocket-key",
    "sec-websocket-protocol",
    "sec-websocket-version",
    "transfer-encoding",
    "upgrade",
    "user-agent",
];
/// Headers the authority may never set: they would change where or how the request is read.
const REFUSED: [&str; 6] = [
    "host",
    "connection",
    "upgrade",
    "transfer-encoding",
    "content-length",
    "proxy-authorization",
];

#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub secure: bool,
    pub hostname: String,
    pub port: u16,
    pub path: String,
    pub interactive: bool,
    /// The encrypted tunnel the screen is reached through; `headers` then authenticate it.
    pub tunnel: Option<String>,
    /// The provider's own credentials.
    pub headers: HeaderMap,
}

fn provider_headers(value: Option<&Value>) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    let Some(value) = value else {
        return Some(headers);
    };
    for (name, value) in value.as_object()? {
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        if REFUSED.contains(&name.as_str()) {
            return None;
        }
        let mut value = HeaderValue::from_str(value.as_str()?).ok()?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    Some(headers)
}

/// A provider's tunnel is encrypted; only one on this machine may be plain.
fn tunnel_url(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    let allowed = url.scheme() == "wss"
        || (url.scheme() == "ws" && url.host_str().is_some_and(is_localhost_or_loopback));
    allowed.then(|| url.to_string())
}

impl Target {
    /// Accepts only a complete, well-formed answer.
    pub fn parse(value: &Value) -> Option<Self> {
        let text = |name: &str| value.get(name).and_then(Value::as_str);
        let hostname = text("hostname").filter(|host| {
            !host.is_empty() && !host.contains(|c: char| c.is_whitespace() || c == '/')
        })?;
        let path =
            text("path").filter(|path| path.starts_with('/') && !path.contains(['\r', '\n']))?;
        let port = value.get("port")?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked whole and in range"
        )]
        let port = port
            .as_f64()
            .filter(|port| port.fract() == 0.0 && (1.0..=65_535.0).contains(port))?
            as u16;
        Some(Self {
            secure: match text("protocol")? {
                "https:" => true,
                "http:" => false,
                _ => return None,
            },
            hostname: hostname.to_owned(),
            port,
            path: path.to_owned(),
            interactive: value.get("interactive")?.as_bool()?,
            tunnel: match value.get("tunnel") {
                None => None,
                Some(tunnel) => Some(tunnel_url(tunnel.as_str()?)?),
            },
            headers: provider_headers(value.get("headers"))?,
        })
    }

    /// Whether a recheck still names the screen that is open. A rotated credential is not a move.
    pub fn is_same_screen(&self, other: &Self) -> bool {
        self.secure == other.secure
            && self.hostname == other.hostname
            && self.port == other.port
            && self.path == other.path
            && self.tunnel == other.tunnel
            && self.interactive == other.interactive
    }

    fn authority(&self) -> String {
        if self.hostname.contains(':') {
            format!("[{}]:{}", self.hostname, self.port)
        } else {
            format!("{}:{}", self.hostname, self.port)
        }
    }

    fn origin(&self) -> String {
        let (scheme, default) = if self.secure {
            ("https", 443)
        } else {
            ("http", 80)
        };
        if self.port == default {
            format!("{scheme}://{}", self.hostname)
        } else {
            format!("{scheme}://{}:{}", self.hostname, self.port)
        }
    }

    /// The headers for the computer. The provider's credentials replace the browser's, and the
    /// browser's Origin becomes the provider's, which some providers require of a socket.
    pub fn request_headers(&self, browser: &HeaderMap) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for name in FORWARDED {
            for value in browser.get_all(name) {
                headers.append(HeaderName::from_static(name), value.clone());
            }
        }
        if headers.contains_key(ORIGIN) {
            headers.remove(ORIGIN);
            if let Ok(origin) = HeaderValue::from_str(&self.origin()) {
                headers.insert(ORIGIN, origin);
            }
        }
        // A tunnel's headers authenticate the tunnel; the screen inside it never sees them.
        if self.tunnel.is_none() {
            for (name, value) in &self.headers {
                headers.insert(name, value.clone());
            }
        }
        if let Ok(host) = HeaderValue::from_str(&self.authority()) {
            headers.insert(HOST, host);
        }
        headers
    }

    /// Sends one request to the screen. The returned task, if any, carries its tunnel and must
    /// outlive the response.
    pub async fn send(
        &self,
        app: &App,
        mut request: Request<Body>,
    ) -> Result<(Response<Incoming>, Option<OwnedTask>), BoxError> {
        let Some(tunnel) = &self.tunnel else {
            let scheme = if self.secure { "https" } else { "http" };
            *request.uri_mut() = Uri::builder()
                .scheme(scheme)
                .authority(self.authority())
                .path_and_query(self.path.as_str())
                .build()?;
            return Ok((app.screens.request(request).await?, None));
        };
        *request.uri_mut() = Uri::builder().path_and_query(self.path.as_str()).build()?;
        let (stream, pump) = self.open_tunnel(app, tunnel).await?;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_buf_size(TUNNEL_BUFFER)
            .handshake(TokioIo::new(stream))
            .await?;
        // The tunnel's plain HTTP connection and its pump live and die together.
        let carrier = OwnedTask::spawn(async move {
            let _pump = pump;
            let _ = connection.with_upgrades().await;
            // After an upgrade the connection is done but its bytes still need the pump.
            std::future::pending::<()>().await;
        });
        let response = sender.send_request(request).await?;
        Ok((response, Some(carrier)))
    }

    async fn open_tunnel(
        &self,
        app: &App,
        tunnel: &str,
    ) -> Result<(DuplexStream, OwnedTask), BoxError> {
        let mut handshake = tunnel.into_client_request()?;
        for (name, value) in &self.headers {
            handshake.headers_mut().insert(name, value.clone());
        }
        let uri: Uri = tunnel.replacen("ws", "http", 1).parse()?;
        let mut connector = app.connector.clone();
        let socket = tokio::time::timeout(TUNNEL_HANDSHAKE_TIMEOUT, async {
            let stream = connector.call(uri).await?;
            let (socket, _) =
                tokio_tungstenite::client_async(handshake, TokioIo::new(stream)).await?;
            Ok::<_, BoxError>(socket)
        })
        .await??;
        let (near, far) = tokio::io::duplex(TUNNEL_BUFFER);
        let pump = OwnedTask::spawn(async move {
            let (mut to_tunnel, mut from_tunnel) = socket.split();
            let (mut reader, mut writer) = tokio::io::split(far);
            let up = async {
                let mut buffer = vec![0; TUNNEL_BUFFER / 4];
                while let Ok(read @ 1..) = reader.read(&mut buffer).await {
                    let Some(bytes) = buffer.get(..read) else {
                        break;
                    };
                    if to_tunnel
                        .send(Message::Binary(Bytes::copy_from_slice(bytes)))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                let _ = to_tunnel.close().await;
            };
            let down = async {
                while let Some(Ok(message)) = from_tunnel.next().await {
                    let bytes = match message {
                        Message::Binary(bytes) => bytes,
                        Message::Text(text) => text.into(),
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    if writer.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            };
            tokio::select! { () = up => {}, () = down => {} }
        });
        Ok((near, pump))
    }

    /// Whether the screen's computer accepts a connection at all; nothing is sent to it.
    pub async fn is_reachable(&self, app: &App) -> bool {
        match &self.tunnel {
            Some(tunnel) => self.open_tunnel(app, tunnel).await.is_ok(),
            None => {
                let connect = TcpStream::connect((self.hostname.as_str(), self.port));
                matches!(
                    tokio::time::timeout(REACHABLE_TIMEOUT, connect).await,
                    Ok(Ok(_))
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({ "protocol": "https:", "hostname": "screen.example", "port": 443, "path": "/x", "interactive": false })
    }

    #[test]
    fn accepts_only_a_complete_target() {
        assert!(Target::parse(&valid()).is_some());
        for (name, bad) in [
            ("protocol", json!("ftp:")),
            ("hostname", json!("a/b")),
            ("hostname", json!("")),
            ("hostname", json!("a b")),
            ("port", json!("443")),
            ("port", json!(0)),
            ("port", json!(65_536)),
            ("port", json!(1.5)),
            ("path", json!("x")),
            ("path", json!("/x\r\nHost: evil")),
            ("interactive", json!("true")),
            ("tunnel", json!("ws://tunnel.example")),
            ("tunnel", json!("https://tunnel.example")),
            ("tunnel", json!(null)),
            ("headers", json!(null)),
            ("headers", json!({ "Host": "evil" })),
            ("headers", json!({ "transfer-encoding": "chunked" })),
            ("headers", json!({ "x": "a\r\nb" })),
            ("headers", json!({ "x": 1 })),
        ] {
            let mut target = valid();
            target[name] = bad.clone();
            assert!(Target::parse(&target).is_none(), "{name}: {bad}");
        }
        for tunnel in [
            "wss://tunnel.example/x",
            "ws://127.0.0.1:9",
            "ws://localhost:9",
        ] {
            let mut target = valid();
            target["tunnel"] = json!(tunnel);
            assert!(Target::parse(&target).is_some(), "{tunnel}");
        }
    }

    #[test]
    fn gives_the_computer_only_the_providers_credentials() {
        let mut browser = HeaderMap::new();
        for (name, value) in [
            ("cookie", "app_session=private"),
            ("authorization", "Bearer browser"),
            ("host", "app.example"),
            ("origin", "https://app.example"),
            ("upgrade", "websocket"),
        ] {
            browser.insert(name, HeaderValue::from_static(value));
        }
        let mut value = valid();
        value["headers"] = json!({ "Cookie": "provider_auth=fake" });
        let headers = Target::parse(&value).unwrap().request_headers(&browser);
        assert_eq!(headers.len(), 4);
        assert_eq!(headers["cookie"], "provider_auth=fake");
        assert_eq!(headers["host"], "screen.example:443");
        assert_eq!(headers["origin"], "https://screen.example");

        value["tunnel"] = json!("wss://tunnel.example");
        let tunnelled = Target::parse(&value).unwrap().request_headers(&browser);
        assert!(!tunnelled.contains_key("cookie"));
    }
}
