//! Expo's push service, which reaches the phones. Mirrors the requests of
//! `packages/adapters/src/notifications/expo-push.ts`.

use std::time::Duration;

use http::Method;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use rakazo_contract::value::Value;
use rakazo_core::body::full;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{self, fetch};
use rakazo_core::js::json_text;
use rakazo_core::logging::{Level, Logger};
use rakazo_core::secrets::Secret;
use rakazo_core::upstream::HttpClient;

use crate::models::outside::{header, json, request};

const URL: &str = "https://exp.host/--/api/v2/push/send";
const LIMIT: Duration = Duration::from_secs(15);
const MOST_BYTES: usize = 64 * 1024;
/// Expo asks for longer and longer waits when it is busy or was asked too often.
const WAITS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(2)];

pub struct Expo<'a> {
    pub client: &'a HttpClient,
    pub log: &'a Logger,
    /// What a project that restricts who may send wants to see.
    pub token: Option<&'a Secret>,
}

/// What Expo said to a push.
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// It took it, and names it by this id.
    Taken(Option<String>),
    /// The app is no longer on that device.
    Gone,
}

struct Answer {
    status: u16,
    body: Option<Value>,
}

fn error_of(ticket: &Value) -> Option<&str> {
    ticket.at("details").at("error").as_str()
}

impl Answer {
    fn tickets(&self) -> Vec<&Value> {
        let Some(body) = &self.body else {
            return Vec::new();
        };
        let is_ticket = |ticket: &&Value| matches!(ticket, Value::Object(_) | Value::Array(_));
        match body.at("data") {
            Value::Array(tickets) => tickets.iter().filter(is_ticket).collect(),
            ticket @ Value::Object(_) => vec![ticket],
            _ => Vec::new(),
        }
    }

    fn asks_to_wait(&self) -> bool {
        let first = self.tickets().first().copied();
        let is_busy = first.and_then(error_of) == Some("MessageRateExceeded");
        self.status == 429 || self.status >= 500 || is_busy
    }

    /// Why the push was not taken. The setting is named, never what it holds.
    fn refusal(&self, has_token: bool) -> Option<String> {
        let errors = self.body.as_ref().map(|body| body.at("errors"));
        let errors = errors.and_then(Value::as_array).unwrap_or_default();
        let is_unknown = |error: &Value| error.at("code").as_str() == Some("UNAUTHORIZED");
        if self.status == 401 || errors.iter().any(is_unknown) {
            return Some(match has_token {
                true => "Expo rejected EXPO_ACCESS_TOKEN; it may be revoked or belong to another project.".into(),
                false => "Expo requires an access token for this project; set EXPO_ACCESS_TOKEN.".into(),
            });
        }
        let said = |error: &Value| error.at("message").as_str().map(str::to_owned);
        if !errors.is_empty() {
            let errors = errors.iter().map(said);
            let errors = errors.map(|error| error.unwrap_or_else(|| "expo push error".into()));
            return Some(errors.collect::<Vec<_>>().join("; "));
        }
        let tickets = self.tickets().into_iter();
        let failed = tickets.filter(|ticket| ticket.at("status").as_str() == Some("error"));
        let failed = failed.map(|ticket| {
            let said = said(ticket).or_else(|| error_of(ticket).map(str::to_owned));
            said.unwrap_or_else(|| "expo push ticket error".into())
        });
        let failed: Vec<_> = failed.collect();
        if !failed.is_empty() {
            return Some(failed.join("; "));
        }
        let is_fine = (200..300).contains(&self.status);
        (!is_fine).then(|| format!("expo push failed ({})", self.status))
    }
}

impl Expo<'_> {
    /// Asks once. A network that fails reads as a service that is down, so that it is tried again.
    async fn ask(&self, payload: &str) -> Result<Answer, Failure> {
        let json_type = HeaderValue::from_static("application/json");
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, json_type.clone());
        headers.insert(ACCEPT, json_type);
        if let Some(token) = self.token {
            let (_, value) = header("authorization", &format!("Bearer {}", token.reveal()))?;
            headers.insert(AUTHORIZATION, value);
        }
        let mut request = request(URL, headers, full(payload.to_owned()))?;
        *request.method_mut() = Method::POST;
        let answer = async {
            let answer = fetch(self.client, request, LIMIT, MOST_BYTES).await?;
            let body = json(&answer.body?);
            let status = answer.status.as_u16();
            Ok(Answer { status, body })
        };
        let mut failure: Failure = match answer.await {
            Ok(answer) => return Ok(answer),
            Err(failure) => failure,
        };
        let is_too_long = failure.is(fetch::TOO_LONG);
        if is_too_long {
            failure = Failure::new("Expo push response is too large.");
        }
        let warning = "expo push request failed";
        self.log.emit(Level::Warn, warning, Some(&failure), &[]);
        if is_too_long {
            return Err(failure);
        }
        let error = serde_json::json!({ "errors": [{ "message": failure.to_string() }] });
        Ok(Answer {
            status: 503,
            body: Some(Value::from(error)),
        })
    }

    /// Sends a push to one device.
    pub async fn send(&self, payload: &serde_json::Value) -> Result<Said, Failure> {
        let payload = json_text(payload);
        let mut waits = WAITS.into_iter();
        let answer = loop {
            let answer = self.ask(&payload).await?;
            match waits.next() {
                Some(wait) if answer.asks_to_wait() => tokio::time::sleep(wait).await,
                _ => break answer,
            }
        };
        if answer.status < 300 && answer.body.is_none() {
            return Err(Failure::new("Expo push returned an invalid response."));
        }
        let first = answer.tickets().first().copied();
        if first.and_then(error_of) == Some("DeviceNotRegistered") {
            return Ok(Said::Gone);
        }
        if let Some(refusal) = answer.refusal(self.token.is_some()) {
            return Err(Failure::new(refusal));
        }
        let id = first.and_then(|ticket| ticket.at("id").as_str());
        let id = id.filter(|id| !id.is_empty()).map(str::to_owned);
        Ok(Said::Taken(id))
    }
}
