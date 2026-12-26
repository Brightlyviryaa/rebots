//! Reads and writes `SKILL.md`: what is known about a skill as YAML between two lines of `---`,
//! and then what to do.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::client_error::{ClientError, Kind};
use crate::js;
use crate::yaml::{self, Map, Value};

const DEEPEST: usize = 32;
const LONGEST_NAME: usize = 80;
const LONGEST_DESCRIPTION: usize = 2000;
const NAME_TOO_LONG: &str = "Skill name must be at most 80 characters.";
const DESCRIPTION_TOO_LONG: &str = "Skill description must be at most 2000 characters.";
const TOO_DEEP: &str = "SKILL.md frontmatter is nested too deeply.";

#[derive(Debug)]
pub struct SkillFile {
    pub name: String,
    pub description: String,
    pub body: String,
    /// Everything the file says about the skill, also what is not known here.
    pub fields: Map,
}

impl SkillFile {
    pub fn read(text: &str) -> Result<Self, String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let Some((fields, body)) = split(text) else {
            return Err("SKILL.md must start with YAML frontmatter (--- ... ---).".into());
        };
        let fields = text.get(fields).unwrap_or_default();
        let Value::Map(fields) = read_fields(&format!("{fields}\n"))? else {
            return Err("SKILL.md frontmatter must be a YAML object.".into());
        };
        let name = shown(fields.get("name"));
        let description = shown(fields.get("description"));
        let wrong = if name.is_empty() {
            "SKILL.md frontmatter requires name."
        } else if description.is_empty() {
            "SKILL.md frontmatter requires description."
        } else if js::length(&name) > LONGEST_NAME {
            NAME_TOO_LONG
        } else if js::length(&description) > LONGEST_DESCRIPTION {
            DESCRIPTION_TOO_LONG
        } else {
            return Ok(Self {
                name,
                description,
                body: without_first_break(body).into(),
                fields: Arc::unwrap_or_clone(fields),
            });
        };
        Err(wrong.into())
    }
}

/// Writes a skill. `fields` is what an earlier file said about it.
pub fn write(
    name: &str,
    description: &str,
    body: &str,
    fields: Option<&Map>,
) -> Result<String, ClientError> {
    let (name, description) = (js::trim(name), js::trim(description));
    let wrong = if name.is_empty() {
        Some("Skill name is required.")
    } else if description.is_empty() {
        Some("Skill description is required.")
    } else if js::length(name) > LONGEST_NAME {
        Some(NAME_TOO_LONG)
    } else if js::length(description) > LONGEST_DESCRIPTION {
        Some(DESCRIPTION_TOO_LONG)
    } else {
        None
    };
    if let Some(wrong) = wrong {
        return Err(ClientError::new(Kind::BadRequest, wrong));
    }
    let mut others: Vec<(Arc<str>, Value)> = Vec::new();
    for (key, value) in fields.into_iter().flat_map(Map::iter) {
        if !matches!(&**key, "name" | "description") {
            assert_safe(value, 1).map_err(|wrong| ClientError::new(Kind::BadRequest, wrong))?;
            others.push((key.clone(), value.clone()));
        }
    }
    others.sort_by(|(one, _), (two, _)| js::compare(one, two));
    let known = [("name", name), ("description", description)];
    let known = known.map(|(key, value)| (key.into(), Value::Text(value.into())));
    let fields = yaml::write(&known.into_iter().chain(others).collect());
    let body = without_first_break(body);
    let gap = if body.starts_with('\n') { "" } else { "\n" };
    Ok(format!("---\n{fields}---\n{gap}{body}"))
}

fn without_first_break(text: &str) -> &str {
    let rest = text.strip_prefix("\r\n");
    rest.or_else(|| text.strip_prefix('\n')).unwrap_or(text)
}

fn is_blank(letter: char) -> bool {
    matches!(letter, ' ' | '\t')
}

/// What is after a line of `---`, if this starts with one.
fn after_fence(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---")?.trim_start_matches(is_blank);
    let broken = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'));
    broken.or_else(|| rest.is_empty().then_some(rest))
}

/// Where a skill's file tells what is known about it, without the lines of `---` around that.
pub fn front(text: &str) -> Option<Range<usize>> {
    split(text).map(|(front, _)| front)
}

/// Where what is known about the skill is, and what comes after it.
fn split(text: &str) -> Option<(Range<usize>, &str)> {
    let start = text.trim_start_matches(js::is_space);
    // Without a further line there is only the first fence.
    let rest = after_fence(start).filter(|_| start.contains('\n'))?;
    let from = text.len() - rest.len();
    rest.match_indices('\n').find_map(|(at, _)| {
        let (fields, after) = rest.split_at_checked(at)?;
        let after = after_fence(after.strip_prefix('\n')?)?;
        let fields = fields.strip_suffix('\r').unwrap_or(fields);
        Some((from..from + fields.len(), after))
    })
}

fn shown(value: Option<&Value>) -> String {
    match value {
        Some(Value::Text(text)) => js::trim(text).into(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(value)) if value.is_nan() => "NaN".into(),
        Some(Value::Number(value)) => js::number_text(*value),
        _ => String::new(),
    }
}

fn read_safely(text: &str) -> Result<Value, String> {
    let value = yaml::read(text).map_err(|error| match error {
        yaml::Error::Invalid(message) => message,
        yaml::Error::TooDeep => TOO_DEEP.into(),
    })?;
    assert_safe(&value, 0)?;
    Ok(value)
}

fn assert_safe(value: &Value, depth: usize) -> Result<(), &'static str> {
    visit(value, depth, &mut HashMap::new())
}

/// `checked` holds how deep each list and map was when it was looked at, since one of them can
/// stand in many places.
fn visit(
    value: &Value,
    depth: usize,
    checked: &mut HashMap<usize, usize>,
) -> Result<(), &'static str> {
    if depth > DEEPEST {
        return Err(TOO_DEEP);
    }
    let mut is_new = |at: usize| {
        let is_new = checked.get(&at).is_none_or(|known| *known < depth);
        if is_new {
            checked.insert(at, depth);
        }
        is_new
    };
    match value {
        Value::Cycle => Err("SKILL.md frontmatter cannot contain recursive YAML aliases."),
        Value::List(items) if is_new(Arc::as_ptr(items).addr()) => {
            let mut items = items.iter();
            items.try_for_each(|item| visit(item, depth + 1, checked))
        }
        Value::Map(map) if is_new(Arc::as_ptr(map).addr()) => {
            let mut map = map.iter();
            map.try_for_each(|(_, value)| visit(value, depth + 1, checked))
        }
        _ => Ok(()),
    }
}

/// Reads what is known about a skill, also as older versions and people write it.
fn read_fields(text: &str) -> Result<Value, String> {
    let text = with_null_names(text);
    let error = match read_safely(&text) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    // How far a text of more than one line is indented, inside of it.
    let mut block = None;
    let lines = text.split('\n').map(|line| {
        let content = line.trim_start_matches(js::is_space);
        let indent = js::length(line) - js::length(content);
        if block.is_some_and(|block| content.is_empty() || indent > block) {
            return line.to_owned();
        }
        block = opens_block(line).then_some(indent);
        if block.is_some() {
            return line.to_owned();
        }
        let content = line.trim_start_matches(is_blank);
        let blanks = line.get(..line.len() - content.len()).unwrap_or_default();
        let line = format!("{}{content}", blanks.replace('\t', "  "));
        with_known_escapes(with_quoted_colons(with_quoted_values(&line)))
    });
    let repaired = lines.collect::<Vec<_>>().join("\n");
    if repaired == text {
        return Err(error);
    }
    read_safely(&repaired)
}

fn opens_block(line: &str) -> bool {
    let value = line
        .split_once(':')
        .map_or("", |(_, value)| js::trim(value));
    let sign = match value.split_once('#') {
        Some((sign, _)) if sign.ends_with(is_blank) => js::trim_end(sign),
        _ => value,
    };
    let sign = sign.strip_prefix(['>', '|']);
    sign.is_some_and(|sign| sign.chars().all(|one| matches!(one, '1'..='9' | '+' | '-')))
}

/// The name of a field that is a text, and where its value starts.
fn known_field(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    let value_text = value.trim_start_matches(is_blank);
    let is_known = matches!(key, "name" | "description") && value_text.len() < value.len();
    is_known.then_some((key, value_text))
}

/// Changes each line of a text, whatever ends it.
fn on_lines(text: &str, ends: &[char], change: impl Fn(&str) -> Option<String>) -> String {
    let lines = text.split_inclusive(ends).map(|line| {
        let content = line.trim_end_matches(ends);
        match change(content) {
            Some(changed) => changed + line.get(content.len()..).unwrap_or_default(),
            None => line.to_owned(),
        }
    });
    lines.collect()
}

/// A skill can be called "null".
fn with_null_names(text: &str) -> String {
    on_lines(text, &['\n', '\r', '\u{2028}', '\u{2029}'], |line| {
        let (key, value) = known_field(line)?;
        let is_null = value.trim_end_matches(is_blank) == "null";
        is_null.then(|| format!("{key}: \"null\""))
    })
}

/// Quotes a name or a description that is no YAML.
fn with_quoted_values(text: &str) -> String {
    on_lines(text, &['\r'], |line| {
        let (key, value) = known_field(line)?;
        let is_fine = value.starts_with(['"', '\'', '>', '|']) || yaml::is_valid(value);
        (!is_fine).then(|| format!("{key}: {}", js::json_text(&value)))
    })
}

/// Quotes a value with a colon in it, which YAML reads as a further field.
fn with_quoted_colons(line: String) -> String {
    let Some((key, rest)) = line.split_once(':') else {
        return line;
    };
    let name = key.trim_start_matches(is_blank);
    let in_list = name.strip_prefix('-');
    let name = match in_list.map(|name| (name, name.trim_start_matches(is_blank))) {
        Some((after, name)) if name.len() < after.len() => name,
        _ => name,
    };
    let is_name = name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && name
            .chars()
            .all(|one| one.is_ascii_alphanumeric() || matches!(one, '_' | '-'));
    let value = rest.trim_start_matches(is_blank);
    let is_plain = !value.starts_with(['"', '\'', '{', '[', '|', '>', '!', '&', '*', '?']);
    let has_colon = value.contains(": ") || value.contains(":\t");
    if !is_name || value.len() == rest.len() || !is_plain || !has_colon {
        return line;
    }
    let start = line.get(..line.len() - value.len()).unwrap_or_default();
    format!("{start}{}", js::json_text(&value))
}

/// Keeps a backslash in quotes that YAML knows no meaning for.
fn with_known_escapes(text: String) -> String {
    if yaml::is_valid(&text) {
        return text;
    }
    let mut written = String::with_capacity(text.len());
    let mut start = 0;
    let mut quote = None;
    let mut letters = text.char_indices();
    while let Some((at, letter)) = letters.next() {
        match (letter, quote) {
            ('\n' | '\r', _) => quote = None,
            ('\\', Some(_)) => {
                letters.next();
            }
            ('"', None) => quote = Some(at),
            ('"', Some(opened)) => {
                written.push_str(text.get(start..opened).unwrap_or_default());
                escape(text.get(opened..=at).unwrap_or_default(), &mut written);
                start = at + 1;
                quote = None;
            }
            _ => {}
        }
    }
    written.push_str(text.get(start..).unwrap_or_default());
    written
}

fn escape(quoted: &str, written: &mut String) {
    let mut rest = quoted;
    while let Some(at) = rest.find('\\') {
        let (before, escaped) = rest.split_at_checked(at).unwrap_or((rest, ""));
        written.push_str(before);
        let digits = |count: usize| {
            let digits = escaped.get(2..2 + count);
            digits.filter(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()))
        };
        let length = match escaped.chars().nth(1) {
            Some('"' | '\\' | '/' | '0' | 'a' | 'b' | 't' | 'n' | 'v' | 'f' | 'r' | 'e' | 'N')
            | Some('_' | 'L' | 'P') => 2,
            Some('x') if digits(2).is_some() => 4,
            Some('u') if digits(4).is_some() => 6,
            Some('U') if digits(8).is_some() => 10,
            _ => {
                written.push('\\');
                1
            }
        };
        let (escape, after) = escaped.split_at_checked(length).unwrap_or((escaped, ""));
        written.push_str(escape);
        rest = after;
    }
    written.push_str(rest);
}
