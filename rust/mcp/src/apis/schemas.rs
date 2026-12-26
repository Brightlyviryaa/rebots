//! Puts the schemas a document names where it names them, so that a tool's own schema stands
//! alone. Nothing is ever fetched for it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::yaml::{Map, Value};

use crate::failure::setup;

/// A longer chain of names is left as it is, like one that has no end or leads elsewhere.
const DEEPEST: usize = 8;
/// The bytes of one tool's schema past which no further name is replaced.
const MOST_BYTES: usize = 20_000;
/// The work on one document, and so the bytes of its tools. A small document can name its parts
/// so often that all of it together would fill the memory.
const MOST_WORK: usize = 8_000_000;

/// What holds a schema, or a list of them.
const OF_SCHEMAS: [&str; 15] = [
    "additionalItems",
    "additionalProperties",
    "allOf",
    "anyOf",
    "contains",
    "else",
    "if",
    "items",
    "not",
    "oneOf",
    "prefixItems",
    "propertyNames",
    "then",
    "unevaluatedItems",
    "unevaluatedProperties",
];
/// What holds schemas by their names.
const OF_NAMED_SCHEMAS: [&str; 5] = [
    "$defs",
    "definitions",
    "dependentSchemas",
    "patternProperties",
    "properties",
];
/// What describes a schema without limiting it. Where a name stands, what is beside it counts.
const NOTES: [&str; 9] = [
    "$comment",
    "default",
    "deprecated",
    "description",
    "example",
    "examples",
    "readOnly",
    "title",
    "writeOnly",
];
const LOWER_BOUNDS: [&str; 5] = [
    "exclusiveMinimum",
    "minimum",
    "minItems",
    "minLength",
    "minProperties",
];
const UPPER_BOUNDS: [&str; 5] = [
    "exclusiveMaximum",
    "maximum",
    "maxItems",
    "maxLength",
    "maxProperties",
];
/// What decides which names an object takes.
const SHAPES: [&str; 4] = [
    "additionalProperties",
    "patternProperties",
    "properties",
    "unevaluatedProperties",
];

pub fn too_large() -> Failure {
    setup("OpenAPI document is too large")
}

/// The bytes of a value's text.
fn text_size(text: &str) -> usize {
    js::json_text(&text).len() + 1
}

/// The bytes of a value as JSON, near enough. What is shared is measured once, by its address.
pub fn size(value: Option<&Value>, known: &mut HashMap<usize, usize>) -> usize {
    let (at, size) = match value {
        Some(Value::Text(text)) => return text_size(text),
        Some(Value::Number(number)) => return js::number_text(*number).len() + 1,
        None | Some(Value::Null | Value::Bool(_) | Value::Cycle) => return 6,
        Some(Value::List(items)) => {
            let at = Arc::as_ptr(items).addr();
            if let Some(size) = known.get(&at) {
                return *size;
            }
            let mut size: usize = 2;
            for (index, item) in items.iter().enumerate() {
                let own = index.checked_ilog10().unwrap_or(0) as usize + 5;
                size = size.saturating_add(own + self::size(Some(item), known));
            }
            (at, size)
        }
        Some(Value::Map(map)) => {
            let at = Arc::as_ptr(map).addr();
            if let Some(size) = known.get(&at) {
                return *size;
            }
            let mut size: usize = 2;
            for (key, value) in map.iter() {
                size = size.saturating_add(text_size(key) + 1 + self::size(Some(value), known));
            }
            (at, size)
        }
    };
    known.insert(at, size);
    size
}

/// `Object.is` for numbers, and the same parts for all else.
fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(one), Value::Bool(other)) => one == other,
        (Value::Number(one), Value::Number(other)) => {
            one.to_bits() == other.to_bits() || (one.is_nan() && other.is_nan())
        }
        (Value::Text(one), Value::Text(other)) => one == other,
        (Value::List(one), Value::List(other)) => {
            let mut pairs = one.iter().zip(other.iter());
            Arc::ptr_eq(one, other)
                || (one.len() == other.len() && pairs.all(|(one, other)| is_same(one, other)))
        }
        (Value::Map(one), Value::Map(other)) => {
            let mut entries = one.iter();
            let has = |(key, value): (&Arc<str>, &Value)| {
                other.get(key).is_some_and(|other| is_same(value, other))
            };
            Arc::ptr_eq(one, other) || (one.len() == other.len() && entries.all(has))
        }
        _ => false,
    }
}

/// Each value once, as a `Set` in JavaScript has them: two lists are never the same one.
pub fn distinct(values: Vec<Value>) -> Vec<Value> {
    #[derive(PartialEq, Eq, Hash)]
    enum Known {
        Plain(Option<bool>),
        Number(u64),
        Text(Arc<str>),
        Part(usize),
    }
    let mut seen = HashSet::new();
    let mut is_new = |value: &Value| {
        seen.insert(match value {
            Value::Null | Value::Cycle => Known::Plain(None),
            Value::Bool(value) => Known::Plain(Some(*value)),
            Value::Number(value) if value.is_nan() => Known::Number(f64::NAN.to_bits()),
            Value::Number(value) => Known::Number((value + 0.0).to_bits()),
            Value::Text(value) => Known::Text(value.clone()),
            Value::List(items) => Known::Part(Arc::as_ptr(items).addr()),
            Value::Map(map) => Known::Part(Arc::as_ptr(map).addr()),
        })
    };
    let mut values = values;
    values.retain(|value| is_new(value));
    values
}

/// A copy with these entries in place of its own, or after them.
pub fn assigned(map: &Map, entries: impl IntoIterator<Item = (Arc<str>, Value)>) -> Arc<Map> {
    let own = map.iter().map(|(key, value)| (key.clone(), value.clone()));
    Arc::new(own.chain(entries).collect())
}

fn within<'a>(map: &'a Map, name: &str) -> Option<&'a Arc<Map>> {
    map.get(name)?.as_map()
}

/// What stands for a name that is not replaced: the kind of what it names, where that is known.
fn stand_in(target: Option<&Value>, usual: &str) -> Vec<(Arc<str>, Value)> {
    let kind = |value: Option<&Value>, usual: &str| {
        let kind = value.and_then(|value| value.as_map()?.get("type"));
        let kind = kind.filter(|kind| !matches!(kind, Value::Null));
        kind.cloned().unwrap_or_else(|| usual.into())
    };
    let own = kind(target, usual);
    let is_list = own.as_str() == Some("array");
    let mut known = vec![("type".into(), own)];
    if is_list {
        let items = target.and_then(|target| target.as_map()?.get("items"));
        let items = Map::from([("type", kind(items, "object"))]);
        known.push(("items".into(), items.into()));
    }
    known
}

/// Whether an object that takes only some names would take more of them with the other's.
fn widens(closed: &Map, other: &Map) -> bool {
    let limits = |name: &str| !matches!(closed.get(name), None | Some(Value::Bool(true)));
    let patterns = closed.get("patternProperties");
    if !limits("additionalProperties") && !limits("unevaluatedProperties") && patterns.is_none() {
        return false;
    }
    let declared = within(closed, "properties");
    let is_new = |name: &str| declared.is_none_or(|declared| declared.get(name).is_none());
    let added = within(other, "properties");
    added.is_some_and(|added| added.iter().any(|(name, _)| is_new(name)))
        || other
            .get("patternProperties")
            .is_some_and(|other| patterns.is_none_or(|patterns| !is_same(other, patterns)))
}

/// A document, and how much was made of it.
pub struct Document<'a> {
    root: &'a Value,
    work: usize,
    /// The bytes of the schema of the tool that is made now.
    bytes: usize,
    /// How large each part of the document is.
    sizes: HashMap<usize, usize>,
}

impl<'a> Document<'a> {
    pub fn new(root: &'a Value) -> Self {
        Self {
            root,
            work: 0,
            bytes: 0,
            sizes: HashMap::new(),
        }
    }

    pub fn next_tool(&mut self) {
        self.bytes = 0;
    }

    pub fn spend(&mut self, work: usize) -> Result<(), Failure> {
        self.work = self.work.saturating_add(work);
        if self.work > MOST_WORK {
            return Err(too_large());
        }
        Ok(())
    }

    fn take(&mut self, bytes: usize) -> Result<(), Failure> {
        self.bytes = self.bytes.saturating_add(bytes);
        self.spend(bytes)
    }

    /// What a name stands for. One that leads out of the document stands for nothing.
    fn named(&mut self, name: &str) -> Result<Option<Value>, Failure> {
        self.spend(name.len())?;
        if name == "#" {
            return Ok(Some(self.root.clone()));
        }
        let path = name.strip_prefix("#/").and_then(js::decode_component);
        let Some(path) = path else {
            return Ok(None);
        };
        let mut value = self.root;
        for part in path.split('/') {
            let part = part.replace("~1", "/").replace("~0", "~");
            let within = match value {
                Value::Map(map) => map.get(&part),
                Value::List(items) => {
                    let index = part.parse::<usize>().ok();
                    let index = index.filter(|index| index.to_string() == part);
                    index.and_then(|index| items.get(index))
                }
                _ => None,
            };
            let Some(within) = within else {
                return Ok(None);
            };
            value = within;
        }
        Ok(Some(value.clone()))
    }

    /// The value itself, or what it says to look at in its place.
    pub fn followed(&mut self, value: Option<&Value>) -> Result<Option<Value>, Failure> {
        let mut seen: Vec<Arc<str>> = Vec::new();
        let mut value = value.cloned();
        loop {
            let name = value.as_ref().and_then(|value| value.as_map()?.get("$ref"));
            let Some(Value::Text(name)) = name.cloned() else {
                return Ok(value);
            };
            if seen.contains(&name) || seen.len() >= DEEPEST {
                return Ok(None);
            }
            value = self.named(&name)?;
            seen.push(name);
        }
    }

    /// The schema with those it names in it, as far as they fit. `usual` is the kind of one that
    /// is not known: a model reads a schema without any as a text.
    pub fn inlined(
        &mut self,
        schema: Option<&Value>,
        usual: &str,
    ) -> Result<Option<Value>, Failure> {
        // All of it counts before any name in it is replaced, so that no part is forgotten.
        let bytes = size(schema, &mut self.sizes);
        self.take(bytes)?;
        let schema = schema.map(|schema| self.expanded(schema, &mut Vec::new(), usual));
        schema.transpose()
    }

    fn expanded(
        &mut self,
        schema: &Value,
        chain: &mut Vec<Arc<str>>,
        usual: &str,
    ) -> Result<Value, Failure> {
        let Some(map) = schema.as_map() else {
            return Ok(schema.clone());
        };
        let name = match map.get("$ref") {
            Some(Value::Text(name)) if !name.is_empty() => Some(name.clone()),
            _ => None,
        };
        let mut fields = Vec::with_capacity(map.len());
        for (key, value) in map.iter() {
            if name.is_some() && &**key == "$ref" {
                continue;
            }
            fields.push((key.clone(), self.field(key, value, chain)?));
        }
        let fields: Map = fields.into_iter().collect();
        let Some(name) = name else {
            return Ok(fields.into());
        };
        let target = self.named(&name)?;
        let unresolved = |target: Option<&Value>, fields: &Map| {
            let known: Map = stand_in(target, usual).into_iter().collect();
            let own = fields.iter();
            let own = own.map(|(key, value)| (key.clone(), value.clone()));
            Ok(Value::Map(assigned(&known, own)))
        };
        let Some(target) = target else {
            return unresolved(None, &fields);
        };
        let bytes = size(Some(&target), &mut self.sizes);
        if chain.contains(&name)
            || chain.len() >= DEEPEST
            || self.bytes.saturating_add(bytes) > MOST_BYTES
        {
            return unresolved(Some(&target), &fields);
        }
        self.take(bytes)?;
        chain.push(name);
        let resolved = self.expanded(&target, chain, usual);
        chain.pop();
        let resolved = resolved?;
        if fields.is_empty() {
            return Ok(resolved);
        }
        match resolved.as_map() {
            Some(resolved) => Ok(Value::Map(self.merged(resolved, &Arc::new(fields))?)),
            None => unresolved(Some(&target), &fields),
        }
    }

    fn field(
        &mut self,
        key: &str,
        value: &Value,
        chain: &mut Vec<Arc<str>>,
    ) -> Result<Value, Failure> {
        const USUAL: &str = "object";
        if OF_SCHEMAS.contains(&key) {
            let Some(items) = value.as_list() else {
                return self.expanded(value, chain, USUAL);
            };
            let items = items.iter().map(|item| self.expanded(item, chain, USUAL));
            return items.collect::<Result<Vec<_>, _>>().map(Value::from_iter);
        }
        let Some(schemas) = value.as_map().filter(|_| OF_NAMED_SCHEMAS.contains(&key)) else {
            return Ok(value.clone());
        };
        let mut read = Vec::with_capacity(schemas.len());
        for (name, schema) in schemas.iter() {
            read.push((name.clone(), self.expanded(schema, chain, USUAL)?));
        }
        Ok(read.into_iter().collect::<Map>().into())
    }

    /// One schema of two that both hold. What cannot be put together stays as the first has it:
    /// that may let through more than it should, but the API still looks at what it gets.
    fn merged(&mut self, schema: &Arc<Map>, other: &Arc<Map>) -> Result<Arc<Map>, Failure> {
        let keeps_shape = widens(schema, other) || widens(other, schema);
        let mut merged: Vec<(Arc<str>, Value)> = Vec::new();
        for (key, value) in other.iter() {
            // JavaScript would take it for what the object is made from.
            if &**key == "__proto__" || (keeps_shape && SHAPES.contains(&&**key)) {
                continue;
            }
            let takes = NOTES.contains(&&**key) || key.starts_with("x-");
            let new = match schema.get(key) {
                Some(current) if !takes => self.both(key, current, value)?,
                _ => Some(value.clone()),
            };
            merged.extend(new.map(|new| (key.clone(), new)));
        }
        Ok(assigned(schema, merged))
    }

    /// What holds where two schemas say something of the same, or nothing to leave the first.
    fn both(&mut self, key: &str, one: &Value, other: &Value) -> Result<Option<Value>, Failure> {
        if is_same(one, other) {
            return Ok(None);
        }
        Ok(match (one, other) {
            (Value::List(one), Value::List(other)) if key == "required" => {
                let all = one.iter().chain(other.iter()).cloned().collect();
                Some(distinct(all).into_iter().collect())
            }
            (Value::List(one), Value::List(other)) if key == "enum" => {
                self.spend(one.len().saturating_mul(other.len()))?;
                let is_in_both = |value: &&Value| other.iter().any(|other| is_same(value, other));
                let both: Vec<Value> = one.iter().filter(is_in_both).cloned().collect();
                (!both.is_empty()).then(|| both.into_iter().collect())
            }
            (Value::Number(one), Value::Number(other)) if LOWER_BOUNDS.contains(&key) => {
                Some(Value::Number(one.max(*other)))
            }
            (Value::Number(one), Value::Number(other)) if UPPER_BOUNDS.contains(&key) => {
                Some(Value::Number(one.min(*other)))
            }
            (Value::Map(one), Value::Map(other)) if key == "items" => {
                Some(Value::Map(self.merged(one, other)?))
            }
            (Value::Map(one), Value::Map(other)) if key == "properties" => {
                let mut changed = Vec::new();
                for (name, property) in other.iter().filter(|(name, _)| &***name != "__proto__") {
                    let new = match one.get(name) {
                        None => Some(property.clone()),
                        Some(known) => match (known.as_map(), property.as_map()) {
                            (Some(known), Some(property)) => {
                                Some(Value::Map(self.merged(known, property)?))
                            }
                            _ => None,
                        },
                    };
                    changed.extend(new.map(|new| (name.clone(), new)));
                }
                Some(Value::Map(assigned(one, changed)))
            }
            _ => None,
        })
    }
}
