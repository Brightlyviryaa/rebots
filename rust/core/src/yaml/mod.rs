//! Reads and writes YAML 1.2 exactly as the `yaml` package for JavaScript (2.9) does, down to the
//! text of its errors, so that a skill reads the same to every part of Rakazo. This is a port of
//! that package, <https://github.com/eemeli/yaml>, whose license is in `NOTICE`.
//!
//! Left out: YAML 1.1, tags of values that JSON does not have (`!!binary`, `!!timestamp` and the
//! like), and keeping comments. A text that uses the first two is refused.

mod compose;
mod directives;
mod json;
mod lexer;
mod parser;
mod props;
mod scalars;
mod units;
mod values;
mod write;

use std::sync::Arc;

use indexmap::IndexMap;

pub use json::read_any;
pub use write::write;

/// How many values may be inside each other. Nothing that is kept is nested nearly as deep.
const DEEPEST: usize = 100;
/// How many names may stand for values that are written elsewhere.
const MOST_NAMES: usize = 100;

/// A value. One that a name stood for is shared with the place it was written in.
#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(Arc<str>),
    List(Arc<Vec<Self>>),
    Map(Arc<Map>),
    /// A name inside of the very value it stands for.
    Cycle,
}

/// Its keys are in the order that JavaScript lists them in: numbers first, from the lowest.
#[derive(Clone, Debug, Default)]
pub struct Map(IndexMap<Arc<str>, Value>);

impl Map {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Arc<str>, &Value)> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// What is wrong, for the person who wrote it.
    Invalid(String),
    /// Nested deeper than anything that is kept.
    TooDeep,
}

/// Reads a text whose keys must be texts. A key that is there twice has its last value.
pub fn read(text: &str) -> Result<Value, Error> {
    read_with(
        text,
        compose::Options {
            text_keys: true,
            unique_keys: false,
        },
        MOST_NAMES,
    )
}

/// Whether a text is YAML, with keys of any kind but each of them once.
pub fn is_valid(text: &str) -> bool {
    read_strictly(text, MOST_NAMES).is_ok()
}

/// Reads a text with keys of any kind but each of them once, in which at most this many names
/// stand for values that are written elsewhere.
pub fn read_strictly(text: &str, most_names: usize) -> Result<Value, Error> {
    let options = compose::Options {
        text_keys: false,
        unique_keys: true,
    };
    read_with(text, options, most_names)
}

fn read_with(text: &str, options: compose::Options, most_names: usize) -> Result<Value, Error> {
    let text: Vec<u16> = text.encode_utf16().collect();
    let parsed = parser::parse(&text, lexer::lex(&text)).ok_or(Error::TooDeep)?;
    let Some(value) = compose::compose(&text, parsed, options)? else {
        return Ok(Value::Null);
    };
    values::Values::new(most_names).of(&value)
}
