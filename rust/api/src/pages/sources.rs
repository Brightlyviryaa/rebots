//! The data a page declares in the comment its source opens with. Mirrors the reading half of
//! `packages/page-kit/src/compile.ts` and `widget.ts`.

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{is_space, json_text, length, number_text, parse_json, trim};
use rakazo_core::sealed::digest;

const COLLECTIONS_MAX: usize = 8;
const ID_MAX: usize = 64;
const LIVE_ARGS_MAX: usize = 8_192;
const WIDGET_VALUE_MAX: usize = 64;

/// A comment that breaks the rules for one, which a page saved before they were checked can have.
struct Broken;

fn declared(source: &str) -> Result<Object, Broken> {
    let Some(text) = comment(source) else {
        return Ok(Object::new());
    };
    match parse_json(text).map_err(|_| Broken)? {
        Value::Object(declared) => Ok(declared),
        _ => Ok(Object::new()),
    }
}

/// The text between `/* page-sources` at the start of the source and the comment's end.
fn comment(source: &str) -> Option<&str> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let opened = source.trim_start_matches(is_space).strip_prefix("/*")?;
    let blank = |character| matches!(character, ' ' | '\t');
    let named = opened.trim_start_matches(blank);
    let after = named.strip_prefix("page-sources")?;
    let rest = after.trim_start_matches(blank);
    let line = rest.strip_prefix("\r\n").or(rest.strip_prefix('\n'));
    let same_line = rest.starts_with('{') && rest.len() < after.len();
    let body = line.or(same_line.then_some(rest))?;
    body.split_once("*/").map(|(body, _)| body)
}

fn check_id(id: &str) -> Result<(), Broken> {
    if length(id) > ID_MAX {
        Err(Broken)
    } else {
        Ok(())
    }
}

/// The lists a page connects to by the names it gives them, or none when its comment is broken.
pub fn collections(contract: &Contract, source: &str) -> Object {
    let read = || {
        let mut bindings = Object::new();
        for (id, entry) in declared(source)?.iter() {
            let named = entry
                .as_object()
                .is_some_and(|it| it.contains("collection"));
            if named {
                check_id(id)?;
                let binding = contract.shape("page/collection", entry);
                bindings.insert(id, binding.map_err(|_| Broken)?);
            }
        }
        if bindings.len() > COLLECTIONS_MAX {
            return Err(Broken);
        }
        Ok(bindings)
    };
    read().unwrap_or_else(|Broken| Object::new())
}

/// The tool a source is read again with, and its arguments.
fn live(contract: &Contract, id: &str, entry: &Object) -> Result<Value, Broken> {
    let Some(live) = entry.get("live") else {
        return Ok(Value::Null);
    };
    check_id(id)?;
    let live = contract.shape("page/live", live).map_err(|_| Broken)?;
    let args = live.at("args");
    if !args.is_undefined() && json_text(args).len() > LIVE_ARGS_MAX {
        return Err(Broken);
    }
    Ok(live)
}

/// A property the value itself has, as JavaScript's own-property check finds it. How long a list is
/// can only be the last step of a path, so `shown` finds that.
fn own<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(object) => object.get(key),
        Value::Array(items) => {
            let index: usize = key.parse().ok()?;
            items.get(index).filter(|_| index.to_string() == key)
        }
        _ => None,
    }
}

fn shown(data: &Value, path: &Value) -> String {
    let mut at = Some(data);
    let mut listed = None;
    for key in path.as_array().unwrap_or_default() {
        let key = key.as_str().unwrap_or_default();
        listed = at.and_then(Value::as_array).filter(|_| key == "length");
        at = at.and_then(|value| own(value, key));
    }
    let text = match at {
        None => listed.map_or_else(String::new, |items| items.len().to_string()),
        Some(Value::String(text)) => trim(text).to_owned(),
        Some(Value::Number(number)) => number_text(*number),
        _ => String::new(),
    };
    let text: String = text.chars().take(WIDGET_VALUE_MAX).collect();
    if text.is_empty() { "—".into() } else { text }
}

/// What the page shows on a Home Screen. A new tool, arguments or selected live fields change its
/// `binding`, which asks for consent again.
pub fn widget(contract: &Contract, source: &str) -> Option<Value> {
    let declared = declared(source).ok()?;
    let mut widgets = declared.iter().filter_map(|(id, entry)| {
        let entry = entry.as_object()?;
        Some((id, entry, entry.get("widget")?))
    });
    let (id, entry, layout) = widgets.next()?;
    if widgets.next().is_some() {
        return None;
    }
    let layout = contract.shape("page/widget", layout).ok()?;
    let live = live(contract, id, entry).ok()?;
    let given = |key| entry.get(key).filter(|value| !value.is_nullish());
    let data = given("value").or(entry.get("snapshot"));
    let fields = layout.at("fields").as_array().unwrap_or_default();
    let binding = if live.is_nullish() {
        "snapshot".into()
    } else {
        let paths: Vec<Value> = fields.iter().map(|it| it.at("path").clone()).collect();
        digest(&json_text(&Value::Array(vec![live, paths.into()])))
    };
    let item = |field: &Value| {
        let value = shown(data.unwrap_or(&Value::Undefined), field.at("path"));
        let item = [
            ("label", field.at("label").clone()),
            ("value", value.into()),
        ];
        item.into_iter().collect()
    };
    let items: Vec<Object> = fields.iter().map(item).collect();
    let widget: Object = [
        ("layout", layout.at("layout").clone()),
        ("binding", binding.into()),
        ("items", items.into()),
    ]
    .into_iter()
    .collect();
    Some(widget.into())
}
