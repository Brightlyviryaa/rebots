use std::time::Duration;

use bytes::{Bytes, BytesMut};
use http::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, LOCATION, USER_AGENT};
use http::{HeaderValue, Request, Uri};
use http_body_util::BodyExt;
use tokio::time::timeout;
use url::Url;

use crate::body::empty;
use crate::failure::Failure;
use crate::fetch::{LATE, REFUSED, failed};
use crate::hosts::is_blocked_hostname;
use crate::upstream::HttpClient;

const AGENT: &str = "Rakazo/0.1 (+https://github.com/elie222/rakazo)";
const TEXT: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5";

/// How an address is read.
pub struct Reading {
    /// What the first site is asked for, in place of a text.
    pub accept: Option<&'static str>,
    /// How long all of it may take.
    pub limit: Duration,
    pub most_bytes: usize,
    /// A longer answer is cut there, not refused.
    pub cut: bool,
    /// How often it may be sent on to another address.
    pub hops: usize,
    /// The only ports that may be asked.
    pub ports: Option<&'static [u16]>,
}

pub struct Page {
    /// Where it was found in the end.
    pub url: Url,
    pub body: Bytes,
}

fn refused(host: &str) -> Failure {
    Failure::named(REFUSED, "URL targets a private or internal host").with_code(host)
}

fn checked(address: &str, reading: &Reading) -> Result<Url, Failure> {
    let url = Url::parse(address).map_err(|_| Failure::new("URL is invalid"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::new("Only http: and https: URLs are allowed"));
    }
    if !url.username().is_empty() || url.password().is_some_and(|word| !word.is_empty()) {
        return Err(Failure::new("URL must not contain credentials"));
    }
    let port = url.port_or_known_default().unwrap_or_default();
    if reading.ports.is_some_and(|ports| !ports.contains(&port)) {
        return Err(Failure::new("URL port is not allowed"));
    }
    let host = url.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if is_blocked_hostname(host) {
        return Err(refused(host));
    }
    Ok(url)
}

async fn follow(client: &HttpClient, address: &str, reading: &Reading) -> Result<Page, Failure> {
    let mut url = checked(address, reading)?;
    let mut accept = reading.accept.unwrap_or(TEXT);
    let mut hops = reading.hops;
    loop {
        let mut request = Request::new(empty());
        let uri: Result<Uri, _> = url.as_str().parse();
        *request.uri_mut() = uri.map_err(|error| Failure::of(&error))?;
        let headers = [
            (USER_AGENT, AGENT),
            (ACCEPT, accept),
            (ACCEPT_ENCODING, "identity"),
        ];
        let headers = headers.map(|(name, value)| (name, HeaderValue::from_static(value)));
        request.headers_mut().extend(headers);
        let answer = client.request(request).await;
        let answer = answer.map_err(|error| failed(&error))?;
        let status = answer.status();
        if status.is_redirection() {
            hops = hops
                .checked_sub(1)
                .ok_or_else(|| Failure::new("Too many redirects"))?;
            let to = answer.headers().get(LOCATION);
            let to = to.ok_or_else(|| Failure::new("Redirect missing Location header"))?;
            let to: String = to.as_bytes().iter().copied().map(char::from).collect();
            let next = url.join(&to).map_err(|error| Failure::of(&error))?;
            let next = checked(next.as_str(), reading)?;
            if next.origin() != url.origin() {
                accept = TEXT;
            }
            url = next;
            continue;
        }
        if !status.is_success() {
            let why = format!("Request failed: HTTP {}", status.as_u16());
            return Err(Failure::named("WebHttpError", why).with_status(status.as_u16()));
        }
        let too_large = || Failure::new("Response is too large");
        let declared = answer.headers().get(CONTENT_LENGTH);
        let declared = declared.and_then(|length| length.to_str().ok()?.parse().ok());
        if !reading.cut && declared.is_some_and(|length: usize| length > reading.most_bytes) {
            return Err(too_large());
        }
        let mut body = answer.into_body();
        let mut read = BytesMut::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|error| Failure::of(&error))?;
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            let room = reading.most_bytes - read.len();
            if chunk.len() <= room {
                read.extend_from_slice(&chunk);
            } else if reading.cut {
                read.extend(chunk.iter().take(room));
            } else {
                return Err(too_large());
            }
            if reading.cut && read.len() == reading.most_bytes {
                break;
            }
        }
        return Ok(Page {
            url,
            body: read.freeze(),
        });
    }
}

/// Reads a public address and what it points to. `client` has to let through public addresses
/// only; that a host was refused is told by the failure's name, and which by its code.
pub async fn read(client: &HttpClient, address: &str, reading: &Reading) -> Result<Page, Failure> {
    let read = timeout(reading.limit, follow(client, address, reading));
    let late = |_| Failure::named(LATE, "The operation was aborted due to timeout");
    read.await.map_err(late)?
}
