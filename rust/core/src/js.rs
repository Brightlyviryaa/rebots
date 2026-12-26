//! The JavaScript behaviours that reach other programs: number text, string lengths and trimming.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::sync::LazyLock;

use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use icu_collator::options::CollatorOptions;
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC};
use serde_json::{Number, Value};

static COLLATOR: LazyLock<Option<CollatorBorrowed<'static>>> = LazyLock::new(|| {
    Collator::try_new(CollatorPreferences::default(), CollatorOptions::default()).ok()
});

static COUNTING: LazyLock<Option<CollatorBorrowed<'static>>> = LazyLock::new(|| {
    let mut preferences = CollatorPreferences::default();
    preferences.numeric_ordering = Some(CollationNumericOrdering::True);
    Collator::try_new(preferences, CollatorOptions::default()).ok()
});

/// Node reads base64 with or without its padding.
pub const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// All but what `encodeURIComponent` leaves as it is.
pub const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// All but what `encodeURI` leaves as it is.
pub const ADDRESS: &AsciiSet = &COMPONENT
    .remove(b';')
    .remove(b',')
    .remove(b'/')
    .remove(b'?')
    .remove(b':')
    .remove(b'@')
    .remove(b'&')
    .remove(b'=')
    .remove(b'+')
    .remove(b'$')
    .remove(b'#');

/// Integers up to here are exact in both languages.
const EXACT: f64 = 9_007_199_254_740_991.0;

/// `localeCompare` on a server that speaks English.
#[must_use]
pub fn compare(one: &str, two: &str) -> Ordering {
    match &*COLLATOR {
        Some(collator) => collator.compare(one, two),
        None => one.cmp(two),
    }
}

/// As [`compare`], with the option `numeric`: digits count as the number they write.
#[must_use]
pub fn compare_counting(one: &str, two: &str) -> Ordering {
    match &*COUNTING {
        Some(collator) => collator.compare(one, two),
        None => one.cmp(two),
    }
}

/// The last `width` digits of a number in base 36.
pub fn base36(mut value: u64, width: usize) -> String {
    let mut digits = Vec::with_capacity(width);
    for _ in 0..width {
        let digit = u32::try_from(value % 36).ok();
        digits.extend(digit.and_then(|digit| char::from_digit(digit, 36)));
        value /= 36;
    }
    digits.into_iter().rev().collect()
}

/// `String(value)`.
pub fn text_of(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number_text(number.as_f64().unwrap_or(f64::NAN)),
        Value::Array(all) => {
            let all = all.iter().map(|one| match one {
                Value::Null => String::new(),
                one => text_of(one),
            });
            all.collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".into(),
        Value::Null | Value::Bool(_) => value.to_string(),
    }
}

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

/// `Number(text)` when it is finite.
pub fn finite_number(text: &str) -> Option<f64> {
    let text = trim(text);
    let radix = match text.get(..2).unwrap_or_default() {
        "0x" | "0X" => 16,
        "0o" | "0O" => 8,
        "0b" | "0B" => 2,
        _ => return parse_number(text).filter(|number| number.is_finite()),
    };
    let digits = text.get(2..).filter(|digits| !digits.is_empty())?;
    parse_digits(digits, radix).filter(|number| number.is_finite())
}

/// The number these digits write when the radix is a power of two, rounded once.
pub fn parse_digits(digits: &str, radix: u32) -> Option<f64> {
    let mut number = 0_u64;
    let mut power = 0;
    for digit in digits.chars() {
        let digit = u64::from(digit.to_digit(radix)?);
        if number < 1 << 58 {
            number = number * u64::from(radix) + digit;
        } else {
            // More than a float holds. What is left out only decides which way it rounds.
            number |= u64::from(digit != 0);
            power += radix.ilog2();
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let number = number as f64;
    Some(number * f64::from(power).exp2())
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

/// The last `limit` UTF-16 units, without splitting a character.
pub fn suffix(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, character) in text.char_indices().rev() {
        units += character.len_utf16();
        if units > limit {
            return text.get(at + character.len_utf8()..).unwrap_or_default();
        }
    }
    text
}

/// What `\s` matches, which includes a byte order mark.
pub fn is_space(character: char) -> bool {
    (character.is_whitespace() && character != '\u{85}') || character == '\u{feff}'
}

/// `String.prototype.trim`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `String.prototype.trimEnd`.
pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

struct NumbersAsWritten;

impl serde_json::ser::Formatter for NumbersAsWritten {
    fn write_f64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: f64,
    ) -> std::io::Result<()> {
        writer.write_all(number_text(value).as_bytes())
    }

    #[allow(clippy::cast_precision_loss)]
    fn write_i64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: i64,
    ) -> std::io::Result<()> {
        self.write_f64(writer, value as f64)
    }

    #[allow(clippy::cast_precision_loss)]
    fn write_u64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: u64,
    ) -> std::io::Result<()> {
        self.write_f64(writer, value as f64)
    }
}

/// The text with one space between its words and none around them.
pub fn one_line(text: &str) -> String {
    let words = text.split(is_space).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

/// `JSON.stringify`: `serde_json` keeps the fraction of `1.0` and digits a double cannot hold.
pub fn json_text<T: serde::Serialize>(value: &T) -> String {
    let mut text = Vec::new();
    let mut writer = serde_json::Serializer::with_formatter(&mut text, NumbersAsWritten);
    // JSON values always serialize, and memory takes every write.
    let _ = value.serialize(&mut writer);
    String::from_utf8(text).unwrap_or_default()
}

/// `JSON.parse`. Text cut inside an emoji leaves half of it as an escape, which JavaScript accepts
/// and Rust strings cannot hold; it becomes the replacement character JavaScript also sends once
/// such text is written as UTF-8.
pub fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(&whole_escapes(text))
}

/// The UTF-16 unit of the `\uXXXX` escape that `text` starts with.
fn escaped_unit(text: &str) -> Option<u16> {
    let digits = text.strip_prefix("\\u")?.get(..4)?;
    let hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    u16::from_str_radix(digits, 16).ok().filter(|_| hex)
}

/// JSON whose escapes all stand for whole characters.
pub fn whole_escapes(text: &str) -> Cow<'_, str> {
    if !(text.contains("\\ud") || text.contains("\\uD")) {
        return Cow::Borrowed(text);
    }
    let mut whole = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        let (before, escape) = rest.split_at(at);
        whole.push_str(before);
        let after = |length| escape.get(length..).unwrap_or_default();
        let length = match escaped_unit(escape) {
            Some(0xd800..=0xdbff) if matches!(escaped_unit(after(6)), Some(0xdc00..=0xdfff)) => 12,
            Some(0xd800..=0xdfff) => {
                whole.push('\u{fffd}');
                rest = after(6);
                continue;
            }
            // Any other escape is a backslash and one ASCII character.
            _ => escape.chars().take(2).map(char::len_utf8).sum(),
        };
        whole.push_str(escape.get(..length).unwrap_or_default());
        rest = after(length);
    }
    whole.push_str(rest);
    Cow::Owned(whole)
}

/// `decodeURIComponent`, or nothing where it throws.
pub fn decode_component(text: &str) -> Option<Cow<'_, str>> {
    if !text.contains('%') {
        return Some(text.into());
    }
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let (digits, after) = rest.split_at_checked(2)?;
        bytes.push(hex_byte(digits)?);
        rest = after;
    }
    String::from_utf8(bytes).ok().map(Cow::Owned)
}

fn hex_byte(digits: &[u8]) -> Option<u8> {
    let digits = std::str::from_utf8(digits).ok()?;
    let hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    u8::from_str_radix(digits, 16).ok().filter(|_| hex)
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
        let value = serde_json::json!({"a": [1.0, 9_007_199_254_740_993_i64, 1e30], "b": "\u{1}é"});
        let text = "{\"a\":[1,9007199254740992,1e+30],\"b\":\"\\u0001é\"}";
        assert_eq!(json_text(&value), text);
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

    #[test]
    fn accepts_text_cut_inside_an_emoji() {
        let cases = [
            (r#""\ud83d\ude00""#, "😀"),
            (r#""a\ud83d""#, "a\u{fffd}"),
            (r#""\ude00\uD83D\ud83d\ude00é\n""#, "\u{fffd}\u{fffd}😀é\n"),
            (r#""\\ud83d \u0041""#, "\\ud83d A"),
        ];
        for (json, text) in cases {
            assert_eq!(parse_json::<String>(json).unwrap(), text);
        }
        assert!(parse_json::<String>(r#""\ud83"#).is_err());
        assert!(parse_json::<String>("\"\\").is_err());
    }
}
