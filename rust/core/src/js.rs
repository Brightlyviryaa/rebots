//! The JavaScript behaviours that reach other programs: number text, string lengths and trimming.

use serde_json::{Number, Value};

/// Integers up to here are exact in both languages.
const EXACT: f64 = 9_007_199_254_740_991.0;

/// `String(value)`.
pub fn number_text(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let size = value.abs();
    if !(1e-6..1e21).contains(&size) && value.is_finite() {
        let text = format!("{value:e}");
        return match text.split_once('e') {
            Some((digits, power)) if !power.starts_with('-') => format!("{digits}e+{power}"),
            _ => text,
        };
    }
    if value.is_nan() {
        "NaN".into()
    } else if value.is_infinite() {
        if value > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        value.to_string()
    }
}

/// A number as `JSON.stringify` writes it: whole numbers have no fraction.
pub fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() <= EXACT {
        #[allow(clippy::cast_possible_truncation)]
        return Value::from(value as i64);
    }
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// `Math.round`: halves go up.
pub fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `Number(text)` for the forms settings use. Hexadecimal and the like count as no number.
pub fn parse_number(text: &str) -> Option<f64> {
    let text = trim(text);
    if text.is_empty() {
        return Some(0.0);
    }
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if !digits.starts_with(|first: char| first.is_ascii_digit() || first == '.') {
        return None;
    }
    text.parse().ok()
}

/// `Number.isSafeInteger`, giving the integer.
pub fn safe_integer(value: f64) -> Option<i64> {
    #[allow(clippy::cast_possible_truncation)]
    (value.fract() == 0.0 && value.abs() <= EXACT).then_some(value as i64)
}

/// `String.prototype.length`.
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first `limit` UTF-16 units, without splitting a character.
pub fn prefix(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        units += character.len_utf16();
        if units > limit {
            return text.get(..at).unwrap_or_default();
        }
    }
    text
}

/// `String.prototype.trim`, which also removes a byte order mark.
pub fn trim(text: &str) -> &str {
    text.trim_matches(|character: char| {
        (character.is_whitespace() && character != '\u{85}') || character == '\u{feff}'
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers_as_javascript_does() {
        let cases = [
            (0.1, "0.1"),
            (-0.0, "0"),
            (640.0, "640"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (123_456_789_012.5, "123456789012.5"),
        ];
        for (value, text) in cases {
            assert_eq!(number_text(value), text);
        }
        assert_eq!(number(2.0).to_string(), "2");
        assert_eq!(number(-2.5).to_string(), "-2.5");
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(parse_number(" 1e3 "), Some(1_000.0));
        assert_eq!(parse_number("inf"), None);
        assert_eq!(parse_number("2x"), None);
    }

    #[test]
    fn counts_and_cuts_by_utf16_units() {
        assert_eq!(length("a😀"), 3);
        assert_eq!(prefix("a😀b", 2), "a");
        assert_eq!(prefix("a😀b", 3), "a😀");
        assert_eq!(trim("\u{feff} x\u{a0}"), "x");
    }
}
