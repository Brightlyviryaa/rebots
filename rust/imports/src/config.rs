//! Reads the settings of an OpenClaw or Hermes home.

use std::fmt;

use rakazo_contract::value::{Object, Value};
use rakazo_core::yaml;
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};

/// How many levels settings may have below their first one.
const DEEPEST: usize = 32;
const MOST_NAMES: usize = 20;

/// Keys that mean something to every object in JavaScript.
fn is_safe(key: &str) -> bool {
    !matches!(key, "__proto__" | "constructor" | "prototype")
}

/// A JSON5 text, as people write settings by hand. None unless it is an object that is not nested
/// too deeply.
pub fn json(text: &str) -> Option<Object> {
    struct Whole(Value);
    impl<'de> serde::Deserialize<'de> for Whole {
        fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            Json { depth: 0 }.deserialize(from).map(Self)
        }
    }
    match json5::from_str(text).ok()? {
        Whole(Value::Object(object)) => Some(object),
        Whole(_) => None,
    }
}

/// Reads one value at this depth. It stops at what is too deep before going there, so that a text
/// cannot use up the stack.
struct Json {
    depth: usize,
}

impl<'de> DeserializeSeed<'de> for Json {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<Value, D::Error> {
        if self.depth > DEEPEST {
            return Err(D::Error::custom("too deep"));
        }
        from.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Json {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok((value as f64).into())
    }

    #[allow(clippy::cast_precision_loss)]
    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok((value as f64).into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let depth = self.depth + 1;
        let mut all = Vec::new();
        while let Some(item) = items.next_element_seed(Json { depth })? {
            all.push(item);
        }
        Ok(Value::Array(all))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let depth = self.depth + 1;
        let mut object = Object::new();
        while let Some(key) = entries.next_key::<String>()? {
            if !is_safe(&key) {
                return Err(A::Error::custom("a key of every object"));
            }
            let value = entries.next_value_seed(Json { depth })?;
            object.insert(key, value);
        }
        Ok(object.into())
    }
}

/// A YAML text, under the same conditions.
pub fn yaml(text: &str) -> Option<Object> {
    let value = yaml::read_strictly(text, MOST_NAMES).ok()?;
    match plain(&value, 0)? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn plain(value: &yaml::Value, depth: usize) -> Option<Value> {
    if depth > DEEPEST {
        return None;
    }
    Some(match value {
        yaml::Value::Cycle => return None,
        yaml::Value::Null => Value::Null,
        yaml::Value::Bool(value) => (*value).into(),
        yaml::Value::Number(value) => (*value).into(),
        yaml::Value::Text(text) => (**text).into(),
        yaml::Value::List(items) => {
            let items = items.iter().map(|item| plain(item, depth + 1));
            Value::Array(items.collect::<Option<_>>()?)
        }
        yaml::Value::Map(map) => {
            let entries = map.iter().map(|(key, value)| {
                let value = is_safe(key).then(|| plain(value, depth + 1))??;
                Some((&**key, value))
            });
            entries.collect::<Option<Object>>()?.into()
        }
    })
}

/// The objects this object holds under a key, by their names. Nothing where it holds no object.
pub fn entries<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = (&'a str, &'a Value)> {
    value.at(key).as_object().into_iter().flat_map(Object::iter)
}

/// The list this object holds under a key. Nothing where it holds no list.
pub fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.at(key).as_array().unwrap_or_default()
}

/// The text without blanks around it, or nothing where it is none.
pub fn text(value: &Value) -> &str {
    rakazo_core::js::trim(value.as_str().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_nested_without_end_are_no_settings() {
        let nested = |levels: usize| format!("{}1{}", "{a:".repeat(levels), "}".repeat(levels));
        assert!(json(&nested(32)).is_some());
        assert!(json(&nested(33)).is_none());
        assert!(json(&nested(200_000)).is_none());
        assert!(json(&"[".repeat(200_000)).is_none());
        assert!(yaml(&"[".repeat(20_000)).is_none());
        assert!(json("{__proto__: 1}").is_none());
        assert!(json("[{}]").is_none());
        assert!(json("{a: 1} x").is_none());
    }
}
