//! Checks request bodies field by field. A field left out is not the same as one set to null,
//! which no field allows.

use rakazo_core::js::{length, safe_integer};
use serde_json::{Map, Value};
use url::Url;

/// The body is not what the route takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid;

pub type Checked<T> = Result<T, Invalid>;

pub struct Object<'v>(&'v Map<String, Value>);

pub fn require(kept: bool) -> Checked<()> {
    if kept { Ok(()) } else { Err(Invalid) }
}

/// An absolute URL as `z.string().url()` returns it: trimmed, without tabs and line breaks.
pub fn url(text: &str) -> Checked<(String, Url)> {
    let trimmed = rakazo_core::js::trim(text);
    let url = Url::parse(trimmed).map_err(|_| Invalid)?;
    Ok((trimmed.replace(['\t', '\n', '\r'], ""), url))
}

/// Letters, digits, `_` and `-`, at most 128: safe inside a shell command.
pub fn token(text: &str) -> Checked<&str> {
    let safe = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    require((1..=128).contains(&text.len()) && text.bytes().all(safe))?;
    Ok(text)
}

impl<'v> Object<'v> {
    pub fn of(value: &'v Value) -> Checked<Self> {
        value.as_object().map(Self).ok_or(Invalid)
    }

    pub fn maybe(&self, name: &str) -> Option<&'v Value> {
        self.0.get(name)
    }

    pub fn need(&self, name: &str) -> Checked<&'v Value> {
        self.maybe(name).ok_or(Invalid)
    }

    pub fn maybe_text(&self, name: &str) -> Checked<Option<&'v str>> {
        let text = |value: &'v Value| value.as_str().ok_or(Invalid);
        self.maybe(name).map(text).transpose()
    }

    pub fn text(&self, name: &str) -> Checked<&'v str> {
        self.maybe_text(name)?.ok_or(Invalid)
    }

    /// Text of `least` to `most` UTF-16 units.
    pub fn maybe_sized(&self, name: &str, least: usize, most: usize) -> Checked<Option<&'v str>> {
        let text = self.maybe_text(name)?;
        require(text.is_none_or(|text| (least..=most).contains(&length(text))))?;
        Ok(text)
    }

    pub fn sized(&self, name: &str, least: usize, most: usize) -> Checked<&'v str> {
        self.maybe_sized(name, least, most)?.ok_or(Invalid)
    }

    pub fn maybe_number(&self, name: &str) -> Checked<Option<f64>> {
        let number = |value: &Value| value.as_f64().filter(|n| n.is_finite()).ok_or(Invalid);
        self.maybe(name).map(number).transpose()
    }

    pub fn number(&self, name: &str) -> Checked<f64> {
        self.maybe_number(name)?.ok_or(Invalid)
    }

    pub fn maybe_integer(&self, name: &str) -> Checked<Option<i64>> {
        let number = self.maybe_number(name)?;
        number
            .map(|number| safe_integer(number).ok_or(Invalid))
            .transpose()
    }

    pub fn maybe_flag(&self, name: &str) -> Checked<Option<bool>> {
        let flag = |value: &Value| value.as_bool().ok_or(Invalid);
        self.maybe(name).map(flag).transpose()
    }

    /// A list of at most `most` items.
    pub fn maybe_list(&self, name: &str, most: usize) -> Checked<Option<&'v [Value]>> {
        let list = |value: &'v Value| value.as_array().map(Vec::as_slice).ok_or(Invalid);
        let list = self.maybe(name).map(list).transpose()?;
        require(list.is_none_or(|list| list.len() <= most))?;
        Ok(list)
    }

    pub fn list(&self, name: &str, most: usize) -> Checked<&'v [Value]> {
        self.maybe_list(name, most)?.ok_or(Invalid)
    }

    pub fn maybe_one_of(&self, name: &str, choices: &[&str]) -> Checked<Option<&'v str>> {
        let text = self.maybe_text(name)?;
        require(text.is_none_or(|text| choices.contains(&text)))?;
        Ok(text)
    }

    pub fn one_of(&self, name: &str, choices: &[&str]) -> Checked<&'v str> {
        self.maybe_one_of(name, choices)?.ok_or(Invalid)
    }
}
