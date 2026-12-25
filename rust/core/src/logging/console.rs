//! One line per event on stdout or stderr: JSON for collectors, or text for people.

use std::io::Write;

use serde_json::{Map, Value};

use super::{Level, error_summary};
use crate::js;

const MAX_FIELD: usize = 200;

pub fn write(event: &Map<String, Value>, level: Level, json: bool) {
    let line = if json {
        serde_json::to_string(event).unwrap_or_default()
    } else {
        pretty(event)
    };
    // A closed log pipe must not take the service down, which `println!` would.
    let _ = if level >= Level::Warn {
        writeln!(std::io::stderr(), "{line}")
    } else {
        writeln!(std::io::stdout(), "{line}")
    };
}

fn text<'e>(event: &'e Map<String, Value>, key: &str) -> &'e str {
    event.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Nothing an event holds starts a line of its own, so none can pass for another event.
fn pretty(event: &Map<String, Value>) -> String {
    let timestamp = text(event, "timestamp");
    let mut line = format!(
        "{} {:<5} {}",
        timestamp.get(11..23).unwrap_or(timestamp),
        text(event, "level").to_uppercase(),
        text(event, "message")
    );
    for (key, value) in event {
        if ["timestamp", "level", "message"].contains(&key.as_str()) {
            continue;
        }
        let shown = if key == "error" {
            failure(value)
        } else {
            field(value)
        };
        line.push_str(&format!(" {key}={shown}"));
    }
    line.replace(['\r', '\n'], " ")
}

/// In full, unlike other fields: the code and cause sit after a long message.
fn failure(error: &Value) -> String {
    let part = |name| error.get(name).and_then(Value::as_str);
    let summary = error_summary(part("message").unwrap_or_default(), part("code"));
    let cause = error
        .get("cause")
        .map(|cause| format!(" cause={}", failure(cause)))
        .unwrap_or_default();
    format!("{}: {summary}{cause}", part("name").unwrap_or("Error"))
}

fn field(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => {
            let json = value.to_string();
            if js::length(&json) > MAX_FIELD {
                format!("{}...", js::prefix(&json, MAX_FIELD - 3))
            } else {
                json
            }
        }
        plain => plain.to_string(),
    }
}
