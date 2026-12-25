//! Structured log lines in the shape `packages/logging` writes them.

use std::io::Write;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{Map, Value};

const SERVICE: &str = "rakazo-web";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Info = 30,
    Warn = 40,
    Error = 50,
    Off = 100,
}

/// The fields every line of one screen connection carries.
pub type Bindings = Vec<(&'static str, Value)>;

type Sink = dyn Fn(&str) + Send + Sync;

#[derive(Clone)]
pub struct Logger {
    level: Level,
    json: bool,
    /// Replaces stdout and stderr in tests.
    sink: Option<Arc<Sink>>,
}

impl Logger {
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Self {
        let read = |name| env(name).map(|value| value.trim().to_lowercase());
        let level = match read("LOG_LEVEL").as_deref() {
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
        Self {
            level,
            json,
            sink: None,
        }
    }

    pub fn to_sink(sink: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            level: Level::Info,
            json: true,
            sink: Some(Arc::new(sink)),
        }
    }

    pub fn info(&self, message: &str, bindings: &[(&'static str, Value)]) {
        self.emit(Level::Info, message, bindings);
    }

    pub fn warn(&self, message: &str, bindings: &[(&'static str, Value)]) {
        self.emit(Level::Warn, message, bindings);
    }

    fn emit(&self, level: Level, message: &str, bindings: &[(&'static str, Value)]) {
        if level < self.level {
            return;
        }
        let name = if level == Level::Info { "info" } else { "warn" };
        let timestamp = iso_timestamp(SystemTime::now());
        let line = if self.json {
            let mut event = Map::new();
            event.insert("timestamp".into(), timestamp.into());
            event.insert("level".into(), name.into());
            event.insert("message".into(), message.into());
            event.insert("service.name".into(), SERVICE.into());
            for (key, value) in bindings {
                event.insert((*key).into(), value.clone());
            }
            Value::Object(event).to_string()
        } else {
            let time = timestamp.get(11..23).unwrap_or(&timestamp);
            let mut line = format!(
                "{time} {:<5} {message} service.name={SERVICE}",
                name.to_uppercase()
            );
            for (key, value) in bindings {
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                // A value never starts a line of its own, so it cannot pass for another event.
                line.push_str(&format!(" {key}={}", text.replace(['\r', '\n'], " ")));
            }
            line
        };
        match &self.sink {
            Some(sink) => sink(&line),
            // A closed log pipe must not take the server down, which `println!` would.
            None if level == Level::Info => drop(writeln!(std::io::stdout(), "{line}")),
            None => drop(writeln!(std::io::stderr(), "{line}")),
        }
    }
}

fn iso_timestamp(at: SystemTime) -> String {
    let since = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let (days, seconds) = (since.as_secs() / 86_400, since.as_secs() % 86_400);
    // Days since 1970-01-01 to a civil date, counting years from March.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60,
        since.subsec_millis()
    )
}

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
                _ => "",
            };
            if !code.is_empty() {
                return code;
            }
        }
        next = current.source();
    }
    "UNKNOWN"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn writes_utc_timestamps() {
        let at = |millis| iso_timestamp(SystemTime::UNIX_EPOCH + Duration::from_millis(millis));
        assert_eq!(at(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(at(951_827_696_789), "2000-02-29T12:34:56.789Z");
        assert_eq!(at(1_798_761_599_999), "2026-12-31T23:59:59.999Z");
    }
}
