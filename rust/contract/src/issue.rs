//! What is wrong with a value.

use rakazo_core::js;

use crate::value::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Key(String),
    Index(usize),
}

impl From<Segment> for Value {
    #[allow(clippy::cast_precision_loss)]
    fn from(segment: Segment) -> Self {
        match segment {
            Segment::Key(key) => Self::String(key),
            Segment::Index(index) => Self::Number(index as f64),
        }
    }
}

impl From<&str> for Segment {
    fn from(key: &str) -> Self {
        Self::Key(key.into())
    }
}

impl From<usize> for Segment {
    fn from(index: usize) -> Self {
        Self::Index(index)
    }
}

/// Whether later checks may still look at the value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum After {
    /// They may.
    Continue,
    /// Only a length check may, because the value is not what was asked for.
    Mistyped,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Plain,
    /// Properties an object or record does not have. A schema it is combined with may know them.
    Unrecognized {
        keys: Vec<String>,
        custom: bool,
    },
    /// A record's key that its key schema refused, which a combined schema may also know.
    InvalidKey,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    /// Innermost first, because each level adds itself on the way out.
    reversed: Vec<Segment>,
    message: String,
    pub(crate) after: After,
    pub(crate) kind: Kind,
}

impl Issue {
    pub(crate) fn new(message: impl Into<String>, after: After) -> Self {
        Self {
            reversed: Vec::new(),
            message: message.into(),
            after,
            kind: Kind::Plain,
        }
    }

    pub(crate) fn at(mut self, path: Vec<Segment>) -> Self {
        self.reversed = path;
        self.reversed.reverse();
        self
    }

    pub(crate) fn unrecognized(keys: Vec<String>, custom: Option<&str>) -> Self {
        let mut issue = Self::new(custom.unwrap_or_default(), After::Continue);
        if custom.is_none() {
            let s = if keys.len() > 1 { "s" } else { "" };
            let quoted: Vec<_> = keys.iter().map(|key| format!("\"{key}\"")).collect();
            issue.message = format!("Unrecognized key{s}: {}", quoted.join(", "));
        }
        issue.kind = Kind::Unrecognized {
            keys,
            custom: custom.is_some(),
        };
        issue
    }

    /// The same complaint about fewer keys.
    pub(crate) fn about(&self, keys: Vec<String>) -> Self {
        let custom = matches!(self.kind, Kind::Unrecognized { custom: true, .. });
        Self::unrecognized(keys, custom.then_some(self.message.as_str()))
    }

    pub(crate) fn within(mut self, segment: impl Into<Segment>) -> Self {
        self.reversed.push(segment.into());
        self
    }

    pub(crate) fn is_at_top(&self) -> bool {
        self.reversed.is_empty()
    }

    /// The key of an issue one level down.
    pub(crate) fn only_key(&self) -> Option<&String> {
        match self.reversed.as_slice() {
            [Segment::Key(key)] => Some(key),
            _ => None,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn path(&self) -> impl Iterator<Item = &Segment> {
        self.reversed.iter().rev()
    }
}

/// How an error shows a value.
pub(crate) fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => format!("\"{text}\""),
        Value::Number(number) => js::number_text(*number),
        Value::Bool(value) => value.to_string(),
        other => other.type_name().into_owned(),
    }
}
