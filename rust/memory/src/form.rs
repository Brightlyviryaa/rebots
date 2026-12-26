//! What each service asks for, and which answers it takes. Mirrors
//! `packages/core/src/models/provider-settings-form.ts`; the fields themselves are written there.

use std::sync::LazyLock;

use rakazo_core::failure::Failure;
use rakazo_core::js::{length, trim};
use regress::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::Values;

const GENERATED: &str = include_str!("../generated/providers.json");

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    List,
    Secret,
    Select,
    Text,
    Toggle,
    Url,
}

#[derive(Deserialize)]
struct Choice {
    value: String,
}

#[derive(Deserialize)]
struct Check {
    pattern: String,
    message: String,
}

#[derive(Deserialize)]
struct When {
    key: String,
    equals: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Field {
    key: String,
    kind: Kind,
    required: bool,
    #[serde(default)]
    options: Vec<Choice>,
    default: Option<String>,
    visible_when: Option<When>,
    min_length: Option<usize>,
    max_length: Option<usize>,
    #[serde(default)]
    checks: Vec<Check>,
    required_message: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Form {
    id: String,
    fields: Vec<Field>,
    #[serde(default)]
    kept_settings: Vec<String>,
}

static FORMS: LazyLock<Vec<Form>> =
    LazyLock::new(|| serde_json::from_str(GENERATED).unwrap_or_default());

/// The services with their names and fields, as apps show them.
pub static DESCRIBED: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let mut described: Vec<Value> = serde_json::from_str(GENERATED).unwrap_or_default();
    for provider in described.iter_mut().filter_map(Value::as_object_mut) {
        provider.remove("keptSettings");
    }
    described
});

fn fields(provider: &str) -> &'static [Field] {
    let form = FORMS.iter().find(|form| form.id == provider);
    form.map(|form| form.fields.as_slice()).unwrap_or_default()
}

pub(crate) fn kept(provider: &str) -> &'static [String] {
    let form = FORMS.iter().find(|form| form.id == provider);
    let kept = form.map(|form| form.kept_settings.as_slice());
    kept.unwrap_or_default()
}

pub(crate) fn has(provider: &str, key: &str) -> bool {
    fields(provider).iter().any(|field| field.key == key)
}

/// The items of a list written with commas.
pub(crate) fn items(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(trim).filter(|item| !item.is_empty())
}

impl Field {
    fn given<'a>(&self, values: &'a Values) -> &'a str {
        values
            .get(&self.key)
            .map(String::as_str)
            .unwrap_or_default()
    }

    fn takes(&self, value: &str) -> bool {
        match self.kind {
            Kind::Select => self.options.iter().any(|option| option.value == value),
            Kind::Toggle => matches!(value, "true" | "false"),
            _ => true,
        }
    }

    /// The value as it counts: a choice falls back to the usual one, a list is tidied.
    fn value(&self, values: &Values) -> String {
        let given = self.given(values);
        match self.kind {
            Kind::Select | Kind::Toggle if self.takes(given) => given.to_owned(),
            Kind::Select => self.default.clone().unwrap_or_default(),
            Kind::Toggle => self.default.clone().unwrap_or_else(|| "false".into()),
            Kind::List => items(given).collect::<Vec<_>>().join(","),
            _ => trim(given).to_owned(),
        }
    }

    fn is_shown(&self, fields: &[Self], values: &Values) -> bool {
        let Some(when) = &self.visible_when else {
            return true;
        };
        let value = match fields.iter().find(|field| field.key == when.key) {
            Some(field) => field.value(values),
            None => crate::trimmed(values, &when.key).to_owned(),
        };
        match &when.equals {
            Some(wanted) => value == *wanted,
            None => !value.is_empty(),
        }
    }

    /// Why the value cannot be saved.
    fn problem(&self, values: &Values) -> Option<String> {
        let given = self.given(values);
        if !given.is_empty() && !self.takes(given) {
            return Some(format!("{} is not one of its choices", self.key));
        }
        let value = self.value(values);
        if value.is_empty() {
            let usual = || format!("{} is required", self.key);
            let message = self.required_message.clone();
            return self.required.then(|| message.unwrap_or_else(usual));
        }
        let size = length(&value);
        if self.min_length.is_some_and(|least| size < least)
            || self.max_length.is_some_and(|most| size > most)
        {
            return Some(format!("{} is the wrong length", self.key));
        }
        let units: Vec<u16> = value.encode_utf16().collect();
        let fits = |check: &&Check| {
            let pattern = Regex::new(&check.pattern);
            pattern.is_ok_and(|pattern| pattern.find_from_ucs2(&units, 0).next().is_some())
        };
        let failed = self.checks.iter().find(|check| !fits(check));
        failed.map(|check| check.message.clone())
    }
}

pub(crate) fn check(provider: &str, values: &Values) -> Result<(), Failure> {
    let fields = fields(provider);
    let checked = fields.iter().filter(|field| field.kind != Kind::Secret);
    let mut shown = checked.filter(|field| field.is_shown(fields, values));
    match shown.find_map(|field| field.problem(values)) {
        Some(problem) => Err(Failure::new(problem)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Provider;

    #[test]
    fn every_service_has_its_form() {
        assert_eq!(FORMS.len(), crate::PROVIDERS.len());
        for form in FORMS.iter() {
            assert!(Provider::find(&form.id).is_some());
            let checks = form.fields.iter().flat_map(|field| &field.checks);
            for check in checks {
                assert!(Regex::new(&check.pattern).is_ok());
            }
        }
    }
}
