//! Hides the values a piece of work must not repeat. Mirrors `redactSecrets` in
//! `packages/core/src/messages/events.ts`, but for coordinates that are written another way.

use aho_corasick::AhoCorasick;

use crate::connection_errors::{long_lines, replaced, stretches};
use crate::patterns::Pattern;

const MARKER: &str = "[redacted]";

/// The text without the values, or none of it if they cannot be looked for.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let values = secrets.iter().map(String::as_str);
    let values = values.flat_map(|value| std::iter::once(value).chain(long_lines(value)));
    let mut values = values.filter(|value| !value.is_empty()).peekable();
    if values.peek().is_none() {
        return text.to_owned();
    }
    match AhoCorasick::new(values) {
        Ok(values) => replaced(text, stretches(&values, text), MARKER),
        Err(_) => MARKER.into(),
    }
}

static ASSIGNED: Pattern = Pattern::new(
    concat!(
        r#"(["']?\b(?:composio[_-]?api[_-]?key|access[_-]?token|refresh[_-]?token|id[_-]?token|"#,
        r#"session[_-]?token|client[_-]?secret|api[_-]?key|password|passwd|secret)\b["']?"#,
        r#"\s*[=:]\s*)(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|"#,
        r#"[^\s,&;}]+(?:;(?![A-Za-z0-9_]+[=:])[^\s,&;}]+)*)"#,
    ),
    "gi",
);
static NAMED_KEY: Pattern = Pattern::new(
    r#"COMPOSIO_API_KEY(?!\s*[=:])\s+(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\S+)"#,
    "gi",
);
/// One after the other, as each may leave part of what the next looks for.
static KEYS: [Pattern; 3] = [
    Pattern::new("ak_[A-Za-z0-9]+", "g"),
    Pattern::new("ck_[A-Za-z0-9]+", "g"),
    Pattern::new("sk-or-v1-[A-Za-z0-9]+", "g"),
];
static BEARER: Pattern = Pattern::new(r"Bearer\s+\S+", "gi");

/// A service's message without what looks like a credential. Mirrors `sanitizeIntegrationError` in
/// `packages/adapters/src/providers/integration/composio/composio-errors.ts`. A quote that is
/// never closed is looked for to the end of the text each time, so give it no long one.
pub fn without_credentials(text: &str) -> String {
    let text = ASSIGNED.replaced(text, Some(1), "\"[redacted]\"");
    let mut text = NAMED_KEY.replaced(&text, None, "COMPOSIO_API_KEY=[redacted]");
    for key in &KEYS {
        text = key.replaced(&text, None, MARKER);
    }
    BEARER.replaced(&text, None, "Bearer [redacted]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_that_overlap_leave_nothing_readable() {
        let redact = |text: &str, secrets: &[&str]| {
            let secrets: Vec<String> = secrets.iter().map(|&it| it.to_owned()).collect();
            redact(text, &secrets)
        };
        assert_eq!(
            redact("xabcdey", &["bcd", "abc", "cde", ""]),
            "x[redacted]y"
        );
        assert_eq!(redact("aabb", &["aa", "bb"]), "[redacted][redacted]");
        assert_eq!(redact("aaaaa", &["aa"]), "[redacted]");
        let key = "BEGIN KEY\r\nabcdefghijklmnop\nshort";
        assert_eq!(redact("abcdefghijklmnop short", &[key]), "[redacted] short");
        assert_eq!(redact("as it is", &[]), "as it is");
    }
}
