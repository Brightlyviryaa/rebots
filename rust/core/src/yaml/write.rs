//! Writes YAML, as `stringify` in the folder of that name does with `indent: 2` and
//! `lineWidth: 0`.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use super::{Map, Value, scalars, units::is_control};
use crate::js;

/// Lists and maps that stand in more than one place, by where they are in memory. They are
/// written once and named in the other places.
#[derive(Default)]
struct Shared {
    names: HashMap<usize, String>,
    written: HashSet<usize>,
}

/// What a list or a map is, in any place it stands in.
fn identity(value: &Value) -> Option<usize> {
    match value {
        Value::List(items) => Some(Arc::as_ptr(items).addr()),
        Value::Map(map) => Some(Arc::as_ptr(map).addr()),
        _ => None,
    }
}

impl Shared {
    fn find(&mut self, value: &Value, seen: &mut HashSet<usize>) {
        if let Some(identity) = identity(value)
            && !seen.insert(identity)
        {
            let next = self.names.len() + 1;
            self.names
                .entry(identity)
                .or_insert_with(|| format!("a{next}"));
            return;
        }
        match value {
            Value::List(items) => items.iter().for_each(|item| self.find(item, seen)),
            Value::Map(map) => map.iter().for_each(|(_, value)| self.find(value, seen)),
            _ => {}
        }
    }
}

pub fn write(map: &Map) -> String {
    let mut shared = Shared::default();
    let mut seen = HashSet::new();
    map.iter()
        .for_each(|(_, value)| shared.find(value, &mut seen));
    let mut text = entries(map, "", &mut shared);
    text.push('\n');
    text
}

fn entries(map: &Map, indent: &str, shared: &mut Shared) -> String {
    if map.is_empty() {
        return "{}".into();
    }
    let entries = map
        .iter()
        .map(|(key, value)| entry(key, value, indent, shared));
    entries.collect::<Vec<_>>().join(&format!("\n{indent}"))
}

fn entry(key: &str, value: &Value, indent: &str, shared: &mut Shared) -> String {
    let inner = format!("{indent}  ");
    let mut text = words(key, &inner, true);
    if js::length(&text) > 1024 {
        text = format!("? {text}\n{indent}:");
        text.push(' ');
        text.push_str(&written(value, &inner, shared));
        return text;
    }
    text.push(':');
    let value_text = written(value, &inner, shared);
    let starts_below = match value {
        Value::List(items) if items.is_empty() => false,
        Value::Map(map) if map.is_empty() => false,
        // A name stands on the line of the key.
        Value::List(_) | Value::Map(_) => !value_text.starts_with(['&', '*']),
        _ => false,
    };
    if starts_below {
        text.push('\n');
        text.push_str(&inner);
    } else {
        text.push(' ');
    }
    text.push_str(&value_text);
    text
}

fn written(value: &Value, indent: &str, shared: &mut Shared) -> String {
    let named = identity(value).and_then(|identity| {
        let name = shared.names.get(&identity)?.clone();
        Some((name, shared.written.insert(identity)))
    });
    if let Some((name, false)) = named {
        return format!("*{name}");
    }
    let text = match value {
        Value::Null | Value::Cycle => return "null".into(),
        Value::Bool(value) => return value.to_string(),
        Value::Number(value) => return number(*value),
        Value::Text(text) => return words(text, indent, false),
        Value::List(items) if items.is_empty() => "[]".into(),
        Value::List(items) => {
            let inner = format!("{indent}  ");
            let items = items
                .iter()
                .map(|item| format!("- {}", written(item, &inner, shared)));
            items.collect::<Vec<_>>().join(&format!("\n{indent}"))
        }
        Value::Map(map) => entries(map, indent, shared),
    };
    match named {
        Some((name, _)) if text.starts_with(['{', '[']) => format!("&{name} {text}"),
        Some((name, _)) => format!("&{name}\n{indent}{text}"),
        None => text,
    }
}

fn number(value: f64) -> String {
    if value.is_nan() {
        ".nan".into()
    } else if value.is_infinite() {
        if value < 0.0 { "-.inf" } else { ".inf" }.into()
    } else if value == 0.0 && value.is_sign_negative() {
        "-0".into()
    } else {
        js::number_text(value)
    }
}

fn is_blank(letter: char) -> bool {
    matches!(letter, ' ' | '\t')
}

/// Whether two letters next to each other are such ones.
fn has_pair(text: &str, first: fn(char) -> bool, second: fn(char) -> bool) -> bool {
    let next = text.chars().skip(1);
    text.chars()
        .zip(next)
        .any(|(one, two)| first(one) && second(two))
}

/// Whether a line starts as one that ends a document does.
fn has_marker(text: &str) -> bool {
    text.split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .any(|line| line.starts_with('%') || line.starts_with("---") || line.starts_with("..."))
}

/// Text, as it is where that reads back as the same text.
fn words(text: &str, indent: &str, is_key: bool) -> String {
    if text.chars().any(is_control) {
        return double_quoted(text, indent, is_key);
    }
    let breaks = text.contains('\n');
    if is_key && breaks {
        return quoted(text, indent, is_key);
    }
    let mut letters = text.chars();
    let first = letters.next();
    let second = letters.next();
    let is_unclear = first.is_some_and(|first| "\n\t ,[]{}#&*!|>'\"%@`".contains(first))
        || (matches!(first, Some('?' | '-')) && second.is_none_or(is_blank))
        || has_pair(text, |one| one == '\n' || one == ':', is_blank)
        || has_pair(text, is_blank, |two| two == '\n')
        || has_pair(text, |one| one == '\n' || is_blank(one), |two| two == '#')
        || text.ends_with(['\n', '\t', ' ', ':']);
    if is_unclear && (is_key || !breaks) {
        return quoted(text, indent, is_key);
    }
    if breaks {
        return block(text, indent);
    }
    if is_key && indent == "  " && has_marker(text) {
        return quoted(text, indent, is_key);
    }
    if scalars::meaning(text).is_some() {
        return quoted(text, indent, is_key);
    }
    text.into()
}

fn quoted(text: &str, indent: &str, is_key: bool) -> String {
    if text.contains(['\'', '\n']) || !text.contains('"') {
        return double_quoted(text, indent, is_key);
    }
    format!("'{text}'")
}

/// Puts something after each run of line breaks. The one at the end counts only if asked.
fn after_breaks(text: &str, added: &str, even_last: bool) -> String {
    let mut written = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        written.push(letter);
        let next = letters.peek();
        if letter == '\n' && next != Some(&'\n') && (even_last || next.is_some()) {
            written.push_str(added);
        }
    }
    written
}

fn double_quoted(text: &str, indent: &str, is_key: bool) -> String {
    const SHORTEST_ON_LINES: usize = 40;
    let json = js::json_text(&text);
    let on_one_line = is_key || js::length(&json) < SHORTEST_ON_LINES;
    let mut written = String::with_capacity(json.len());
    let mut rest = json.as_str();
    while let Some(letter) = rest.chars().next() {
        // A space before a line break has to be kept from being folded into it.
        if rest.starts_with(" \\n") {
            written.push_str("\\ ");
            rest = rest.get(1..).unwrap_or_default();
        } else if !rest.starts_with('\\') {
            written.push(letter);
            rest = rest.get(letter.len_utf8()..).unwrap_or_default();
            continue;
        }
        if let Some(code) = rest.strip_prefix("\\u") {
            let (code, after) = code.split_at_checked(4).unwrap_or((code, ""));
            match code {
                "0000" => written.push_str("\\0"),
                "0007" => written.push_str("\\a"),
                "000b" => written.push_str("\\v"),
                "001b" => written.push_str("\\e"),
                code => match code.strip_prefix("00") {
                    Some(code) => {
                        written.push_str("\\x");
                        written.push_str(code);
                    }
                    None => {
                        written.push_str("\\u");
                        written.push_str(code);
                    }
                },
            }
            rest = after;
            continue;
        }
        let is_break = rest.starts_with("\\n");
        if !is_break || on_one_line || rest.get(2..3) == Some("\"") {
            let (escaped, after) = rest.split_at_checked(2).unwrap_or((rest, ""));
            written.push_str(escaped);
            rest = after;
            continue;
        }
        // The first line break is folded away.
        written.push_str("\n\n");
        rest = rest.get(2..).unwrap_or_default();
        while rest.starts_with("\\n") && rest.get(2..3) != Some("\"") {
            written.push('\n');
            rest = rest.get(2..).unwrap_or_default();
        }
        written.push_str(indent);
        if rest.starts_with(' ') {
            written.push('\\');
        }
    }
    written
}

/// Text of more than one line, each on its own.
fn block(text: &str, indent: &str) -> String {
    let without_blanks = text.trim_end_matches(is_blank);
    if without_blanks.len() < text.len() && without_blanks.ends_with('\n') {
        return quoted(text, indent, false);
    }
    let content = text.trim_end_matches(['\n', '\t', ' ']);
    let end = text.get(content.len()..).unwrap_or_default();
    let chomp = match end.find('\n') {
        None => "-",
        Some(at) if content.is_empty() || at + 1 != end.len() => "+",
        Some(_) => "",
    };
    let end = after_breaks(end.strip_suffix('\n').unwrap_or(end), indent, false);
    let opening = content.trim_start_matches(['\n', ' ']);
    let opening = content
        .get(..content.len() - opening.len())
        .unwrap_or_default();
    let start_at = opening.rfind('\n').map_or(0, |at| at + 1);
    let (start, content) = content.split_at_checked(start_at).unwrap_or(("", content));
    let start = after_breaks(start, indent, true);
    let content = after_breaks(content, indent, true);
    let size = if opening.contains(' ') { "2" } else { "" };
    format!("|{size}{chomp}\n{indent}{start}{content}{end}")
}
