//! Puts the values that others name where their names stand. As `nodes/toJS.js` and
//! `nodes/Alias.js` do.

use std::{collections::HashMap, sync::Arc};

use super::{
    Error, Map, Value,
    compose::{Composed, Raw},
};
use crate::js;

struct Anchor<'a> {
    node: &'a Composed,
    /// `None` while the value is being read.
    value: Option<Value>,
    count: usize,
    /// How many names there are in what it stands for, once asked.
    inside: Option<usize>,
}

pub struct Values<'a> {
    anchors: Vec<Anchor<'a>>,
    latest: HashMap<&'a str, usize>,
    most: usize,
}

impl<'a> Values<'a> {
    /// `most` is how many names may stand for values, so that a short text is no endless one.
    pub fn new(most: usize) -> Self {
        Self {
            anchors: Vec::new(),
            latest: HashMap::new(),
            most,
        }
    }

    pub fn of(&mut self, node: &'a Composed) -> Result<Value, Error> {
        let own = node.anchor.as_deref().map(|name| {
            self.anchors.push(Anchor {
                node,
                value: None,
                count: 1,
                inside: None,
            });
            self.latest.insert(name, self.anchors.len() - 1);
            self.anchors.len() - 1
        });
        let value = match &node.value {
            Raw::Alias(name, points_to) => {
                let at = self.latest.get(name.as_str()).copied();
                points_to.set(at);
                self.named(name, at)?
            }
            Raw::Null => Value::Null,
            Raw::Bool(value) => Value::Bool(*value),
            Raw::Number(value) => Value::Number(*value),
            Raw::Text(value) => Value::Text(value.clone()),
            Raw::List(items) => {
                let items = items.iter().map(|item| self.of(item));
                Value::List(items.collect::<Result<Vec<_>, _>>()?.into())
            }
            Raw::Map(entries) => {
                let mut map = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    let key = as_key(&self.of(key)?);
                    let value = value.as_ref().map(|value| self.of(value));
                    map.push((key, value.transpose()?.unwrap_or(Value::Null)));
                }
                Value::Map(Arc::new(map.into_iter().collect()))
            }
        };
        if let Some(anchor) = own.and_then(|own| self.anchors.get_mut(own)) {
            anchor.value = Some(value.clone());
        }
        Ok(value)
    }

    fn named(&mut self, name: &str, at: Option<usize>) -> Result<Value, Error> {
        let Some((at, anchor)) = at.and_then(|at| Some((at, self.anchors.get(at)?))) else {
            return Err(Error::Invalid(format!(
                "Unresolved alias (the anchor must be set before the alias): {name}"
            )));
        };
        let inside = anchor.inside.unwrap_or_else(|| self.names_in(anchor.node));
        let count = anchor.count + 1;
        let value = anchor.value.clone().unwrap_or(Value::Cycle);
        if count * inside > self.most {
            return Err(Error::Invalid(
                "Excessive alias count indicates a resource exhaustion attack".into(),
            ));
        }
        if let Some(anchor) = self.anchors.get_mut(at) {
            anchor.count = count;
            anchor.inside = Some(inside);
        }
        Ok(value)
    }

    fn names_in(&self, node: &Composed) -> usize {
        match &node.value {
            Raw::Alias(_, points_to) => {
                let anchor = points_to.get().and_then(|at| self.anchors.get(at));
                anchor.map_or(0, |anchor| anchor.count * anchor.inside.unwrap_or(0))
            }
            Raw::List(items) => {
                let counts = items.iter().map(|item| self.names_in(item));
                counts.max().unwrap_or(0)
            }
            Raw::Map(entries) => {
                let counts = entries.iter().map(|(key, value)| {
                    let value = value.as_ref().map_or(1, |value| self.names_in(value));
                    value.max(self.names_in(key))
                });
                counts.max().unwrap_or(0)
            }
            _ => 1,
        }
    }
}

fn as_key(value: &Value) -> Arc<str> {
    match value {
        // A list or a map is no key in JSON either.
        Value::Null | Value::List(_) | Value::Map(_) | Value::Cycle => "".into(),
        Value::Bool(value) => value.to_string().into(),
        Value::Number(value) if value.is_nan() => "NaN".into(),
        Value::Number(value) => js::number_text(*value).into(),
        Value::Text(value) => value.clone(),
    }
}

impl FromIterator<(Arc<str>, Value)> for Map {
    /// A key that is there twice has its last value in its first place.
    fn from_iter<T: IntoIterator<Item = (Arc<str>, Value)>>(entries: T) -> Self {
        let mut entries: indexmap::IndexMap<_, _> = entries.into_iter().collect();
        if entries.keys().any(|key| place(key).is_some()) {
            entries.sort_by_cached_key(|key, _| place(key).unwrap_or(u32::MAX));
        }
        Self(entries)
    }
}

/// The place of a key that is a number as JavaScript writes the places of a list.
fn place(key: &str) -> Option<u32> {
    let starts = key.starts_with(|first: char| first.is_ascii_digit());
    let is_written_so = starts && (key == "0" || !key.starts_with('0'));
    let place = is_written_so.then(|| key.parse().ok()).flatten();
    place.filter(|place| *place < u32::MAX)
}
