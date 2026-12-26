//! Reads the variables of a `.env` file.

use indexmap::IndexMap;
use rakazo_core::js::{is_space, trim, trim_end};

pub type Variables = IndexMap<String, String>;

pub fn read(text: &str) -> Variables {
    let mut variables = Variables::new();
    for line in text.split_inclusive('\n') {
        // Without the other half of a line break, a `\r` belongs to the value.
        let whole = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'));
        let line = whole.unwrap_or(line);
        if let Some((name, value)) = variable(line) {
            variables.insert(name.into(), value.into());
        }
    }
    variables
}

fn variable(line: &str) -> Option<(&str, &str)> {
    let start = line.trim_start_matches(is_space);
    let (name, value) = start.split_once('=')?;
    // The value ends with its line, and there are more line breaks than those that were split at.
    if value.contains(['\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let name = trim_end(name);
    let name = match name.strip_prefix("export") {
        Some(rest) if rest.starts_with(is_space) => trim(rest),
        _ => name,
    };
    let is_letter = |letter: char| letter.is_ascii_alphabetic() || letter == '_';
    let is_name = name.starts_with(is_letter) && name.chars().all(crate::text::is_word);
    // An object has no such property of its own in JavaScript.
    if !is_name || name == "__proto__" {
        return None;
    }
    let value = trim(value);
    Some((
        name,
        quoted(value).unwrap_or_else(|| without_comment(value)),
    ))
}

/// What is between the quote a value starts with and the first one only a comment follows.
fn quoted(value: &str) -> Option<&str> {
    let quote = value
        .chars()
        .next()
        .filter(|quote| matches!(quote, '"' | '\''))?;
    let mut letters = value.char_indices().skip(1);
    // Where the last quote is with nothing but blanks after it so far.
    let mut end = None;
    while let Some((at, letter)) = letters.next() {
        if letter == quote {
            end = Some(at);
        } else if letter == '#' && end.is_some() {
            break;
        } else if !is_space(letter) {
            end = None;
        }
        if letter == '\\' && quote == '"' {
            letters.next();
        }
    }
    value.get(1..end?)
}

fn without_comment(value: &str) -> &str {
    let comments = value
        .match_indices('#')
        .map(|(at, _)| value.get(..at).unwrap_or_default());
    let mut before = comments.filter(|before| before.ends_with(is_space));
    before.next().map_or(value, trim_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_ends_before_its_comment() {
        let text = "A='x # y' # z\r\nexport B=\"a\\\" #b\" #c\nC= d#e #f\n#D=1\nE='x\nF=\"\"";
        let all = read(text);
        let all: Vec<_> = all
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        assert_eq!(all, ["A=x # y", "B=a\\\" #b", "C=d#e", "E='x", "F="]);
    }
}
