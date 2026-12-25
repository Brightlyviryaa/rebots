//! The form oRPC gives values on the wire: JSON, with a list of what JSON could not hold.

use rakazo_core::js;
use serde::Serialize;
use url::Url;

use crate::issue::{Issue, Segment};
use crate::value::{Object, Other, Value};

/// A request that is not in this form.
#[derive(Debug, PartialEq)]
pub struct Malformed;

/// The kinds of value the list names, by their number there.
const BIGINT: f64 = 0.0;
const DATE: f64 = 1.0;
const NAN: f64 = 2.0;
const UNDEFINED: f64 = 3.0;
const URL: f64 = 4.0;
const REGEXP: f64 = 5.0;
const SET: f64 = 6.0;
const MAP: f64 = 7.0;

const LONGEST_BIGINT: usize = 4_096;

/// Reads a request's body. Only JSON is read: a form a browser may send across sites without
/// asking, such as plain text, counts as no input.
pub fn decode_body(
    content_type: Option<&str>,
    disposition: bool,
    body: &str,
) -> Result<Value, Malformed> {
    let kind = content_type.unwrap_or_default();
    if disposition || !(kind.is_empty() || kind.starts_with("application/json")) {
        // Nothing in the contract takes a file, which is what a form would be for.
        let form = !disposition && kind.starts_with("multipart/form-data");
        return if form {
            Err(Malformed)
        } else {
            Ok(Value::Undefined)
        };
    }
    decode(body)
}

/// Reads one value.
pub fn decode(text: &str) -> Result<Value, Malformed> {
    if text.is_empty() {
        return Ok(Value::Undefined);
    }
    let mut body = match js::parse_json(text).map_err(|_| Malformed)? {
        Value::Object(body) => body,
        Value::Null => return Err(Malformed),
        _ => return Ok(Value::Undefined),
    };
    let mut take = |key| body.get_mut(key).map(std::mem::take).unwrap_or_default();
    let mut value = take("json");
    match take("meta") {
        Value::Undefined | Value::Null | Value::String(_) => {}
        Value::Array(notes) => {
            for note in &notes {
                restore(&mut value, note)?;
            }
        }
        _ => return Err(Malformed),
    }
    Ok(value)
}

/// Turns one value back into what the list says it was.
fn restore(root: &mut Value, note: &Value) -> Result<(), Malformed> {
    let Value::Array(note) = note else {
        return if note.is_nullish() {
            Err(Malformed)
        } else {
            Ok(())
        };
    };
    let Some((Value::Number(kind), path)) = note.split_first() else {
        return Ok(());
    };
    if !(BIGINT..=MAP).contains(kind) || kind.fract() != 0.0 {
        return Ok(());
    }
    let mut value = root;
    for segment in path {
        let key = match segment {
            Value::String(key) => key.clone(),
            Value::Number(index) => js::number_text(*index),
            _ => return Err(Malformed),
        };
        value = match value {
            Value::Object(object) => object.get_mut(&key),
            Value::Array(items) => key
                .parse::<usize>()
                .ok()
                .filter(|index| index.to_string() == key)
                .and_then(|index| items.get_mut(index)),
            _ => None,
        }
        .ok_or(Malformed)?;
    }
    *value = restored(*kind, std::mem::take(value))?;
    Ok(())
}

fn restored(kind: f64, value: Value) -> Result<Value, Malformed> {
    let empty = || Value::Object(Object::new());
    let (name, json) = match value {
        Value::Null if kind == UNDEFINED => return Ok(Value::Undefined),
        Value::Null if kind == NAN => return Ok(Value::Number(f64::NAN)),
        Value::Null if kind == DATE => ("Date", Value::Null),
        Value::String(text) if kind == DATE => ("Date", text.into()),
        Value::String(text) if kind == BIGINT => {
            let digits = text.strip_prefix('-').unwrap_or(&text);
            let whole = (1..=LONGEST_BIGINT).contains(&digits.len())
                && digits.bytes().all(|digit| digit.is_ascii_digit());
            if !whole {
                return Err(Malformed);
            }
            ("bigint", text.into())
        }
        Value::String(text) if kind == URL => {
            let url = Url::parse(&text).map_err(|_| Malformed)?;
            ("URL", String::from(url).into())
        }
        Value::String(text) if kind == REGEXP => {
            let pattern = text
                .strip_prefix('/')
                .and_then(|text| text.rsplit_once('/'));
            let flags = pattern.filter(|(pattern, _)| !pattern.is_empty());
            let known = |flag: u8| b"dgimsuvy".contains(&flag);
            if !flags.is_some_and(|(_, flags)| flags.bytes().all(known)) {
                return Err(Malformed);
            }
            ("RegExp", empty())
        }
        Value::Array(_) if kind == SET => ("Set", empty()),
        Value::Array(entries) if kind == MAP => {
            let pair = |entry: &Value| {
                matches!(entry, Value::Array(_) | Value::Object(_) | Value::Other(_))
            };
            if !entries.iter().all(pair) {
                return Err(Malformed);
            }
            ("Map", empty())
        }
        _ => return Err(Malformed),
    };
    let json = Box::new(json);
    Ok(Value::Other(Other { name, json }))
}

#[derive(Serialize)]
struct Envelope<'a> {
    #[serde(skip_serializing_if = "Value::is_undefined")]
    json: &'a Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    meta: Vec<Value>,
}

/// Writes one value.
pub fn encode(value: &Value) -> String {
    let mut meta = Vec::new();
    annotate(value, &mut Vec::new(), &mut meta);
    js::json_text(&Envelope { json: value, meta })
}

/// Lists what JSON cannot hold in a value.
fn annotate(value: &Value, path: &mut Vec<Segment>, notes: &mut Vec<Value>) {
    let mut note = |kind: f64, path: &[Segment]| {
        let path = path.iter().cloned().map(Value::from);
        notes.push(
            [Value::Number(kind)]
                .into_iter()
                .chain(path)
                .collect::<Vec<_>>()
                .into(),
        );
    };
    match value {
        Value::Number(number) if number.is_nan() => note(NAN, path),
        Value::Other(Other { name, .. }) => match *name {
            "bigint" => note(BIGINT, path),
            "Date" => note(DATE, path),
            "URL" => note(URL, path),
            _ => {}
        },
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                path.push(index.into());
                if item.is_undefined() {
                    notes.push(undefined_at(path));
                } else {
                    annotate(item, path, notes);
                }
                path.pop();
            }
        }
        Value::Object(object) => {
            for (key, value) in object.iter() {
                path.push(key.into());
                annotate(value, path, notes);
                path.pop();
            }
        }
        _ => {}
    }
}

fn undefined_at(path: &[Segment]) -> Value {
    let path = path.iter().cloned().map(Value::from);
    [Value::Number(UNDEFINED)]
        .into_iter()
        .chain(path)
        .collect::<Vec<_>>()
        .into()
}

/// An error as a client reads it.
pub struct Refusal<'a> {
    pub code: &'a str,
    pub status: u16,
    pub message: &'a str,
    pub data: Value,
}

impl Refusal<'_> {
    pub fn encode(self) -> String {
        let error: Object = [
            ("defined", Value::Bool(false)),
            ("code", self.code.into()),
            ("status", u32::from(self.status).into()),
            ("message", self.message.into()),
            ("data", self.data),
        ]
        .into_iter()
        .collect();
        encode(&error.into())
    }
}

/// What a client may read of the issues.
pub fn public_issues(issues: Vec<Issue>) -> Value {
    let issues = issues.into_iter().map(|issue| {
        let path: Vec<Value> = issue.path().cloned().map(Value::from).collect();
        let issue: Object = [
            ("message", Value::from(issue.message())),
            ("path", path.into()),
        ]
        .into_iter()
        .collect();
        Value::from(issue)
    });
    let issues: Vec<Value> = issues.collect();
    let data: Object = [("issues", issues)].into_iter().collect();
    data.into()
}
