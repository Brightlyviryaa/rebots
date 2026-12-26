//! Documents that may be JSON as well as YAML.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use super::{DEEPEST, MOST_NAMES, Map, Value, compose, read_with};
use crate::js;

struct Json;

impl<'de> Visitor<'de> for Json {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value as f64))
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value as f64))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::Number(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::Text(value.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut all = Vec::new();
        while let Some(item) = items.next_element()? {
            all.push(item);
        }
        Ok(Value::List(all.into()))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut all = Vec::new();
        while let Some(entry) = entries.next_entry::<Key, Value>()? {
            all.push((entry.0.0, entry.1));
        }
        Ok(Value::Map(Arc::new(all.into_iter().collect())))
    }
}

struct Key(Arc<str>);

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        match from.deserialize_str(Json)? {
            Value::Text(key) => Ok(Self(key)),
            _ => Ok(Self("".into())),
        }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Json)
    }
}

/// Reads a text that is JSON or YAML, with keys of any kind. Nothing in it is inside of itself.
pub fn read_any(text: &str) -> Option<Value> {
    if let Ok(value) = js::parse_json(text) {
        return Some(value);
    }
    let options = compose::Options {
        text_keys: false,
        unique_keys: false,
    };
    let value = read_with(text, options, MOST_NAMES).ok()?;
    value.levels(&mut HashMap::new())?;
    Some(value)
}

impl Value {
    /// How many levels there are in it. None if there is no end of them, or too many.
    fn levels(&self, known: &mut HashMap<usize, usize>) -> Option<usize> {
        let (at, values): (_, Vec<&Self>) = match self {
            Self::Cycle => return None,
            Self::List(items) => (Arc::as_ptr(items).addr(), items.iter().collect()),
            Self::Map(map) => {
                let values = map.iter().map(|(_, value)| value);
                (Arc::as_ptr(map).addr(), values.collect())
            }
            _ => return Some(0),
        };
        if let Some(levels) = known.get(&at) {
            return Some(*levels);
        }
        let mut most = 0;
        for value in values {
            most = most.max(value.levels(known)?);
        }
        let levels = Some(most + 1).filter(|levels| *levels <= DEEPEST)?;
        known.insert(at, levels);
        Some(levels)
    }

    /// The same as plain JSON, where nothing is shared. None if it is nested deeper than `levels`.
    pub fn json(&self, levels: usize) -> Option<serde_json::Value> {
        use serde_json::Value as Plain;
        let left = || levels.checked_sub(1);
        Some(match self {
            Self::Null | Self::Cycle => Plain::Null,
            Self::Bool(value) => (*value).into(),
            Self::Number(value) => js::number(*value),
            Self::Text(value) => (&**value).into(),
            Self::List(items) => {
                let left = left()?;
                Plain::Array(
                    items
                        .iter()
                        .map(|it| it.json(left))
                        .collect::<Option<_>>()?,
                )
            }
            Self::Map(map) => {
                let left = left()?;
                let entries = map.iter();
                let entries = entries.map(|(key, value)| Some(((**key).into(), value.json(left)?)));
                Plain::Object(entries.collect::<Option<_>>()?)
            }
        })
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&Arc<Map>> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&Arc<Vec<Self>>> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<Map> for Value {
    fn from(map: Map) -> Self {
        Self::Map(Arc::new(map))
    }
}

impl<T: Into<Value>> FromIterator<T> for Value {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self::List(Arc::new(items.into_iter().map(Into::into).collect()))
    }
}

impl<const N: usize> From<[(&str, Value); N]> for Map {
    fn from(entries: [(&str, Value); N]) -> Self {
        let entries = entries.into_iter();
        entries.map(|(key, value)| (key.into(), value)).collect()
    }
}
