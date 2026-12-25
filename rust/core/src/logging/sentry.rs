//! Reports error lines to any Sentry-protocol collector (GlitchTip, Sentry, Bugsink).
//! Mirrors `packages/logging/src/sentry.ts`; only what is listed here leaves this service.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use hmac::{Hmac, KeyInit, Mac};
use http::header::{CONTENT_TYPE, RETRY_AFTER};
use http::{HeaderValue, Method, Request, StatusCode, Uri};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use url::Url;
use uuid::Uuid;

use super::health::report_sink_error;
use super::outbox::{Limits, Outbox};
use super::redaction::redact_text;
use super::{Env, Level, Sink, error_summary, iso_timestamp};
use crate::body::{full, read_limited};
use crate::js;
use crate::locks::hold;
use crate::secrets::Secret;
use crate::upstream::HttpClient;

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER: usize = 64 * 1024;
/// How long a collector that says it is overloaded without saying for how long is left alone.
const DEFAULT_PAUSE: u64 = 60;
const MAX_TAG: usize = 200;
const TAG_KEYS: [&str; 13] = [
    "request.id",
    "trace.id",
    "job.id",
    "run.id",
    "space.id",
    "thread.id",
    "bot.id",
    "computer.id",
    "routine.id",
    "skill.id",
    "connector.id",
    "model.provider",
    "model.id",
];

pub struct Sentry {
    outbox: Outbox,
    environment: String,
    release: Option<String>,
    pseudonym_secret: Option<Secret>,
    /// What the last report said; the same failure again right after it is not sent.
    last: Mutex<Option<Value>>,
}

struct Target {
    client: HttpClient,
    uri: Uri,
    paused_until: Mutex<Option<Instant>>,
}

/// The address reports go to, from `https://<key>@<host>/<path><project>`.
fn envelope_url(dsn: &str) -> Option<String> {
    let url = Url::parse(dsn).ok()?;
    let (path, project) = url.path().rsplit_once('/')?;
    let project_ok = !project.is_empty()
        && project
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte));
    if url.scheme() != "https" || url.username().is_empty() || !project_ok {
        return None;
    }
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!(
        "https://{}{port}{path}/api/{project}/envelope/?sentry_version=7&sentry_key={}",
        url.host_str()?,
        url.username(),
    ))
}

impl Target {
    async fn report(&self, envelope: String) -> Result<(), String> {
        if hold(&self.paused_until).is_some_and(|until| until > Instant::now()) {
            return Ok(());
        }
        let mut request = Request::new(full(envelope));
        *request.method_mut() = Method::POST;
        *request.uri_mut() = self.uri.clone();
        request.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-sentry-envelope"),
        );
        let answer = self
            .client
            .request(request)
            .await
            .map_err(|_| "Error collector transport failed".to_owned())?;
        let status = answer.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let seconds = answer
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok()?.trim().parse().ok())
                .unwrap_or(DEFAULT_PAUSE)
                .min(3_600);
            *hold(&self.paused_until) = Some(Instant::now() + Duration::from_secs(seconds));
        }
        let _ = read_limited(answer.into_body(), MAX_ANSWER).await;
        if status.is_success() {
            Ok(())
        } else {
            Err(format!("Error collector returned HTTP {}", status.as_u16()))
        }
    }
}

/// The id reports carry for a user: a keyed hash, so the collector can count who is affected
/// without learning who they are.
fn monitoring_user_id(secret: &Secret, user: &str) -> Option<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.reveal().as_bytes()).ok()?;
    mac.update(format!("monitoring-user:{user}").as_bytes());
    Some(hex::encode(mac.finalize().into_bytes()))
}

fn text<'e>(event: &'e Map<String, Value>, key: &str) -> Option<&'e str> {
    event.get(key).and_then(Value::as_str)
}

/// A failed request with nothing else logged groups by what answered it, not as one issue.
fn title(event: &Map<String, Value>) -> String {
    let message = text(event, "message").unwrap_or_default();
    let Some(route) = text(event, "http.route") else {
        return message.to_owned();
    };
    let method = text(event, "http.method").unwrap_or("undefined");
    let status = event
        .get("http.status")
        .map_or_else(|| "undefined".into(), Value::to_string);
    redact_text(&format!("{message} {method} {route} {status}"))
}

/// The error and its causes, the first cause first, as the protocol orders them.
fn exceptions(error: &Value) -> Vec<Value> {
    let mut chain = Vec::new();
    let mut next = Some(error);
    while let Some(error) = next {
        let part = |name| error.get(name).and_then(Value::as_str);
        chain.push(json!({
            "type": part("name").unwrap_or("Error"),
            "value": error_summary(part("message").unwrap_or_default(), part("code")),
        }));
        next = error.get("cause");
    }
    chain.reverse();
    chain
}

impl Sentry {
    pub fn from_env(env: Env, client: &HttpClient) -> Result<Option<Self>, &'static str> {
        const INVALID: &str = "Error reporting is disabled; SENTRY_DSN is not a valid DSN.";
        let read = |name| {
            env(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let Some(dsn) = read("SENTRY_DSN") else {
            return Ok(None);
        };
        let uri = envelope_url(&dsn)
            .and_then(|url| url.parse().ok())
            .ok_or(INVALID)?;
        let target = Arc::new(Target {
            client: client.clone(),
            uri,
            paused_until: Mutex::new(None),
        });
        let limits = Limits {
            batch: 1,
            waiting: 64,
            linger: Duration::ZERO,
        };
        let outbox = Outbox::new(limits, move |envelopes| {
            let target = target.clone();
            async move {
                for envelope in envelopes {
                    match tokio::time::timeout(TIMEOUT, target.report(envelope)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(message)) => report_sink_error(&message),
                        Err(_) => report_sink_error("Error collector took too long"),
                    }
                }
            }
        });
        Ok(Some(Self {
            outbox,
            environment: read("SENTRY_ENVIRONMENT").unwrap_or_else(|| "production".into()),
            release: read("SENTRY_RELEASE")
                .or_else(|| read("GIT_SHA").filter(|sha| sha != "unknown")),
            pseudonym_secret: read("ANALYTICS_PSEUDONYM_SECRET").map(Secret::new),
            last: Mutex::new(None),
        }))
    }

    /// The report for one line, without its id and time.
    fn report(&self, event: &Map<String, Value>) -> Map<String, Value> {
        let message = title(event);
        let mut tags = Map::new();
        if let Some(service) = event.get("service.name") {
            tags.insert("service".into(), service.clone());
        }
        for key in TAG_KEYS {
            if let Some(value) = text(event, key)
                && (1..=MAX_TAG).contains(&js::length(value))
            {
                tags.insert(key.into(), value.into());
            }
        }
        let user = text(event, "user.id")
            .filter(|user| !user.is_empty())
            .zip(self.pseudonym_secret.as_ref())
            .and_then(|(user, secret)| monitoring_user_id(secret, user));
        // No address, so the collector does not infer one from the connection.
        let user = user.map_or_else(
            || json!({ "ip_address": null }),
            |id| json!({ "id": id, "ip_address": null }),
        );
        let mut extra = Map::new();
        extra.insert("log.message".into(), message.as_str().into());
        if let Some(details) = text(event, "error.details") {
            extra.insert("error.details".into(), details.into());
        }
        let mut report = Map::new();
        let mut set = |key: &str, value: Value| report.insert(key.into(), value);
        set("platform", "other".into());
        set("level", "error".into());
        set("environment", self.environment.as_str().into());
        set("tags", tags.into());
        set("user", user);
        set("extra", extra.into());
        if let Some(release) = &self.release {
            set("release", release.as_str().into());
        }
        if let Some(parts) = event.get("error.fingerprint").and_then(Value::as_array)
            && parts.iter().all(Value::is_string)
        {
            let mut fingerprint = vec![Value::from("{{ default }}")];
            fingerprint.extend(parts.iter().cloned());
            set("fingerprint", fingerprint.into());
        }
        match event.get("error") {
            Some(error) => set("exception", json!({ "values": exceptions(error) })),
            None => set("message", message.into()),
        };
        report
    }

    fn repeats(&self, report: &Map<String, Value>) -> bool {
        let said = json!([
            report.get("message"),
            report.get("exception"),
            report.get("fingerprint")
        ]);
        let mut last = hold(&self.last);
        let repeats = last.as_ref() == Some(&said);
        *last = Some(said);
        repeats
    }
}

impl Sink for Sentry {
    /// The line is already redacted.
    fn write(&self, event: &Map<String, Value>, level: Level) {
        if level != Level::Error || event.get("error.report") == Some(&Value::Bool(false)) {
            return;
        }
        let mut report = self.report(event);
        if self.repeats(&report) {
            return;
        }
        let id = Uuid::new_v4().simple().to_string();
        let now = iso_timestamp(SystemTime::now());
        report.insert("event_id".into(), id.as_str().into());
        report.insert("timestamp".into(), now.as_str().into());
        let header = json!({ "event_id": id, "sent_at": now });
        self.outbox.push(format!(
            "{header}\n{{\"type\":\"event\"}}\n{}\n",
            Value::from(report)
        ));
    }

    fn flush(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.outbox.flush())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_https_dsns_with_a_key_and_project() {
        assert_eq!(
            envelope_url("https://fixture@errors.example:8443/sub/42").unwrap(),
            "https://errors.example:8443/sub/api/42/envelope/?sentry_version=7&sentry_key=fixture"
        );
        for bad in [
            "http://fixture@errors.example/42",
            "https://errors.example/42",
            "https://fixture@errors.example/",
            "nonsense",
        ] {
            assert_eq!(envelope_url(bad), None);
        }
    }

    #[test]
    fn hashes_users_as_the_typescript_services_do() {
        // createHmac("sha256", "fixture").update("monitoring-user:u1").digest("hex")
        let id = monitoring_user_id(&Secret::new("fixture"), "u1").unwrap();
        assert_eq!(
            id,
            "b48c20038640f45e16b90403d4d59cbcdae4f92811ef1d366ffd63e19fd0c0a1"
        );
    }

    #[test]
    fn orders_causes_first() {
        let error = json!({
            "name": "Error", "message": "outer", "code": "E1",
            "cause": { "name": "TypeError", "message": "inner" },
        });
        assert_eq!(
            Value::from(exceptions(&error)),
            json!([
                { "type": "TypeError", "value": "inner" },
                { "type": "Error", "value": "E1 outer" },
            ])
        );
    }
}
