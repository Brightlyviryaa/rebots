//! Checks what a person entered for a source, and says all that is wrong with it in the words of
//! the `zod` package, which is what people read.

use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::{Map, Value, json};

use crate::failure::setup;

/// More than anybody reads.
const MOST: usize = 1_000;

/// What a text has to be.
#[derive(Clone, Copy)]
pub enum Rule {
    Least(usize),
    Most(usize),
    /// Its shape, the pattern that JavaScript has for it, and what to say in place of the pattern.
    Shape(fn(&str) -> bool, &'static str, Option<&'static str>),
    Starts(&'static str),
    Never(fn(&str) -> bool, &'static str),
}

type Noted = (Vec<(&'static str, Value)>, String);

/// What is wrong with how long a text or a list is.
fn size(length: usize, rule: Rule, (origin, parts): (&str, &str)) -> Option<Noted> {
    let (code, size, name, sign, limit) = match rule {
        Rule::Least(least) if length < least => ("too_small", "small", "minimum", ">=", least),
        Rule::Most(most) if length > most => ("too_big", "big", "maximum", "<=", most),
        _ => return None,
    };
    let noted = vec![
        ("origin", origin.into()),
        ("code", code.into()),
        (name, limit.into()),
        ("inclusive", true.into()),
    ];
    let said = format!("Too {size}: expected {origin} to have {sign}{limit} {parts}");
    Some((noted, said))
}

const TEXT: (&str, &str) = ("string", "characters");
const LIST: (&str, &str) = ("array", "items");

/// What is wrong with a text by one rule: what zod notes of it, and how it says it.
fn broken(rule: Rule, text: &str) -> Option<Noted> {
    let format = |format: &str, name: &'static str, value: &str| {
        vec![
            ("origin", "string".into()),
            ("code", "invalid_format".into()),
            ("format", format.into()),
            (name, value.into()),
        ]
    };
    match rule {
        Rule::Least(_) | Rule::Most(_) => size(js::length(text), rule, TEXT),
        Rule::Shape(fits, pattern, said) => (!fits(text)).then(|| {
            let said = said.map(str::to_owned);
            let said =
                said.unwrap_or_else(|| format!("Invalid string: must match pattern {pattern}"));
            (format("regex", "pattern", pattern), said)
        }),
        Rule::Starts(start) => (!text.starts_with(start)).then(|| {
            let said = format!("Invalid string: must start with \"{start}\"");
            (format("starts_with", "prefix", start), said)
        }),
        Rule::Never(is_so, said) => {
            is_so(text).then(|| (vec![("code", "custom".into())], said.to_owned()))
        }
    }
}

fn kind(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

#[derive(Default)]
pub struct Checks {
    /// Where the value is that is looked at.
    path: Vec<Value>,
    wrong: Vec<Value>,
    /// How many values were of a wrong kind, so that nothing more can be said of them.
    unusable: usize,
}

impl Checks {
    /// What was read, or all that is wrong with it.
    pub fn finish<T>(self, read: Option<T>) -> Result<T, Failure> {
        match read.filter(|_| self.wrong.is_empty()) {
            Some(read) => Ok(read),
            None => {
                let wrong = serde_json::to_string_pretty(&self.wrong);
                Err(setup(wrong.unwrap_or_default()))
            }
        }
    }

    fn note(&mut self, noted: Vec<(&'static str, Value)>, said: &str) {
        if self.wrong.len() >= MOST {
            return;
        }
        let noted = noted
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value));
        let mut noted: Map<String, Value> = noted.collect();
        noted.insert("path".into(), self.path.clone().into());
        noted.insert("message".into(), said.into());
        self.wrong.push(noted.into());
    }

    /// Notes something that holds for the whole value.
    pub fn say(&mut self, said: &str) {
        if self.wrong.len() < MOST {
            let path = &self.path;
            self.wrong
                .push(json!({ "code": "custom", "message": said, "path": path }));
        }
    }

    /// Looks at what is under this name or number.
    pub fn at<T>(&mut self, place: impl Into<Value>, look: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(place.into());
        let seen = look(self);
        self.path.pop();
        seen
    }

    fn of_kind(&mut self, expected: &str, value: Option<&Value>) {
        self.unusable += 1;
        let received = kind(value);
        let noted = vec![
            ("expected", expected.into()),
            ("code", "invalid_type".into()),
        ];
        let said = format!("Invalid input: expected {expected}, received {received}");
        self.note(noted, &said);
    }

    fn rules(&mut self, text: &str, rules: &[Rule]) -> Option<()> {
        let mut is_fine = true;
        for (noted, said) in rules.iter().filter_map(|rule| broken(*rule, text)) {
            self.note(noted, &said);
            is_fine = false;
        }
        is_fine.then_some(())
    }

    pub fn text(&mut self, value: Option<&Value>, rules: &[Rule]) -> Option<Value> {
        let Some(Value::String(text)) = value else {
            self.of_kind("string", value);
            self.sizes(value, rules);
            return None;
        };
        self.rules(text, rules)?;
        value.cloned()
    }

    pub fn one_of(&mut self, value: Option<&Value>, known: &[&str]) -> Option<Value> {
        let text = value.and_then(Value::as_str);
        if text.is_some_and(|text| known.contains(&text)) {
            return value.cloned();
        }
        self.unusable += 1;
        let noted = vec![("code", "invalid_value".into()), ("values", known.into())];
        let known: Vec<String> = known.iter().map(|one| format!("\"{one}\"")).collect();
        let said = format!("Invalid option: expected one of {}", known.join("|"));
        self.note(noted, &said);
        None
    }

    pub fn flag(&mut self, value: Option<&Value>) -> Option<Value> {
        if !matches!(value, Some(Value::Bool(_))) {
            self.of_kind("boolean", value);
            return None;
        }
        value.cloned()
    }

    pub fn object<'a>(&mut self, value: Option<&'a Value>) -> Option<&'a Map<String, Value>> {
        let object = value.and_then(Value::as_object);
        if object.is_none() {
            self.of_kind("object", value);
        }
        object
    }

    /// A text and a list both have a length, which zod looks at in whatever it is given.
    fn sizes(&mut self, value: Option<&Value>, rules: &[Rule]) {
        let (length, what) = match value {
            Some(Value::String(text)) => (js::length(text), TEXT),
            Some(Value::Array(items)) => (items.len(), LIST),
            _ => return,
        };
        for (noted, said) in rules.iter().filter_map(|rule| size(length, *rule, what)) {
            self.note(noted, &said);
        }
    }

    pub fn list(
        &mut self,
        value: Option<&Value>,
        rules: &[Rule],
        mut look: impl FnMut(&mut Self, &Value) -> Option<Value>,
    ) -> Option<Value> {
        let Some(Value::Array(items)) = value else {
            self.of_kind("array", value);
            self.sizes(value, rules);
            return None;
        };
        let most = rules.iter().find(|rule| matches!(rule, Rule::Most(_)));
        let too_long = most.and_then(|rule| size(items.len(), *rule, LIST));
        if let Some((noted, said)) = too_long {
            self.unusable += 1;
            self.note(noted, &said);
            return None;
        }
        let mut read = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            read.extend(self.at(index, |checks| look(checks, item)));
        }
        self.sizes(value, rules);
        Some(read.into())
    }

    /// An object whose keys are the person's own. `all` looks at the whole of it when each part
    /// is of the right kind.
    pub fn record(
        &mut self,
        value: Option<&Value>,
        key_rules: &[Rule],
        mut look: impl FnMut(&mut Self, &Value) -> Option<Value>,
        all: impl FnOnce(&mut Self, &Map<String, Value>),
    ) -> Option<Map<String, Value>> {
        let Some(Value::Object(entries)) = value else {
            self.of_kind("record", value);
            return None;
        };
        let before = self.unusable;
        let mut read = Map::new();
        for (key, value) in entries {
            // JavaScript would take it for what the object is made from.
            if key == "__proto__" {
                continue;
            }
            let mut of_key = Self::default();
            if of_key.rules(key, key_rules).is_none() {
                self.path.push(key.as_str().into());
                let noted = vec![
                    ("code", "invalid_key".into()),
                    ("origin", "record".into()),
                    ("issues", of_key.wrong.into()),
                ];
                self.note(noted, "Invalid key in record");
                self.path.pop();
                self.unusable += 1;
                continue;
            }
            let value = self.at(key.as_str(), |checks| look(checks, value));
            read.extend(value.map(|value| (key.clone(), value)));
        }
        if self.unusable == before {
            all(self, entries);
        }
        Some(read)
    }
}
