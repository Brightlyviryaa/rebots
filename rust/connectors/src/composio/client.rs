//! Composio's HTTP API, asked as `@composio/client` asks it. There is no official library for
//! Rust.

use std::time::Duration;

use http::header::{CONTENT_TYPE, RETRY_AFTER};
use http::{HeaderMap, Method, StatusCode};
use jiff::Timestamp;
use jiff::fmt::rfc2822;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::LATE;
use rakazo_core::js::{COMPONENT, finite_number, json_text, parse_json, prefix, trim};
use rakazo_core::random;
use rakazo_core::upstream::HttpClient;
use serde_json::Value;
use tokio::time::{Instant, sleep};

use crate::http::{Answer, Asked, Limits, ask, header, late};

const ADDRESS: &str = "https://backend.composio.dev";
const VERSION: &str = "/api/v3.1";
const ANSWER: Duration = Duration::from_secs(60);
/// Lists hold up to a thousand apps, or the schemas of two hundred tools.
const MOST_BYTES: usize = 32 * 1024 * 1024;
const MOST_MESSAGE: usize = 10_000;
/// How often a question is asked again that changes nothing, or nothing more the second time.
const RETRIES: u32 = 2;
const LONGEST_WAIT: f64 = 60_000.0;

/// All but what the library leaves as it is in a part of a path.
const PART: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

/// Why there is no answer.
pub struct Refusal {
    pub failure: Failure,
    /// How many milliseconds later it can be asked again, where Composio says.
    pub wait: Option<f64>,
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        refusal.failure
    }
}

pub struct Client {
    http: HttpClient,
    address: String,
    headers: HeaderMap,
}

/// A part of a path that holds an id. One that would lead elsewhere is refused.
pub fn part(id: &str) -> Result<String, Failure> {
    match id {
        "" | "." | ".." => Err(Failure::new(format!("\"{id}\" is not an id of Composio's"))),
        id => Ok(utf8_percent_encode(id, PART).to_string()),
    }
}

impl Client {
    pub fn new(http: HttpClient, address: Option<&str>, key: &str) -> Result<Self, Failure> {
        let address = address.map(trim).filter(|address| !address.is_empty());
        Ok(Self {
            http,
            address: address.unwrap_or(ADDRESS).trim_end_matches('/').to_owned(),
            headers: HeaderMap::from_iter([header("x-api-key", key)?]),
        })
    }

    pub async fn get(
        &self,
        path: &str,
        query: &[(&str, &str)],
        until: Option<Instant>,
    ) -> Result<Value, Refusal> {
        self.ask(Method::GET, path, query, None, until).await
    }

    pub async fn post(
        &self,
        path: &str,
        body: Value,
        until: Option<Instant>,
    ) -> Result<Value, Refusal> {
        self.ask(Method::POST, path, &[], Some(body), until).await
    }

    pub async fn delete(&self, path: &str, until: Option<Instant>) -> Result<Value, Refusal> {
        self.ask(Method::DELETE, path, &[], None, until).await
    }

    async fn ask(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
        until: Option<Instant>,
    ) -> Result<Value, Refusal> {
        let mut url = format!("{}{VERSION}{path}", self.address);
        for (index, (name, value)) in query.iter().enumerate() {
            url.push(if index == 0 { '?' } else { '&' });
            let value = utf8_percent_encode(value, COMPONENT);
            url.push_str(&format!("{name}={value}"));
        }
        let retries = if body.is_some() { 0 } else { RETRIES };
        let limits = Limits {
            time: ANSWER,
            until,
            bytes: MOST_BYTES,
        };
        let mut tried = 0;
        loop {
            let asked = Asked {
                method: method.clone(),
                url: &url,
                headers: self.headers.clone(),
                body: body.clone(),
            };
            let answer = ask(&self.http, asked, limits).await;
            let (refusal, again) = match answer {
                Ok(answer) if answer.status.is_success() => return Ok(read(&answer)?),
                Ok(answer) => refused(&answer),
                Err(failure) if crate::http::is_over(until) => return Err(failure.into()),
                Err(failure) => (unreached(failure), true),
            };
            if !again || tried == retries {
                return Err(refusal);
            }
            pause(refusal.wait, tried, until).await?;
            tried += 1;
        }
    }
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            wait: None,
        }
    }
}

fn unreached(failure: Failure) -> Refusal {
    let told = match failure.is(LATE) {
        true => Failure::named(LATE, "Request timed out."),
        false => Failure::new("Connection error."),
    };
    told.caused_by(failure).into()
}

/// Waits before a question is asked again: as long as Composio says, or longer each time.
async fn pause(wait: Option<f64>, tried: u32, until: Option<Instant>) -> Result<(), Failure> {
    let wait = wait.filter(|wait| (0.0..LONGEST_WAIT).contains(wait));
    let wait = match wait {
        Some(wait) => wait,
        None => {
            let [drawn] = random::bytes::<1>()?;
            let longest = (500.0 * f64::from(2_u32.pow(tried))).min(8_000.0);
            longest * (1.0 - f64::from(drawn) / 255.0 * 0.25)
        }
    };
    rest(Duration::from_secs_f64(wait / 1_000.0), until).await
}

/// Sleeps, unless whoever asked stops waiting before.
pub async fn rest(wait: Duration, until: Option<Instant>) -> Result<(), Failure> {
    let left = until.map(|until| until.saturating_duration_since(Instant::now()));
    if left.is_some_and(|left| left <= wait) {
        sleep(left.unwrap_or_default()).await;
        return Err(late());
    }
    sleep(wait).await;
    Ok(())
}

/// How many milliseconds later an answer says it can be asked again.
fn wait(headers: &HeaderMap) -> Option<f64> {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let exact = text("retry-after-ms").and_then(finite_number);
    exact.or_else(|| {
        let after = trim(text(RETRY_AFTER.as_str())?);
        if let Some(seconds) = finite_number(after) {
            return Some(seconds * 1_000.0);
        }
        let at = rfc2822::parse(after).ok()?.timestamp();
        let left = at.as_millisecond() - Timestamp::now().as_millisecond();
        Some(left.max(0) as f64)
    })
}

/// What Composio says is wrong, and whether it may be right a little later.
fn refused(answer: &Answer) -> (Refusal, bool) {
    let status = answer.status.as_u16();
    let text = String::from_utf8_lossy(&answer.body);
    let body = parse_json::<Value>(&text).ok();
    let said = match &body {
        Some(body) => match body.get("message") {
            Some(Value::String(message)) if !message.is_empty() => message.clone(),
            Some(Value::Object(message)) => json_text(message),
            Some(Value::Array(message)) => json_text(message),
            _ => json_text(body),
        },
        None => text.into_owned(),
    };
    let said = match prefix(&said, MOST_MESSAGE) {
        "" => "status code (no body)",
        said => said,
    };
    let failure = Failure::new(format!("{status} {said}")).with_status(status);
    let slug = body.as_ref().and_then(|body| body.pointer("/error/slug"));
    let failure = match slug.and_then(Value::as_str) {
        Some(slug) => failure.with_code(slug),
        None => failure,
    };
    let again = answer.headers.get("x-should-retry");
    let again = match again.map(|again| again.as_bytes()) {
        Some(b"true") => true,
        Some(b"false") => false,
        _ => matches!(status, 408 | 409 | 429) || status >= 500,
    };
    let wait = wait(&answer.headers);
    (Refusal { failure, wait }, again)
}

fn read(answer: &Answer) -> Result<Value, Failure> {
    if answer.status == StatusCode::NO_CONTENT {
        return Ok(Value::Null);
    }
    let text = String::from_utf8_lossy(&answer.body);
    let kind = answer.headers.get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if !kind.contains("application/json") && !kind.ends_with("+json") {
        return Ok(text.into_owned().into());
    }
    if text.is_empty() {
        return Ok(Value::Null);
    }
    Ok(parse_json(&text)?)
}
