//! Reads and writes the YAML that `parity/yaml.mjs` sends, a text a line, so that it can compare
//! the answers with those of the JavaScript package.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::{
    js,
    yaml::{Error, Value, is_valid, read, write},
};

fn shown(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Cycle => "<cycle>".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) if *value == 0.0 && value.is_sign_negative() => "-0".into(),
        Value::Number(value) if value.is_nan() => "NaN".into(),
        Value::Number(value) => js::number_text(*value),
        Value::Text(value) => js::json_text(&value.as_ref()),
        Value::List(items) => {
            let items: Vec<_> = items.iter().map(shown).collect();
            format!("[{}]", items.join(","))
        }
        Value::Map(map) => {
            let entries = map.iter();
            let entries = entries
                .map(|(key, value)| format!("{}:{}", js::json_text(&key.as_ref()), shown(value)));
            format!("{{{}}}", entries.collect::<Vec<_>>().join(","))
        }
    }
}

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let text: String = serde_json::from_str(&line.unwrap()).unwrap();
        let read = read(&text);
        let answer = match &read {
            Ok(value) => shown(value),
            Err(Error::Invalid(message)) => format!("ERROR {message}"),
            Err(Error::TooDeep) => "TOO DEEP".into(),
        };
        let written = match &read {
            Ok(Value::Map(map)) if !answer.contains("<cycle>") => write(map),
            _ => String::new(),
        };
        let answer = (answer, written, is_valid(&text));
        writeln!(out, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
    }
}
