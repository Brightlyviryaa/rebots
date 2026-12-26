//! Asking a provider over HTTP. Nothing follows where an answer points: the credential in the
//! request is only for the address it was made for.

use std::time::Duration;

use bytes::Bytes;
use http::header::{ACCEPT, CONTENT_TYPE, USER_AGENT};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri};
use rakazo_core::body::{empty, full};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{LATE, fetch};
use rakazo_core::js::json_text;
use rakazo_core::upstream::HttpClient;
use serde_json::Value;
use tokio::time::Instant;

pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

pub struct Asked<'a> {
    pub method: Method,
    pub url: &'a str,
    pub headers: HeaderMap,
    pub body: Option<Value>,
}

/// How much an answer may take.
#[derive(Clone, Copy)]
pub struct Limits {
    pub time: Duration,
    /// When whoever asks stops waiting.
    pub until: Option<Instant>,
    pub bytes: usize,
}

/// Whoever asked stopped waiting.
pub fn late() -> Failure {
    Failure::named(LATE, "The operation was aborted due to timeout")
}

pub fn is_over(until: Option<Instant>) -> bool {
    until.is_some_and(|until| until <= Instant::now())
}

/// Why a provider gave no answer, as `fetch` says it. A limit on time stays one.
pub fn unreached(failure: Failure) -> Failure {
    match failure.is(LATE) {
        true => failure,
        false => Failure::new("fetch failed").caused_by(failure),
    }
}

/// A header that logs do not show. It carries one byte a character.
pub fn header(name: &'static str, value: &str) -> Result<(HeaderName, HeaderValue), Failure> {
    let bytes: Result<Vec<u8>, _> = value.chars().map(u8::try_from).collect();
    let value = bytes.ok().map(|bytes| HeaderValue::from_bytes(&bytes));
    match value {
        Some(Ok(mut value)) => {
            value.set_sensitive(true);
            Ok((HeaderName::from_static(name), value))
        }
        _ => Err(Failure::new(format!("{name} cannot be sent as a header"))),
    }
}

/// Asks once.
pub async fn ask(client: &HttpClient, asked: Asked<'_>, limits: Limits) -> Result<Answer, Failure> {
    let left = limits
        .until
        .map(|until| until.saturating_duration_since(Instant::now()));
    let time = left.map_or(limits.time, |left| left.min(limits.time));
    if time.is_zero() {
        return Err(late());
    }
    let mut request = Request::new(match &asked.body {
        Some(body) => full(json_text(body)),
        None => empty(),
    });
    *request.method_mut() = asked.method;
    let url = asked.url.parse::<Uri>();
    *request.uri_mut() = url.map_err(|error| Failure::of(&error))?;
    let headers = request.headers_mut();
    *headers = asked.headers;
    let json = HeaderValue::from_static("application/json");
    if asked.body.is_some() {
        headers.insert(CONTENT_TYPE, json.clone());
    }
    headers.insert(ACCEPT, json);
    headers.insert(USER_AGENT, HeaderValue::from_static("rakazo"));
    let answer = fetch(client, request, time, limits.bytes).await?;
    Ok(Answer {
        status: answer.status,
        headers: answer.headers,
        body: answer.body?,
    })
}
