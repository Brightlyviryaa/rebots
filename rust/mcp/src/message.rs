//! What a tool server says, read as strictly as the TypeScript library reads it.

use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::{Map, Value};

/// A message, or a part of one, that is not what the protocol says.
pub const INVALID: &str = "ZodError";

pub fn invalid(place: &str, expected: &str) -> Failure {
    Failure::named(INVALID, format!("Invalid answer at {place}: {expected}"))
}

type Checked = Result<(), Failure>;

/// Reads the fields of one object, and names the ones that are wrong.
pub struct Fields<'a> {
    pub of: &'a Map<String, Value>,
    pub place: String,
}

impl<'a> Fields<'a> {
    pub fn new(value: &'a Value, place: impl Into<String>) -> Result<Self, Failure> {
        let place = place.into();
        match value {
            Value::Object(of) => Ok(Self { of, place }),
            _ => Err(invalid(&place, "expected object")),
        }
    }

    pub fn at(&self, name: &str) -> String {
        format!("{}.{name}", self.place)
    }

    pub fn check(&self, name: &str, expected: &str, fits: fn(&Value) -> bool) -> Checked {
        match self.of.get(name) {
            Some(value) if !fits(value) => Err(invalid(&self.at(name), expected)),
            _ => Ok(()),
        }
    }

    pub fn texts(&self, names: &[&str]) -> Checked {
        let mut names = names.iter();
        names.try_for_each(|name| self.check(name, "expected string", Value::is_string))
    }

    pub fn flags(&self, names: &[&str]) -> Checked {
        let mut names = names.iter();
        names.try_for_each(|name| self.check(name, "expected boolean", Value::is_boolean))
    }

    /// Objects, or lists, which JavaScript counts among them.
    pub fn objects(&self, names: &[&str]) -> Checked {
        let mut names = names.iter();
        names.try_for_each(|name| self.check(name, "expected object", is_object))
    }

    pub fn text(&self, name: &str) -> Result<&'a str, Failure> {
        let text = self.of.get(name).and_then(Value::as_str);
        text.ok_or_else(|| invalid(&self.at(name), "expected string"))
    }

    pub fn list(&self, name: &str) -> Result<Option<&'a Vec<Value>>, Failure> {
        match self.of.get(name) {
            None => Ok(None),
            Some(Value::Array(list)) => Ok(Some(list)),
            Some(_) => Err(invalid(&self.at(name), "expected array")),
        }
    }

    pub fn text_list(&self, name: &str) -> Checked {
        let mut items = self.list(name)?.into_iter().flatten();
        if items.all(Value::is_string) {
            return Ok(());
        }
        Err(invalid(&self.at(name), "expected strings"))
    }

    /// The fields of an object that need not be there.
    pub fn within(&self, name: &str) -> Result<Option<Fields<'a>>, Failure> {
        let value = self.of.get(name);
        value
            .map(|value| Self::new(value, self.at(name)))
            .transpose()
    }

    /// The part that any message or result may carry about itself.
    pub fn about(&self) -> Checked {
        let Some(about) = self.within("_meta")? else {
            return Ok(());
        };
        about.check("progressToken", "expected string or integer", is_id)?;
        if let Some(task) = about.within("io.modelcontextprotocol/related-task")? {
            task.text("taskId")?;
        }
        Ok(())
    }
}

pub fn is_object(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

fn is_integer(value: &Value) -> bool {
    let number = value.as_f64();
    number.is_some_and(|number| js::safe_integer(number).is_some())
}

fn is_id(value: &Value) -> bool {
    value.is_string() || is_integer(value)
}

/// Where a text that is no JSON from its first word on stops being any. Counts characters.
fn wrong_from(text: &str) -> Option<usize> {
    let is_space = |letter: &char| matches!(letter, ' ' | '\t' | '\r' | '\n');
    let start = text.chars().take_while(is_space).count();
    let word: Vec<char> = text.chars().skip(start).take(5).collect();
    let known = match word.first()? {
        '{' | '[' | '"' | '-' | '0'..='9' => return None,
        't' => "true",
        'f' => "false",
        'n' => "null",
        _ => return Some(start),
    };
    let same = known
        .chars()
        .zip(&word)
        .take_while(|(one, other)| one == *other);
    let same = same.count();
    (same < known.len() && same < word.len()).then_some(start + same)
}

/// Reads JSON, and says what is wrong with it as JavaScript does where that is common: a page or
/// a sentence in its place.
pub fn json(text: &str) -> Result<Value, Failure> {
    js::parse_json(text).map_err(|error| {
        let syntax = |message: String| Failure::named("SyntaxError", message);
        if ["undefined", "NaN", "Infinity", "[object Object]"].contains(&text) {
            return syntax(format!("\"{text}\" is not valid JSON"));
        }
        let Some(at) = wrong_from(text) else {
            return syntax(match error.is_eof() {
                true => "Unexpected end of JSON input".into(),
                false => format!("The answer is not valid JSON: {error}"),
            });
        };
        const AROUND: usize = 10;
        let mut shown = text.chars().skip(at.saturating_sub(AROUND));
        let letter = text.chars().nth(at).unwrap_or_default();
        let (mut before, mut after) = ("", "");
        let shown: String = if js::length(text) <= 2 * AROUND {
            text.into()
        } else {
            before = if at < AROUND { "" } else { "..." };
            after = if at + AROUND < js::length(text) {
                "..."
            } else {
                ""
            };
            let shown: String = shown.by_ref().take(at.min(AROUND) + AROUND).collect();
            shown
        };
        let shown = format!("{before}\"{shown}\"{after}");
        syntax(format!(
            "Unexpected token '{letter}', {shown} is not valid JSON"
        ))
    })
}
