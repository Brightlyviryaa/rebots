//! One request to a memory service, limited in time and size. Mirrors
//! `packages/adapters/src/memory/memory-http.ts`.

use std::net::IpAddr;
use std::time::Duration;

use http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, USER_AGENT};
use http::{HeaderMap, HeaderValue, Method};
use rakazo_core::egress::Proxies;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::LATE;
use rakazo_core::hosts::{is_cloud_metadata_address, is_link_local_address, is_non_public_ip};
use rakazo_core::js::json_text;
use rakazo_core::upstream::client;
use rakazo_mcp::answer::{Answer, text_of};
use rakazo_mcp::failure::{of_type, said, wrong_address};
use rakazo_mcp::message::json;
use rakazo_mcp::remote::{Asked, Remote, Waits, header_value, place, send};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};
use url::Url;

use crate::Outside;
use crate::place::Way;

const MOST_BYTES: usize = 1024 * 1024;

pub struct Request<'a> {
    pub method: Method,
    pub url: String,
    pub headers: HeaderMap,
    pub body: Option<Value>,
    /// The service, where its answer is read.
    pub reads: Option<&'a str>,
}

/// Why a request came to nothing.
#[derive(Debug)]
pub enum Refusal {
    Status(u16),
    /// It could not be sent, or its answer not be read.
    Lost(Failure),
}

impl Refusal {
    /// The status or what went wrong.
    pub fn said(&self) -> String {
        match self {
            Self::Status(status) => status.to_string(),
            Self::Lost(failure) => said(failure),
        }
    }
}

pub fn late() -> Failure {
    Failure::named(LATE, "The operation was aborted due to timeout")
}

/// The header that signs a request in. An empty key is none.
pub fn bearer(key: &str) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    if !key.is_empty() {
        headers.insert(AUTHORIZATION, secret(&format!("Bearer {key}"))?);
    }
    Ok(headers)
}

/// The header of a service that has its own.
pub fn keyed(name: &'static str, key: &str) -> Result<HeaderMap, Failure> {
    let header = (HeaderName::from_static(name), secret(key)?);
    Ok(HeaderMap::from_iter([header]))
}

fn secret(value: &str) -> Result<HeaderValue, Failure> {
    let mut value = header_value(value)?;
    value.set_sensitive(true);
    Ok(value)
}

/// Lets through only addresses of this network.
fn near_only(_: &str, addresses: &[IpAddr]) -> Result<(), &'static str> {
    let is_near = |address: &IpAddr| {
        let name = address.to_string();
        is_non_public_ip(*address)
            && !is_cloud_metadata_address(&name)
            && !is_link_local_address(&name)
    };
    if addresses.is_empty() {
        return Err("Private fetch URL did not resolve to any address");
    }
    match addresses.iter().all(is_near) {
        true => Ok(()),
        false => Err("Private fetch URL resolved to a non-private address"),
    }
}

/// Sends a request the way its server is reached, and follows no answer elsewhere.
async fn sent(outside: &Outside, way: Way, mut asked: Asked) -> Result<Answer, Failure> {
    let network = &outside.network;
    match way {
        Way::Public => {
            let mut network = network.clone();
            network.allow_private = false;
            Remote::new(network, Waits::default()).ask_at(asked).await
        }
        Way::Near => {
            let connector = network.trust.connector(Proxies::default(), Some(near_only));
            let host = place(&asked.url);
            let answer = send(&client(connector), asked, Waits::default()).await;
            let answer = answer.map_err(|unanswered| {
                Failure::new(format!("Could not reach {host}: {}", unanswered.detail))
            })?;
            match answer.status.is_redirection() {
                true => Err(Failure::new("Private fetch redirects are not allowed")),
                false => Ok(answer),
            }
        }
        Way::Plain => {
            let agent = HeaderValue::from_static("node");
            asked.headers.entry(USER_AGENT).or_insert(agent);
            let answer = send(&outside.plain, asked, Waits::default()).await;
            let answer = answer.map_err(|unanswered| unanswered.failure())?;
            match answer.status.as_u16() {
                301 | 302 | 303 | 307 | 308 => Err(of_type("fetch failed")),
                _ => Ok(answer),
            }
        }
    }
}

async fn read(mut answer: Answer, service: &str) -> Result<Value, Failure> {
    let too_large = || Failure::new(format!("{service} response is too large."));
    let length = answer.header(CONTENT_LENGTH).and_then(|it| it.parse().ok());
    if length.is_some_and(|length: usize| length > MOST_BYTES) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    loop {
        let piece = answer.body.next().await;
        let Some(piece) = piece.map_err(|_| of_type("terminated"))? else {
            break;
        };
        if body.len() + piece.len() > MOST_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&piece);
    }
    json(&text_of(&body))
}

/// Asks once. The answer's body is null where nobody reads it.
pub async fn ask(
    outside: &Outside,
    way: Way,
    request: Request<'_>,
    until: Instant,
) -> Result<Value, Refusal> {
    let lost = Refusal::Lost;
    let url = Url::parse(&request.url).map_err(|_| lost(wrong_address()))?;
    let mut headers = request.headers;
    if request.body.is_some() {
        let json = HeaderValue::from_static("application/json");
        headers.insert(CONTENT_TYPE, json);
    }
    let host = place(&url);
    let asked = Asked {
        method: request.method,
        url,
        headers,
        body: request.body.map(|body| json_text(&body).into()),
    };
    let answer = timeout_at(until, sent(outside, way, asked)).await;
    let answer = answer.unwrap_or_else(|_| {
        Err(match way {
            Way::Plain => late(),
            _ => Failure::new(format!("Could not reach {host}: {}", late())),
        })
    });
    let answer = answer.map_err(lost)?;
    if !answer.is_ok() {
        return Err(Refusal::Status(answer.status.as_u16()));
    }
    let Some(service) = request.reads else {
        return Ok(Value::Null);
    };
    let read = timeout_at(until, read(answer, service)).await;
    read.unwrap_or_else(|_| Err(late())).map_err(lost)
}

/// When a request that begins now has to be over.
pub fn within(seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(seconds)
}
