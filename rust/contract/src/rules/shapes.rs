//! Rules about how a value is put together.

use std::collections::HashSet;

use rakazo_core::js;

use super::{Found, Scope, items, trimmed, truthy};
use crate::value::Value;

pub(super) fn size(value: &Value) -> usize {
    value.as_object().map_or(0, |object| object.len())
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn at_most(value: &Value, limit: f64) -> bool {
    size(value) as f64 <= limit
}

/// Whether the value fits as JSON, in bytes.
#[allow(clippy::cast_precision_loss)]
pub(super) fn json_fits(value: &Value, limit: f64) -> bool {
    js::json_text(value).len() as f64 <= limit
}

/// The value's length as JSON, as JavaScript counts it.
#[allow(clippy::cast_precision_loss)]
pub(super) fn json_length(value: &Value) -> f64 {
    js::length(&js::json_text(value)) as f64
}

/// A login's field, without the space around a value people can see.
pub(super) fn shown_value_trimmed(value: &Value, _: &Scope, _: &mut Found) -> Value {
    let mut field = value.clone();
    if !truthy(value, "hidden")
        && let Value::Object(field) = &mut field
    {
        field.insert("value", trimmed(value.at("value")));
    }
    field
}

pub(super) fn or_nothing(value: &Value, _: &Scope, _: &mut Found) -> Value {
    if value.is_truthy() {
        value.clone()
    } else {
        Value::Undefined
    }
}

/// The tools turned off, by the names they have now.
pub(super) fn current_tool_names(value: &Value, scope: &Scope, _: &mut Found) -> Value {
    let renamed = scope.given.get("RETIRED_TOOL_ALIASES").map(items);
    let renamed = renamed.unwrap_or_default();
    let mut seen = HashSet::new();
    let names = items(value).iter().map(|name| {
        let name = trimmed(name);
        let alias = renamed.iter().find_map(|pair| match items(pair) {
            [old, new] if old.as_str() == Some(name) => new.as_str(),
            _ => None,
        });
        alias.unwrap_or(name)
    });
    let names = names.filter(|name| !name.is_empty() && seen.insert(*name));
    Value::Array(names.map(Value::from).collect())
}

pub(super) fn trimmed_names(value: &Value, _: &Scope, _: &mut Found) -> Value {
    let entries = value
        .as_object()
        .into_iter()
        .flat_map(|object| object.iter());
    let entries = entries.map(|(name, value)| (js::trim(name), value.clone()));
    Value::Object(entries.collect())
}

pub(super) fn current_labs(value: &Value, _: &Scope, _: &mut Found) -> Value {
    let labs = items(value).iter();
    let labs = labs.filter(|lab| lab.as_str() != Some("brief_updates"));
    Value::Array(labs.cloned().collect())
}

pub(super) fn voip_app_has_token(value: &Value, _: &Scope) -> bool {
    !truthy(value, "voipAppId")
        || (value.at("platform").as_str() == Some("ios") && truthy(value, "voipToken"))
}

pub(super) fn windows_unless_unavailable(value: &Value, _: &Scope) -> bool {
    !items(value.at("windows")).is_empty() || value.at("status").as_str() == Some("unavailable")
}

pub(super) fn sets_something(value: &Value, _: &Scope) -> bool {
    let set = |value: &Value| !value.is_undefined();
    value
        .as_object()
        .is_some_and(|object| object.values().any(set))
}

pub(super) fn remembers_login(value: &Value, _: &Scope) -> bool {
    let login = match value.at("fields") {
        fields if fields.is_nullish() => value.at("username"),
        fields => fields,
    };
    value.at("remember").is_undefined() || login.is_truthy()
}

pub(super) fn header_names(value: &Value, _: &Scope) -> bool {
    let mut seen = HashSet::new();
    size(value) <= 8
        && value.as_object().is_some_and(|headers| {
            headers
                .keys()
                .all(|name| seen.insert(js::trim(name).to_lowercase()))
        })
}

/// The moment an ISO date and time names, in milliseconds. The schema has already checked it.
fn milliseconds(value: &Value) -> Option<i64> {
    let text = value.as_str()?;
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    // Days since 1970 with years that start in March, so leap days come last.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100)
        + year.div_euclid(400)
        + (153 * month + 2) / 5
        + day
        - 1
        - 719_468;
    let seconds = part(11, 13)? * 3_600 + part(14, 16)? * 60 + part(17, 19)?;
    let rest = text.get(19..)?;
    let zone = rest.find(['Z', '+', '-'])?;
    let (fraction, zone) = rest.split_at(zone);
    let digits = fraction.strip_prefix('.').unwrap_or_default();
    let thousandths = format!("{digits:0<3}").get(..3)?.parse::<i64>().ok()?;
    let offset = match zone.split_at_checked(1)? {
        ("Z", _) => 0,
        (sign, zone) => {
            let (hours, minutes) = zone.split_once(':')?;
            let minutes = hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?;
            if sign == "-" { -minutes } else { minutes }
        }
    };
    Some((days * 86_400 + seconds - offset * 60) * 1_000 + thousandths)
}

fn span(value: &Value) -> Option<i64> {
    Some(milliseconds(value.at("to"))? - milliseconds(value.at("from"))?)
}

pub(super) fn event_ends_after_start(value: &Value, _: &Scope) -> bool {
    let (start, end) = (value.at("start"), value.at("end"));
    if truthy(value, "allDay") {
        return start.as_str() < end.as_str();
    }
    milliseconds(start)
        .zip(milliseconds(end))
        .is_some_and(|(start, end)| start < end)
}

pub(super) fn calendar_range(value: &Value, scope: &Scope) -> bool {
    #[allow(clippy::cast_precision_loss)]
    span(value).is_some_and(|span| span > 0 && span as f64 <= scope.number("MAX_CALENDAR_RANGE_MS"))
}

pub(super) fn within_a_month(value: &Value, _: &Scope) -> bool {
    span(value).is_some_and(|span| span > 0 && span <= 31 * 86_400_000)
}

/// Whether a page's saved values are plain data, not nested too deep.
pub(super) fn page_state_values(value: &Value, scope: &Scope) -> bool {
    fn is_plain(value: &Value, depth: f64, deepest: f64) -> bool {
        match value {
            Value::Null | Value::String(_) | Value::Bool(_) => true,
            Value::Number(number) => number.is_finite(),
            Value::Undefined | Value::Other(_) => false,
            Value::Array(items) => {
                depth <= deepest
                    && items
                        .iter()
                        .all(|item| is_plain(item, depth + 1.0, deepest))
            }
            Value::Object(object) => {
                depth <= deepest
                    && object
                        .values()
                        .all(|item| is_plain(item, depth + 1.0, deepest))
            }
        }
    }
    let deepest = scope.number("PAGE_STATE_MAX_DEPTH");
    let values = value.as_object();
    values.is_some_and(|values| values.values().all(|value| is_plain(value, 1.0, deepest)))
}

/// A cheap bound on a tool call's arguments, before anything reads them.
pub(super) fn arguments_fit(value: &Value, scope: &Scope) -> bool {
    #[allow(clippy::cast_precision_loss)]
    fn fits(value: &Value, depth: f64, deepest: f64, budget: &mut f64) -> bool {
        *budget -= value
            .as_str()
            .map_or(1.0, |text| js::length(text) as f64 + 1.0);
        if *budget < 0.0 || depth > deepest {
            return false;
        }
        match value {
            Value::Array(items) => items
                .iter()
                .all(|item| fits(item, depth + 1.0, deepest, budget)),
            Value::Object(object) => object.iter().all(|(key, item)| {
                *budget -= js::length(key) as f64;
                fits(item, depth + 1.0, deepest, budget)
            }),
            _ => true,
        }
    }
    let mut budget = scope.number("MAX_MCP_ARGUMENT_BYTES");
    let deepest = scope.number("MAX_MCP_ARGUMENT_DEPTH");
    fits(value, 0.0, deepest, &mut budget)
}

fn content_length(file: &Value) -> usize {
    js::length(file.at("content").as_str().unwrap_or_default())
}

const TOO_LARGE: &str = "The files are too large to import.";

#[allow(clippy::cast_precision_loss)]
pub(super) fn import_files(value: &Value, scope: &Scope, found: &mut Found) {
    let files = items(value);
    let total: usize = files.iter().map(content_length).sum();
    if total as f64 > scope.number("AGENT_IMPORT_MAX_TOTAL_LENGTH") {
        found.say(TOO_LARGE, Vec::new());
    }
    let paths: HashSet<_> = files.iter().map(|file| file.at("path").as_str()).collect();
    if paths.len() != files.len() {
        found.say("Each file can be sent once.", Vec::new());
    }
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn import_agents(value: &Value, scope: &Scope, found: &mut Found) {
    let files = || {
        items(value)
            .iter()
            .flat_map(|agent| items(agent.at("files")))
    };
    let total: usize = files().map(content_length).sum();
    if total as f64 > scope.number("AGENT_IMPORT_MAX_TOTAL_LENGTH") {
        found.say(TOO_LARGE, Vec::new());
    }
    if files().count() as f64 > scope.number("AGENT_IMPORT_MAX_FILES") {
        found.say("Too many files to import at once.", Vec::new());
    }
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn import_file_size(value: &Value, scope: &Scope, found: &mut Found) {
    let export = scope
        .list("EXPORT_PATHS")
        .any(|path| value.at("path").as_str() == Some(path));
    if !export && content_length(value) as f64 > scope.number("AGENT_IMPORT_MAX_FILE_LENGTH") {
        found.at("content", "The file is too large to import.");
    }
}

/// Rows count wherever a chart keeps them, so its marks cannot carry more.
pub(super) fn chart_rows(value: &Value, scope: &Scope, found: &mut Found) {
    let spec = value.at("spec");
    let marks = items(spec.at("marks")).iter();
    let rows = items(value.at("data")).len()
        + items(spec.at("data")).len()
        + marks
            .map(|mark| items(mark.at("data")).len())
            .sum::<usize>();
    let limit = scope.number("MAX_CHART_DATA_ROWS");
    #[allow(clippy::cast_precision_loss)]
    if rows as f64 > limit {
        let message = format!("Chart data exceeds the {}-row limit", grouped(limit));
        found.say(message, Vec::new());
    }
}

/// A whole number with commas between its thousands.
fn grouped(number: f64) -> String {
    let digits = js::number_text(number);
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}
