//! What tells one action of a run from another. Mirrors
//! `packages/core/src/node/approval-effect-key.ts`.

use serde_json::Value;

use crate::js::json_text;
use crate::sealed::digest;

/// Writes a value the same however its fields are ordered.
fn write(value: &Value, to: &mut String) {
    let mut separator = "";
    match value {
        Value::Array(items) => {
            to.push('[');
            for item in items {
                to.push_str(separator);
                write(item, to);
                separator = ",";
            }
            to.push(']');
        }
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by(|(one, _), (other, _)| one.encode_utf16().cmp(other.encode_utf16()));
            to.push('{');
            for (name, value) in fields {
                to.push_str(separator);
                to.push_str(&json_text(name));
                to.push(':');
                write(value, to);
                separator = ",";
            }
            to.push('}');
        }
        plain => to.push_str(&json_text(plain)),
    }
}

/// The key of what a run does with a tool and these arguments.
pub fn effect_key(run: &str, tool: &str, arguments: &Value) -> String {
    let mut text = String::new();
    write(arguments, &mut text);
    format!("{run}:{tool}:{}", digest(&text))
}
