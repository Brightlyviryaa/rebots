//! Hides the values a piece of work must not repeat. Mirrors `redactSecrets` in
//! `packages/core/src/messages/events.ts`, but for coordinates that are written another way.

use aho_corasick::AhoCorasick;

use crate::connection_errors::{long_lines, replaced, stretches};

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
