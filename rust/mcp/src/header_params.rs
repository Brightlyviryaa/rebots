//! Tools can ask for some of their arguments as headers too. Mirrors `mcpHeaderParams` in
//! `packages/adapters/src/mcp/mcp-param-headers.ts`.

use std::collections::BTreeSet;

use serde_json::Value;

const MOST: usize = 32;
const MOST_BYTES: usize = 8 * 1024;
const LONGEST_LINE: usize = 4 * 1024;
const DEEPEST: usize = 64;

const CHILDREN: [&str; 11] = [
    "not",
    "if",
    "then",
    "else",
    "items",
    "contains",
    "propertyNames",
    "additionalProperties",
    "unevaluatedItems",
    "unevaluatedProperties",
    "additionalItems",
];
const LISTS: [&str; 4] = ["allOf", "anyOf", "oneOf", "prefixItems"];
const MAPS: [&str; 5] = [
    "$defs",
    "definitions",
    "patternProperties",
    "dependentSchemas",
    "dependencies",
];

fn is_header_name(name: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&byte);
    !name.is_empty() && name.bytes().all(is_part)
}

/// Whether the headers that a tool's schema asks for can be sent. The protocol has people leave
/// out a tool that asks for others.
pub fn can_be_sent(schema: &Value) -> bool {
    let mut names = BTreeSet::new();
    let mut bytes = 0;
    // Only what is reached through properties alone has one place among the arguments.
    let mut pending = vec![(schema, Some(0))];
    while let Some((value, depth)) = pending.pop() {
        if depth.is_some_and(|depth| depth > DEEPEST) {
            return false;
        }
        let Value::Object(node) = value else {
            continue;
        };
        if let Some(name) = node.get("x-mcp-header") {
            let name = name.as_str().filter(|name| is_header_name(name));
            let kind = node.get("type").and_then(Value::as_str);
            let is_plain = matches!(kind, Some("integer" | "string" | "boolean"));
            let Some(name) = name.filter(|_| is_plain && depth.is_some_and(|depth| depth > 0))
            else {
                return false;
            };
            let line = "mcp-param-".len() + name.len() + 4;
            bytes += line;
            let is_new = names.insert(name.to_ascii_lowercase());
            if !is_new || names.len() > MOST || line > LONGEST_LINE || bytes > MOST_BYTES {
                return false;
            }
        }
        if let Some(Value::Object(properties)) = node.get("properties") {
            let deeper = depth.map(|depth| depth + 1);
            pending.extend(properties.values().map(|child| (child, deeper)));
        }
        for key in CHILDREN.iter().chain(&LISTS).chain(&MAPS) {
            match node.get(*key) {
                Some(Value::Array(list)) => pending.extend(list.iter().map(|it| (it, None))),
                Some(Value::Object(map)) if MAPS.contains(key) => {
                    pending.extend(map.values().map(|it| (it, None)));
                }
                Some(child @ Value::Object(_)) => pending.push((child, None)),
                _ => {}
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_plain_arguments_with_one_place_become_headers() {
        let asks = |name: &str| json!({ "type": "string", "x-mcp-header": name });
        let of = |properties: Value| json!({ "type": "object", "properties": properties });
        assert!(can_be_sent(&of(
            json!({ "a": asks("Team"), "b": of(json!({ "c": asks("x") })) })
        )));
        assert!(!can_be_sent(&of(
            json!({ "a": asks("Team"), "b": asks("team") })
        )));
        assert!(!can_be_sent(&of(json!({ "a": asks("two words") }))));
        assert!(!can_be_sent(&of(json!({ "a": { "items": asks("x") } }))));
        assert!(!can_be_sent(&of(
            json!({ "a": { "type": "array", "x-mcp-header": "x" } })
        )));
        assert!(!can_be_sent(&asks("root")));
        let mut deep = asks("x");
        for _ in 0..=DEEPEST {
            deep = of(json!({ "a": deep }));
        }
        assert!(!can_be_sent(&deep));
    }
}
