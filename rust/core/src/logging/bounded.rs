//! Keeps one line small enough for a hosted store, which would refuse its whole batch otherwise.
//! Mirrors `packages/logging/src/bounded-event.ts`.

use serde_json::{Map, Value};

use crate::js;

const MAX_STRING: usize = 16_384;
const MAX_EVENT: usize = 262_144;
const STAND_IN_KEY: usize = 128;
/// Room left for the marker added to a shortened line, so adding it cannot cross the limit.
const MARKER: usize = 32;
const ESSENTIAL: [&str; 5] = [
    "timestamp",
    "level",
    "message",
    "service.name",
    "error.name",
];

fn essential(key: &str) -> bool {
    ESSENTIAL.contains(&key) || key.ends_with(".id")
}

/// At most `limit` UTF-16 units, the note saying how much was cut included.
fn cap(text: &str, limit: usize) -> Option<String> {
    let length = js::length(text);
    if length <= limit {
        return None;
    }
    let note = format!("… [{length} characters]");
    let kept = js::prefix(text, limit.saturating_sub(js::length(&note)));
    Some(format!("{kept}{note}"))
}

fn cap_strings(value: &mut Value, truncated: &mut bool) {
    match value {
        Value::String(text) => {
            if let Some(short) = cap(text, MAX_STRING) {
                *text = short;
                *truncated = true;
            }
        }
        Value::Array(items) => {
            for item in items {
                cap_strings(item, truncated);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                cap_strings(item, truncated);
            }
        }
        _ => {}
    }
}

fn plain_fields(
    fields: &[(&str, &Value)],
    max_fields: usize,
    max_string: usize,
    include: fn(&str) -> bool,
) -> Map<String, Value> {
    let mut kept = Map::new();
    for (field, value) in fields {
        if kept.len() >= max_fields {
            break;
        }
        let key = cap(field, STAND_IN_KEY).unwrap_or_else(|| (*field).to_owned());
        if kept.contains_key(&key) || !include(&key) {
            continue;
        }
        let value = match value {
            Value::String(text) => {
                cap(text, max_string).map_or_else(|| (*value).clone(), Value::from)
            }
            Value::Number(_) | Value::Bool(_) => (*value).clone(),
            _ => continue,
        };
        kept.insert(key, value);
    }
    kept
}

/// The line's plain top-level fields and its error's name and message, each shortened; if even
/// that is too large, only what identifies it.
fn stand_in(event: &Map<String, Value>) -> String {
    let mut fields: Vec<(&str, &Value)> = Vec::new();
    if let Some(error) = event.get("error") {
        for (field, name) in [("error.name", "name"), ("error.message", "message")] {
            fields.extend(error.get(name).map(|value| (field, value)));
        }
    }
    let entries = || event.iter().map(|(key, value)| (key.as_str(), value));
    fields.extend(entries().filter(|(key, _)| essential(key)));
    fields.extend(entries().filter(|(key, _)| !essential(key)));
    let flagged = |mut kept: Map<String, Value>| {
        kept.insert("log.oversized".into(), true.into());
        Value::Object(kept).to_string()
    };
    let kept = flagged(plain_fields(&fields, 64, 1_024, |_| true));
    if js::length(&kept) <= MAX_EVENT {
        return kept;
    }
    flagged(plain_fields(&fields, 16, 256, essential))
}

pub fn bounded_line(event: &Map<String, Value>) -> String {
    let mut line = Value::Object(event.clone());
    let mut truncated = false;
    cap_strings(&mut line, &mut truncated);
    let text = line.to_string();
    if js::length(&text) > MAX_EVENT - MARKER {
        return stand_in(event);
    }
    match (truncated, line) {
        (true, Value::Object(mut map)) => {
            map.insert("log.truncated".into(), true.into());
            Value::Object(map).to_string()
        }
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    #[test]
    fn bounds_lines_as_the_typescript_services_do() {
        let base = json!({
            "timestamp": "2026-01-01T00:00:00.000Z",
            "level": "error",
            "message": "m",
            "service.name": "s",
        });
        let line = |extra: Vec<(String, Value)>| {
            let mut map = base.as_object().unwrap().clone();
            map.extend(extra);
            map
        };
        let events = [
            ("small", line(vec![("a".into(), 1.into())])),
            (
                "longString",
                line(vec![("a".into(), "é".repeat(20_000).into())]),
            ),
            (
                "manyFields",
                line(
                    (0..300)
                        .map(|i| (format!("field{i}"), format!("{i}-").repeat(500).into()))
                        .collect(),
                ),
            ),
            (
                "oversized",
                line(vec![
                    (
                        "nested".into(),
                        json!({ "a": vec!["x".repeat(16_000); 20] }),
                    ),
                    ("run.id".into(), "run".into()),
                    (
                        "error".into(),
                        json!({ "name": "Error", "message": "why", "stack": "s" }),
                    ),
                ]),
            ),
            (
                "escaping",
                line(
                    (0..80)
                        .map(|i| (format!("k{i}"), "\u{1}".repeat(3_000).into()))
                        .collect(),
                ),
            ),
        ];
        let expected: Value =
            serde_json::from_str(include_str!("../../generated/bounded-events.json")).unwrap();
        for (name, event) in events {
            let digest = hex::encode(Sha256::digest(bounded_line(&event)));
            assert_eq!(expected[name], digest, "{name}");
        }
    }
}
