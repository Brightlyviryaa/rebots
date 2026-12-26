//! Structured log lines in the shape `packages/logging` writes them, with secrets removed.

mod axiom;
mod bounded;
mod console;
mod context;
mod correlation;
mod health;
mod outbox;
mod redaction;
pub mod request;
mod sentry;
mod time;

use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};

pub use context::{Context, Fields, current, enrich, inherit, mark_request_failure, scope};
pub use correlation::Correlation;
pub use redaction::{redact_map, redact_text};
pub use time::iso_timestamp;

use crate::failure::{Failure, Kind};
use crate::upstream::HttpClient;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

const FLUSH: Duration = Duration::from_secs(2);
const MAX_CAUSES: usize = 5;
/// Fields every line has of its own, which bindings never replace.
const RESERVED: [&str; 5] = ["timestamp", "level", "message", "error", "service.name"];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
    Off,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Off => "off",
        }
    }
}

/// Fields one line, or every line of one piece of work, carries.
pub type Bindings = Vec<(&'static str, Value)>;

trait Sink: Send + Sync {
    fn write(&self, event: &Map<String, Value>, level: Level);
    fn flush(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

struct Console {
    json: bool,
}

impl Sink for Console {
    fn write(&self, event: &Map<String, Value>, level: Level) {
        console::write(event, level, self.json);
    }
}

struct Lines<F>(F);

impl<F: Fn(&str) + Send + Sync> Sink for Lines<F> {
    fn write(&self, event: &Map<String, Value>, _level: Level) {
        self.0(&serde_json::to_string(event).unwrap_or_default());
    }
}

#[derive(Clone)]
pub struct Logger {
    service: &'static str,
    level: Level,
    sinks: Vec<Arc<dyn Sink>>,
}

impl Logger {
    /// Writes to the console only.
    pub fn console(service: &'static str, env: Env) -> Result<Self, String> {
        redaction::prepare()?;
        let read = |name| env(name).map(|value| value.trim().to_lowercase());
        let level = match read("LOG_LEVEL").as_deref() {
            Some("debug") => Level::Debug,
            Some("warn") => Level::Warn,
            Some("error") => Level::Error,
            Some("off") => Level::Off,
            _ => Level::Info,
        };
        let json = match read("LOG_FORMAT").as_deref() {
            Some("json") => true,
            Some("pretty") => false,
            _ => env("NODE_ENV").as_deref() == Some("production"),
        };
        Ok(Self {
            service,
            level,
            sinks: vec![Arc::new(Console { json })],
        })
    }

    /// Writes to the console, and to the collectors the environment names through `client`.
    /// Must run inside the runtime that will send to them.
    pub fn from_env(service: &'static str, env: Env, client: &HttpClient) -> Result<Self, String> {
        let mut logger = Self::console(service, env)?;
        let mut sinks = logger.sinks;
        let mut warnings = Vec::new();
        match axiom::Axiom::from_env(env, client) {
            Ok(axiom) => sinks.extend(axiom.map(|sink| Arc::new(sink) as Arc<dyn Sink>)),
            Err(warning) => warnings.push(warning),
        }
        match sentry::Sentry::from_env(env, client) {
            Ok(sentry) => sinks.extend(sentry.map(|sink| Arc::new(sink) as Arc<dyn Sink>)),
            Err(warning) => warnings.push(warning),
        }
        logger.sinks = sinks;
        for warning in warnings {
            logger.warn(warning, &[]);
        }
        Ok(logger)
    }

    /// Leaves out the lines that matter less than this.
    #[must_use]
    pub fn from_level(mut self, level: Level) -> Self {
        self.level = level;
        self
    }

    /// Hands every line to `sink` instead, as JSON.
    pub fn to_sink(service: &'static str, sink: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            service,
            level: Level::Info,
            sinks: vec![Arc::new(Lines(sink))],
        }
    }

    pub fn debug(&self, message: &str, bindings: &[(&'static str, Value)]) {
        self.emit(Level::Debug, message, None, bindings);
    }

    pub fn info(&self, message: &str, bindings: &[(&'static str, Value)]) {
        self.emit(Level::Info, message, None, bindings);
    }

    pub fn warn(&self, message: &str, bindings: &[(&'static str, Value)]) {
        self.emit(Level::Warn, message, None, bindings);
    }

    pub fn error(&self, message: &str, failure: &Failure, bindings: &[(&'static str, Value)]) {
        self.emit(Level::Error, message, Some(failure), bindings);
    }

    /// Writes one line. A failure it is not given is taken from the work it is written in.
    pub fn emit(
        &self,
        level: Level,
        message: &str,
        failure: Option<&Failure>,
        bindings: &[(&'static str, Value)],
    ) {
        if level < self.level {
            return;
        }
        let context = current();
        let mut merged = context.bindings;
        for (key, value) in bindings {
            // Nothing in place of something says that the line must not carry it.
            if value.is_null() && merged.shift_remove(*key).is_some() {
                continue;
            }
            merged.insert((*key).to_owned(), value.clone());
        }
        let mut event = Map::new();
        let own = [
            ("timestamp", iso_timestamp(SystemTime::now())),
            ("level", level.name().to_owned()),
            ("message", redact_text(message)),
            ("service.name", self.service.to_owned()),
        ];
        for (key, value) in own {
            event.insert(key.to_owned(), value.into());
        }
        for (key, value) in redaction::redact_map(merged) {
            if !RESERVED.contains(&key.as_str()) {
                event.insert(key, value);
            }
        }
        if let Some(failure) = failure.or(context.error.as_ref()) {
            event.insert("error".into(), serialized(failure, MAX_CAUSES));
        }
        if level == Level::Error && event.get("error.report") != Some(&Value::Bool(false)) {
            enrich("error.reported", true);
        }
        for sink in &self.sinks {
            sink.write(&event, level);
        }
    }

    /// Waits for work whose failure the caller can ignore, such as cleanup. A failure is logged
    /// once under the label, which says what was attempted; a cancellation is not a failure.
    pub async fn best_effort<T>(
        &self,
        label: &str,
        attempt: impl Future<Output = Result<T, Failure>>,
    ) -> Option<T> {
        match attempt.await {
            Ok(value) => Some(value),
            Err(error) => {
                if error.kind != Kind::Aborted {
                    self.emit(
                        Level::Warn,
                        &format!("best effort failed: {label}"),
                        Some(&error),
                        &[],
                    );
                }
                None
            }
        }
    }

    /// Gives the collectors a moment to take what is still waiting.
    pub async fn flush(&self) {
        let all = async {
            for sink in &self.sinks {
                sink.flush().await;
            }
        };
        let _ = tokio::time::timeout(FLUSH, all).await;
    }
}

fn stable_code(code: &str) -> bool {
    (1..=40).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn serialized(failure: &Failure, depth: usize) -> Value {
    let mut error = Map::new();
    error.insert("name".into(), failure.name().into());
    error.insert("message".into(), redact_text(&failure.message).into());
    if let Some(code) = failure.code.as_deref().filter(|code| stable_code(code)) {
        error.insert("code".into(), code.into());
    }
    if let Some(cause) = failure.cause.as_deref().filter(|_| depth > 1) {
        error.insert("cause".into(), serialized(cause, depth - 1));
    }
    Value::Object(error)
}

/// Collectors title an issue by its first line, so lead with the error code.
fn error_summary(message: &str, code: Option<&str>) -> String {
    let summary = message.trim_start();
    match code {
        Some(code) if !summary.contains(code) => format!("{code} {summary}"),
        _ => summary.to_owned(),
    }
}

/// The name of a failure that has no errno.
pub const UNKNOWN: &str = "UNKNOWN";

/// What connecting over IPv6 gives where there is none.
const NO_SUCH_FAMILY: i32 = 97;

/// A socket or file failure's errno name, as Node reports it.
pub fn error_code(error: &(dyn std::error::Error + 'static)) -> &'static str {
    let mut next = Some(error);
    while let Some(current) = next {
        if let Some(io) = current.downcast_ref::<std::io::Error>() {
            use std::io::ErrorKind;
            let code = match io.kind() {
                ErrorKind::NotFound => "ENOENT",
                ErrorKind::PermissionDenied => "EACCES",
                ErrorKind::ConnectionRefused => "ECONNREFUSED",
                ErrorKind::ConnectionReset => "ECONNRESET",
                ErrorKind::BrokenPipe => "EPIPE",
                ErrorKind::TimedOut => "ETIMEDOUT",
                ErrorKind::HostUnreachable => "EHOSTUNREACH",
                ErrorKind::NetworkUnreachable => "ENETUNREACH",
                ErrorKind::StorageFull => "ENOSPC",
                ErrorKind::ReadOnlyFilesystem => "EROFS",
                ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
                _ if io.raw_os_error() == Some(NO_SUCH_FAMILY) => "EAFNOSUPPORT",
                _ => "",
            };
            if !code.is_empty() {
                return code;
            }
        }
        next = current.source();
    }
    UNKNOWN
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locks::hold;
    use std::sync::Mutex;

    fn recorder() -> (Logger, Arc<Mutex<Vec<Value>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let logger = Logger::to_sink("rakazo-test", move |line| {
            hold(&sink).push(serde_json::from_str(line).unwrap());
        });
        (logger, lines)
    }

    #[tokio::test]
    async fn lines_carry_their_work_and_no_secrets() {
        let (logger, lines) = recorder();
        let fields = Correlation::establish(Some("req-1"), None).fields();
        scope(fields, async {
            enrich("computer.id", "c1");
            let cause = Failure::new("password=fixture-value").with_code("ECONNRESET");
            let failure = Failure::new("token=fixture-value").caused_by(cause);
            logger.error("failed", &failure, &[("level", "x".into())]);
            assert_eq!(current().bindings["error.reported"], true);
        })
        .await;
        logger.info("outside", &[]);
        let lines = hold(&lines);
        let first = &lines[0];
        assert_eq!(first["request.id"], "req-1");
        assert_eq!(first["computer.id"], "c1");
        assert_eq!(first["level"], "error");
        assert_eq!(first["error"]["message"], "token=[Redacted]");
        assert_eq!(first["error"]["cause"]["message"], "password=[Redacted]");
        assert_eq!(first["error"]["cause"]["code"], "ECONNRESET");
        assert!(lines[1].get("request.id").is_none());
    }

    #[tokio::test]
    async fn best_effort_reports_failures_but_not_cancellations() {
        let (logger, lines) = recorder();
        let attempt = |failure: Failure| async move { Err::<(), _>(failure) };
        assert_eq!(
            logger.best_effort("a", attempt(Failure::aborted())).await,
            None
        );
        assert_eq!(
            logger.best_effort("b", attempt(Failure::new("no"))).await,
            None
        );
        assert_eq!(logger.best_effort("c", async { Ok(1) }).await, Some(1));
        let lines = hold(&lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["message"], "best effort failed: b");
    }
}
