//! Tells whether two requests ask for the same. Mirrors `requestDigest` in
//! `apps/api/src/bots/agent-import-digest.ts`.

use std::cmp::Ordering;

use rakazo_contract::value::Value;
use rakazo_core::js::{json_text, number_text};
use rakazo_core::sealed::digest;

/// The digest of a request without some of its fields. Every list in one is a set, so neither the
/// order of lists nor that of fields counts.
pub fn of(request: &Value, without: &[&str]) -> String {
    let mut text = String::new();
    fields(request, without, &mut text);
    digest(text)
}

/// JavaScript puts the names that are indexes first, by their numbers.
fn index(name: &str) -> Option<u32> {
    let number: u32 = name.parse().ok()?;
    (number < u32::MAX && number.to_string() == name).then_some(number)
}

fn by_name(one: &str, other: &str) -> Ordering {
    match (index(one), index(other)) {
        (Some(one), Some(other)) => one.cmp(&other),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => one.encode_utf16().cmp(other.encode_utf16()),
    }
}

fn fields(value: &Value, without: &[&str], text: &mut String) {
    let fields = value.as_object().into_iter().flat_map(|own| own.iter());
    let is_told = |(name, value): &(&str, &Value)| !value.is_undefined() && !without.contains(name);
    let mut fields: Vec<(&str, &Value)> = fields.filter(is_told).collect();
    fields.sort_by(|(one, _), (other, _)| by_name(one, other));
    text.push('{');
    for (at, (name, value)) in fields.into_iter().enumerate() {
        if at > 0 {
            text.push(',');
        }
        text.push_str(&json_text(&name));
        text.push(':');
        write(value, text);
    }
    text.push('}');
}

fn write(value: &Value, text: &mut String) {
    match value {
        Value::String(value) => text.push_str(&json_text(value)),
        Value::Bool(value) => text.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) if value.is_finite() => text.push_str(&number_text(*value)),
        Value::Object(_) => fields(value, &[], text),
        Value::Array(items) => {
            let mut items: Vec<String> = items.iter().map(written).collect();
            items.sort_by(|one, other| one.encode_utf16().cmp(other.encode_utf16()));
            text.push('[');
            text.push_str(&items.join(","));
            text.push(']');
        }
        _ => text.push_str("null"),
    }
}

fn written(value: &Value) -> String {
    let mut text = String::new();
    write(value, &mut text);
    text
}
