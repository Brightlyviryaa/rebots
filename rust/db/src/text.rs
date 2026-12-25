//! What written text becomes in its column. Mirrors `database/text-sanitization.ts`.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::{Map, Value};

const REPLACEMENT: &str = "\u{fffd}";

/// The invisible characters that reorder text, so that one name can be drawn as another.
fn directional(character: char) -> bool {
    matches!(
        character,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

pub fn strip_directional_controls(value: &str) -> Cow<'_, str> {
    if value.contains(directional) {
        Cow::Owned(value.replace(directional, ""))
    } else {
        Cow::Borrowed(value)
    }
}

/// Text as any column stores it: Postgres takes no NUL.
pub fn stored(value: &str) -> Cow<'_, str> {
    if value.contains('\0') {
        Cow::Owned(value.replace('\0', REPLACEMENT))
    } else {
        Cow::Borrowed(value)
    }
}

/// Text as a column that names something stores it.
pub fn stored_name(value: &str) -> Cow<'_, str> {
    match strip_directional_controls(value) {
        Cow::Borrowed(same) => stored(same),
        Cow::Owned(stripped) => Cow::Owned(stored(&stripped).into_owned()),
    }
}

/// Whether a field names something a person reads: a bot, a space, a page, a sender's label.
/// Message text and every other value keep their characters: mixed-direction writing uses the
/// marks legitimately.
pub fn is_name(field: &str) -> bool {
    let lower = field.to_ascii_lowercase();
    ["name", "names", "label", "title"]
        .iter()
        .any(|end| lower.ends_with(end))
}

fn clean(value: &Value, name: bool) -> bool {
    match value {
        Value::String(text) => !text.contains('\0') && !(name && text.contains(directional)),
        Value::Array(items) => items.iter().all(|item| clean(item, name)),
        Value::Object(fields) => fields
            .iter()
            .all(|(key, item)| !key.contains('\0') && clean(item, field_is_name(key, name))),
        _ => true,
    }
}

/// `{ set }` and `{ push }` write the field they sit under, so they keep its name.
fn field_is_name(key: &str, under_name: bool) -> bool {
    match key {
        "set" | "push" if under_name => true,
        _ => is_name(key),
    }
}

fn repair(value: &Value, name: bool) -> Value {
    match value {
        Value::String(text) if name => stored_name(text).into(),
        Value::String(text) => stored(text).into(),
        Value::Array(items) => items.iter().map(|item| repair(item, name)).collect(),
        Value::Object(fields) => {
            let mut repaired = Map::with_capacity(fields.len());
            let mut assigned = HashSet::new();
            for (key, item) in fields {
                let base = stored(key);
                let mut own = base.clone().into_owned();
                // Two keys that differ only in what is replaced stay two keys.
                let mut suffix = 2;
                while assigned.contains(&own) {
                    own = format!("{base}#{suffix}");
                    suffix += 1;
                }
                let item = repair(item, field_is_name(&own, name));
                assigned.insert(own.clone());
                repaired.insert(own, item);
            }
            Value::Object(repaired)
        }
        other => other.clone(),
    }
}

/// JSON as a column stores it. Names inside it are recognised by their keys.
pub fn stored_json(value: &Value) -> Cow<'_, Value> {
    stored_json_as(value, false)
}

/// JSON for a column whose own name says it holds names, such as `participantNames`.
pub fn stored_named_json(value: &Value) -> Cow<'_, Value> {
    stored_json_as(value, true)
}

fn stored_json_as(value: &Value, name: bool) -> Cow<'_, Value> {
    if clean(value, name) {
        Cow::Borrowed(value)
    } else {
        Cow::Owned(repair(value, name))
    }
}
