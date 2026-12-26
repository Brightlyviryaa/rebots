//! A message a bot wants to send, as the person changed it on its card. Mirrors
//! `packages/db/src/threads/outgoing-draft.ts`.

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::parse_json;

/// How an action starts that a tool of the connection catalog runs.
const CATALOG: &str = "__rakazoCatalogTool";
const MOST_PARTS: usize = 4;

/// A draft the person allowed: what they left in it, and the action that sends exactly that.
pub struct Edited {
    pub values: Value,
    pub request: Value,
}

/// The stored action is of another shape than the card's, so it cannot be told what was allowed.
pub struct Unknown;

/// The arguments that carry a draft's values.
fn arguments(draft: &Value, values: &Value) -> Object {
    let keys = draft.at("keys");
    let kind = values.at("kind").as_str().unwrap_or_default();
    let parts = [
        ("to", kind != "post"),
        ("body", true),
        ("subject", kind == "email"),
        ("replyTo", kind == "post"),
    ];
    let carried = parts.into_iter().filter_map(|(part, carried)| {
        let key = keys.at(part).as_str().filter(|_| carried)?;
        Some((key, values.at(part).clone()))
    });
    let mut arguments = Object::new();
    for (key, value) in carried {
        arguments.insert(key, value);
    }
    arguments
}

/// The one entry of a list of actions that sends the draft, and its arguments.
fn entry<'a>(arguments: &'a Object, batch: &Value) -> Option<(&'a Object, &'a Object)> {
    let part = |name| batch.at(name).as_str();
    let [item] = arguments.get(part("items")?)?.as_array()? else {
        return None;
    };
    let operation = item.at(part("action")?).as_str()?;
    let nested = item.at(part("arguments")?).as_object()?;
    (Some(operation) == part("operation")).then_some((item.as_object()?, nested))
}

/// The one address in a list, for a tool that takes a list of them.
fn only(value: &Value) -> Option<&Value> {
    let [address] = value.as_array()? else {
        return None;
    };
    address.as_str().map(|_| address)
}

/// The arguments with the values in them, where they are still the ones the card showed.
fn changed(arguments: &Object, draft: &Value, values: &Value) -> Option<Object> {
    let batch = draft.at("batch");
    let nested = match batch.is_undefined() {
        true => None,
        false => Some(entry(arguments, batch)?),
    };
    let original = nested.map_or(arguments, |(_, nested)| nested);
    let held = |key: &str| original.get(key).unwrap_or(&Value::Undefined);
    let email = values.at("kind").as_str() == Some("email");
    let to = draft.at("keys").at("to").as_str().filter(|_| email);
    let listed = to.filter(|key| only(held(key)).is_some());
    let body = draft.at("keys").at("body").as_str().unwrap_or_default();
    let lacks_body = email && !original.contains(body);

    let shown = self::arguments(draft, draft.at("values"));
    let same = shown.iter().all(|(key, value)| {
        if Some(key) == listed {
            only(held(key)) == Some(value)
        } else if key == body && lacks_body {
            value.as_str() == Some("")
        } else {
            held(key) == value
        }
    });
    if !same {
        return None;
    }
    let mut updated = original.clone();
    for (key, value) in self::arguments(draft, values).iter() {
        let value = value.clone();
        let is_left_out = key == body && lacks_body && value.as_str() == Some("");
        if Some(key) == listed {
            updated.insert(key, Value::from(vec![value]));
        } else if !is_left_out && !value.is_undefined() {
            updated.insert(key, value);
        }
    }
    let Some((item, _)) = nested else {
        return Some(updated);
    };
    let mut item = item.clone();
    item.insert(batch.at("arguments").as_str()?, updated);
    let mut arguments = arguments.clone();
    arguments.insert(batch.at("items").as_str()?, vec![Value::from(item)]);
    Some(arguments)
}

/// Puts what the person left in a draft into the action that sends it. Nothing when the answer is no
/// such draft, or the action is not the one the card showed.
pub fn edit(
    contract: &Contract,
    request: &Value,
    draft: &Value,
    answer: &str,
) -> Result<Option<Edited>, Unknown> {
    let answered = parse_json::<Value>(answer).ok();
    let answered = answered.and_then(|answer| contract.shape("draft/answer", &answer).ok());
    let answered = answered.map(|answer| answer.at("outgoingDraft").clone());
    let shown = draft.at("values");
    let Some(answered) = answered.filter(|values| values.at("kind") == shown.at("kind")) else {
        return Ok(None);
    };
    // The card changes the words of a post, never which one it answers.
    let values = match (shown, answered.at("kind").as_str()) {
        (Value::Object(shown), Some("post")) => {
            let mut values = shown.clone();
            values.insert("body", answered.at("body").clone());
            values.into()
        }
        _ => answered,
    };
    let Some(parts) = request.as_array() else {
        let arguments = request.as_object().ok_or(Unknown)?;
        let request = changed(arguments, draft, &values);
        return Ok(request.map(|request| Edited {
            values,
            request: request.into(),
        }));
    };
    // How the action names its arguments: bound to a route, or for the catalog's own tool.
    let [
        Value::String(marker),
        Value::String(tool),
        Value::Object(call),
        rest @ ..,
    ] = parts
    else {
        return Err(Unknown);
    };
    let is_bound = tool == "direct"
        && rest.is_empty()
        && ["route", "args"].map(|part| matches!(call.get(part), Some(Value::Object(_))))
            == [true; 2];
    let is_catalog = tool.ends_with("_execute_tool") && parts.len() <= MOST_PARTS;
    let name = if is_bound { "args" } else { "arguments" };
    let arguments = call.get(name).and_then(Value::as_object);
    let known = marker == CATALOG && (is_bound || is_catalog);
    let arguments = arguments.filter(|_| known).ok_or(Unknown)?;
    let Some(arguments) = changed(arguments, draft, &values) else {
        return Ok(None);
    };
    let mut call = call.clone();
    call.insert(name, arguments);
    let mut request = parts.to_vec();
    if let Some(part) = request.get_mut(2) {
        *part = call.into();
    }
    Ok(Some(Edited {
        values,
        request: request.into(),
    }))
}
