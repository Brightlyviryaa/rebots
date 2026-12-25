//! What a value says, from how it is written. As `compose/resolve-flow-scalar.js`,
//! `compose/resolve-block-scalar.js` and `schema/core` do.

use super::{
    compose::Raw,
    units::{BREAK, RETURN, SPACE, TAB, text, unit},
};
use crate::js;

pub const TEXT: &str = "tag:yaml.org,2002:str";
/// Tags of values that JSON does not have.
pub const NOT_READ: &[&str] = &[
    "tag:yaml.org,2002:binary",
    "tag:yaml.org,2002:merge",
    "tag:yaml.org,2002:timestamp",
];
pub const NOT_READ_LISTS: &[&str] = &["tag:yaml.org,2002:omap", "tag:yaml.org,2002:pairs"];
pub const NOT_READ_MAPS: &[&str] = &["tag:yaml.org,2002:set"];

/// Told where something is wrong, counted from the start of the value.
type Wrong<'a> = &'a mut dyn FnMut(usize, String);

fn null(text: &str) -> Option<Raw> {
    matches!(text, "" | "~" | "null" | "Null" | "NULL").then_some(Raw::Null)
}

fn boolean(text: &str) -> Option<Raw> {
    match text {
        "true" | "True" | "TRUE" => Some(Raw::Bool(true)),
        "false" | "False" | "FALSE" => Some(Raw::Bool(false)),
        _ => None,
    }
}

fn are_digits(text: &str) -> bool {
    text.bytes().all(|one| one.is_ascii_digit())
}

fn integer(text: &str) -> Option<Raw> {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if !digits.is_empty() && are_digits(digits) {
        return text.parse().ok().map(Raw::Number);
    }
    let (digits, radix) = match text.strip_prefix("0o") {
        Some(digits) => (digits, 8),
        None => (text.strip_prefix("0x")?, 16),
    };
    if digits.is_empty() {
        return None;
    }
    js::parse_digits(digits, radix).map(Raw::Number)
}

fn float(text: &str) -> Option<Raw> {
    if matches!(text, ".nan" | ".NaN" | ".NAN") {
        return Some(Raw::Number(f64::NAN));
    }
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    if matches!(unsigned, ".inf" | ".Inf" | ".INF") {
        let value = if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
        return Some(Raw::Number(value));
    }
    let (number, power) = match unsigned.split_once(['e', 'E']) {
        Some((number, power)) => (number, Some(power)),
        None => (unsigned, None),
    };
    if let Some(power) = power {
        let power = power.strip_prefix(['-', '+']).unwrap_or(power);
        if power.is_empty() || !are_digits(power) {
            return None;
        }
    }
    let is_number = match number.split_once('.') {
        Some(("", part)) => !part.is_empty() && are_digits(part),
        Some((whole, part)) => are_digits(whole) && are_digits(part),
        None => power.is_some() && !number.is_empty() && are_digits(number),
    };
    if !is_number {
        return None;
    }
    text.parse().ok().map(Raw::Number)
}

/// What a plain value means, when that is not its text.
pub fn meaning(text: &str) -> Option<Raw> {
    null(text)
        .or_else(|| boolean(text))
        .or_else(|| integer(text))
        .or_else(|| float(text))
}

/// What a value means as what its tag says, when that is not its text.
pub fn meaning_as(tag: &str, text: &str) -> Option<Raw> {
    match tag.strip_prefix("tag:yaml.org,2002:")? {
        "null" => null(text),
        "bool" => boolean(text),
        "int" => integer(text),
        "float" => float(text),
        _ => None,
    }
}

pub fn plain(source: &[u16], wrong: Wrong) -> Vec<u16> {
    let first = source
        .first()
        .and_then(|first| char::from_u32((*first).into()));
    let bad = match first {
        Some('\t') => Some("a tab character".into()),
        Some(',') => Some("flow indicator character ,".into()),
        Some('%') => Some("directive indicator character %".into()),
        Some(first @ ('|' | '>')) => Some(format!("block scalar indicator {first}")),
        Some(first @ ('@' | '`')) => Some(format!("reserved character {first}")),
        _ => None,
    };
    if let Some(bad) = bad {
        wrong(0, format!("Plain value cannot start with {bad}"));
    }
    unfold(source)
}

pub fn single_quoted(source: &[u16], wrong: Wrong) -> Vec<u16> {
    let quote = unit('\'');
    if source.last() != Some(&quote) || source.len() == 1 {
        wrong(source.len(), "Missing closing 'quote".into());
    }
    let mut value = unfold(source.get(1..source.len().max(2) - 1).unwrap_or_default());
    let mut after_quote = false;
    value.retain(|one| {
        after_quote = *one == quote && !after_quote;
        *one != quote || after_quote
    });
    value
}

fn is_blank(one: u16) -> bool {
    one == SPACE || one == TAB
}

fn trim_start(mut line: &[u16]) -> &[u16] {
    while let [first, rest @ ..] = line
        && is_blank(*first)
    {
        line = rest;
    }
    line
}

fn trim_end(mut line: &[u16]) -> &[u16] {
    while let [rest @ .., last] = line
        && is_blank(*last)
    {
        line = rest;
    }
    line
}

/// Joins lines: one break becomes a space, and each more than one stays.
fn unfold(source: &[u16]) -> Vec<u16> {
    let mut lines = source.split(|one| *one == BREAK);
    let last = lines.next_back().unwrap_or_default();
    let mut lines = lines.map(|line| match line {
        [line @ .., RETURN] => line,
        line => line,
    });
    let Some(first) = lines.next() else {
        return source.to_vec();
    };
    let mut value = trim_end(first).to_vec();
    let mut gap = SPACE;
    for line in lines {
        let line = trim_end(trim_start(line));
        if !line.is_empty() {
            value.push(gap);
            value.extend_from_slice(line);
            gap = SPACE;
        } else if gap == BREAK {
            value.push(gap);
        } else {
            gap = BREAK;
        }
    }
    value.push(gap);
    value.extend_from_slice(trim_start(last));
    value
}

pub fn double_quoted(source: &[u16], wrong: Wrong) -> Vec<u16> {
    let get = |at: usize| source.get(at).copied();
    let blank = |at: usize| get(at).is_some_and(is_blank);
    let mut value = Vec::with_capacity(source.len());
    let mut at = 1;
    while at + 1 < source.len() {
        let Some(found) = get(at) else { break };
        if found == RETURN && get(at + 1) == Some(BREAK) {
            at += 1;
            continue;
        }
        if found == BREAK {
            at = fold(source, at, &mut value);
        } else if found == unit('\\') {
            at += 1;
            let next = get(at);
            let letter = next.and_then(|next| char::from_u32(next.into()));
            if let Some(escaped) = letter.and_then(escaped) {
                value.push(unit(escaped));
            } else if next == Some(BREAK) || (next == Some(RETURN) && get(at + 1) == Some(BREAK)) {
                // An escaped line break is nothing, nor is the space after it.
                at += usize::from(next == Some(RETURN));
                while blank(at + 1) {
                    at += 1;
                }
            } else if let Some(length) = match letter {
                Some('x') => Some(2),
                Some('u') => Some(4),
                Some('U') => Some(8),
                _ => None,
            } {
                let digits = source.get(at + 1..(at + 1 + length).min(source.len()));
                let digits = digits.unwrap_or_default();
                match code(digits, length) {
                    Some(code) => value.extend(code),
                    None => {
                        let raw = source.get(at - 1..at + 1 + digits.len());
                        let raw = raw.unwrap_or_default();
                        wrong(at - 1, format!("Invalid escape sequence {}", text(raw)));
                        value.extend_from_slice(raw);
                    }
                }
                at += length;
            } else {
                let raw = source.get(at - 1..(at + 1).min(source.len()));
                let raw = raw.unwrap_or_default();
                wrong(at - 1, format!("Invalid escape sequence {}", text(raw)));
                value.extend_from_slice(raw);
            }
        } else if is_blank(found) {
            // Space at the end of a line is not part of the text.
            let start = at;
            while blank(at + 1) {
                at += 1;
            }
            let ends_line = get(at + 1) == Some(BREAK)
                || (get(at + 1) == Some(RETURN) && get(at + 2) == Some(BREAK));
            if !ends_line {
                value.extend_from_slice(source.get(start..=at).unwrap_or_default());
            }
        } else {
            value.push(found);
        }
        at += 1;
    }
    if source.last() != Some(&unit('"')) || source.len() == 1 {
        wrong(source.len(), "Missing closing \"quote".into());
    }
    value
}

/// Folds the line break at `at` and those after it. Returns where the last of them is.
fn fold(source: &[u16], mut at: usize, value: &mut Vec<u16>) -> usize {
    let mut breaks = 0;
    while let Some(next) = source.get(at + 1).copied() {
        match next {
            BREAK => breaks += 1,
            RETURN if source.get(at + 2) == Some(&BREAK) => {}
            next if is_blank(next) => {}
            _ => break,
        }
        at += 1;
    }
    if breaks == 0 {
        value.push(SPACE);
    }
    value.extend(std::iter::repeat_n(BREAK, breaks));
    at
}

fn escaped(letter: char) -> Option<char> {
    Some(match letter {
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        'e' => '\u{1b}',
        'f' => '\u{c}',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'v' => '\u{b}',
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        ' ' | '"' | '/' | '\\' | '\t' => letter,
        _ => return None,
    })
}

/// The character with this number, which may be half of an emoji.
fn code(digits: &[u16], length: usize) -> Option<Vec<u16>> {
    let digits = text(digits);
    if digits.len() != length || !digits.bytes().all(|one| one.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(&digits, 16).ok()?;
    if let Ok(one) = u16::try_from(number) {
        return Some(vec![one]);
    }
    let letter = char::from_u32(number)?;
    Some(letter.encode_utf16(&mut [0; 2]).to_vec())
}

/// What the first line of a `|` or `>` block says.
pub struct Header {
    pub folds: bool,
    pub indent: usize,
    pub parent_indent: usize,
    pub chomp: Option<char>,
    pub at_root: bool,
}

struct Line<'a> {
    indent: usize,
    content: &'a [u16],
}

impl Line<'_> {
    fn is_empty(&self) -> bool {
        matches!(self.content, [] | [RETURN])
    }

    fn len(&self) -> usize {
        self.indent + self.content.len() + 1
    }
}

pub fn block(source: &[u16], header: &Header, wrong: Wrong) -> Vec<u16> {
    let line = |line: &'_ [u16]| line.iter().take_while(|one| **one == SPACE).count();
    let lines: Vec<_> = source
        .split(|one| *one == BREAK)
        .map(|text| Line {
            indent: line(text),
            content: text.get(line(text)..).unwrap_or_default(),
        })
        .collect();
    let mut end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(0, |last| last + 1);
    if end == 0 {
        let keeps = header.chomp == Some('+') && !source.is_empty();
        let breaks = if keeps { (lines.len() - 1).max(1) } else { 0 };
        return vec![BREAK; breaks];
    }
    let mut trim = header.parent_indent + header.indent;
    let mut offset = 0;
    let mut start = 0;
    for (at, line) in lines.iter().enumerate().take(end) {
        if line.is_empty() {
            if header.indent == 0 {
                trim = trim.max(line.indent);
            }
            offset += line.len();
            continue;
        }
        if line.indent < trim {
            let message = "Block scalars with more-indented leading empty lines must use an \
                           explicit indentation indicator";
            wrong(offset + line.indent, message.into());
        }
        if header.indent == 0 {
            trim = line.indent;
        }
        start = at;
        if trim == 0 && !header.at_root {
            wrong(
                offset,
                "Block scalar values in collections must be indented".into(),
            );
        }
        break;
    }
    if let Some(last) = lines.iter().rposition(|line| line.indent > trim) {
        end = end.max(last + 1);
    }
    let mut value = Vec::with_capacity(source.len());
    let spaces = |indent: usize| std::iter::repeat_n(SPACE, indent.saturating_sub(trim));
    for line in lines.iter().take(start) {
        value.extend(spaces(line.indent));
        value.push(BREAK);
    }
    let mut gap: &[u16] = &[];
    let mut was_indented = false;
    for line in lines.iter().take(end).skip(start) {
        offset += line.len();
        let mut indent = line.indent;
        let (content, ending) = match line.content {
            [content @ .., RETURN] => (content, 2),
            content => (content, 1),
        };
        if !content.is_empty() && indent < trim {
            let place = if header.indent > 0 {
                "explicit indentation indicator"
            } else {
                "first line"
            };
            wrong(
                offset - content.len() - ending,
                format!("Block scalar lines must not be less indented than their {place}"),
            );
            indent = 0;
        }
        if !header.folds {
            value.extend_from_slice(gap);
            value.extend(spaces(indent));
            value.extend_from_slice(content);
            gap = &[BREAK];
        } else if indent > trim || content.first() == Some(&TAB) {
            // Lines that are indented more keep their line breaks.
            if gap == [SPACE] {
                gap = &[BREAK];
            } else if !was_indented && gap == [BREAK] {
                gap = &[BREAK, BREAK];
            }
            value.extend_from_slice(gap);
            value.extend(spaces(indent));
            value.extend_from_slice(content);
            gap = &[BREAK];
            was_indented = true;
        } else if content.is_empty() {
            if gap == [BREAK] {
                value.push(BREAK);
            } else {
                gap = &[BREAK];
            }
        } else {
            value.extend_from_slice(gap);
            value.extend_from_slice(content);
            gap = &[SPACE];
            was_indented = false;
        }
    }
    match header.chomp {
        Some('-') => {}
        Some(_) => {
            for line in lines.iter().skip(end) {
                value.push(BREAK);
                value.extend(spaces(line.indent));
            }
            if value.last() != Some(&BREAK) {
                value.push(BREAK);
            }
        }
        None => value.push(BREAK),
    }
    value
}
