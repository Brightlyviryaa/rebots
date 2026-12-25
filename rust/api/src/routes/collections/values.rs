//! The values of a record, checked against its list's fields. Mirrors
//! `packages/core/src/collections` in TypeScript.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::is_day;
use rakazo_core::js::{finite_number, length, number_text, prefix, trim};

const TEXT_MAX: usize = 20_000;
const LIST_MAX: usize = 100;
/// Calendar times are columns of a record, never values.
const COLUMNS: [&str; 3] = ["startsAt", "endsAt", "allDay"];

fn named(field: &Value) -> &str {
    field.at("name").as_str().unwrap_or_default()
}

pub fn id_of(field: &Value) -> &str {
    field.at("id").as_str().unwrap_or_default()
}

fn refusal(field: &Value, expected: &str) -> ClientError {
    let message = format!("\"{}\" {expected}", named(field));
    ClientError::new(Kind::BadRequest, message)
}

fn text(field: &Value, value: &Value) -> Result<String, ClientError> {
    match value {
        Value::Number(number) => Ok(number_text(*number)),
        Value::Bool(value) => Ok(value.to_string()),
        Value::String(text) if length(text) <= TEXT_MAX => Ok(text.clone()),
        Value::String(_) => {
            let expected = format!("must be at most {TEXT_MAX} characters");
            Err(refusal(field, &expected))
        }
        _ => Err(refusal(field, "must be text")),
    }
}

/// A choice as its option's id. People and bots may also name it by its label.
fn option(field: &Value, value: &Value) -> Result<String, ClientError> {
    let given = text(field, value)?;
    let given = trim(&given);
    let options = field.at("options").as_array().unwrap_or_default();
    if options.is_empty() {
        return Ok(given.to_owned());
    }
    let label = |option: &Value| option.at("label").as_str().unwrap_or_default().to_owned();
    let lower = given.to_lowercase();
    let by_id = options.iter().find(|option| id_of(option) == given);
    let found = by_id.or_else(|| {
        options
            .iter()
            .find(|option| trim(&label(option)).to_lowercase() == lower)
    });
    found.map(|option| id_of(option).to_owned()).ok_or_else(|| {
        let labels = options.iter().map(label).collect::<Vec<_>>().join(", ");
        refusal(field, &format!("must be one of: {labels}"))
    })
}

fn list<'a>(field: &Value, value: &'a Value) -> Result<&'a [Value], ClientError> {
    let items = value.as_array().unwrap_or(std::slice::from_ref(value));
    if items.len() > LIST_MAX {
        let expected = format!("takes at most {LIST_MAX} items");
        return Err(refusal(field, &expected));
    }
    Ok(items)
}

fn parse(field: &Value, value: &Value) -> Result<Value, ClientError> {
    match field.at("type").as_str().unwrap_or_default() {
        "number" => {
            let number = match value {
                Value::String(text) => finite_number(text),
                value => value.as_number().filter(|number| number.is_finite()),
            };
            let number = number.ok_or_else(|| refusal(field, "must be a number"))?;
            Ok(number.into())
        }
        "boolean" => match value {
            Value::Bool(value) => Ok((*value).into()),
            Value::String(text) if text == "true" => Ok(true.into()),
            Value::String(text) if text == "false" => Ok(false.into()),
            _ => Err(refusal(field, "must be true or false")),
        },
        "date" => {
            let date = text(field, value)?;
            let date = trim(&date);
            if is_day(date) {
                Ok(date.into())
            } else {
                Err(refusal(field, "must be a date, as YYYY-MM-DD"))
            }
        }
        "select" => Ok(option(field, value)?.into()),
        "multi_select" => {
            let mut chosen: Vec<String> = Vec::new();
            for item in list(field, value)? {
                let id = option(field, item)?;
                if !id.is_empty() && !chosen.contains(&id) {
                    chosen.push(id);
                }
            }
            Ok(chosen.into())
        }
        _ => Ok(text(field, value)?.into()),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => true,
        Value::String(text) => trim(text).is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

pub struct Parsed {
    pub values: Object,
    /// Links to other records, which are stored apart.
    pub relations: Object,
}

/// The values a write may store: numbers as numbers, choices as option ids. An empty value clears
/// its field. Only the fields being written are checked, so a record with an older odd value can
/// still be edited.
pub fn parse_values(
    fields: &[Value],
    values: &Value,
    creating: bool,
) -> Result<Parsed, ClientError> {
    let known: HashMap<&str, &Value> = fields.iter().map(|field| (id_of(field), field)).collect();
    let mut parsed = Parsed {
        values: Object::new(),
        relations: Object::new(),
    };
    let given = values.as_object().into_iter().flat_map(Object::iter);
    for (id, value) in given.filter(|(id, _)| !COLUMNS.contains(id)) {
        let Some(field) = known.get(id) else {
            let ids = fields.iter().map(id_of).collect::<Vec<_>>().join(", ");
            let id = prefix(id, 80);
            let message = format!("This list has no field \"{id}\". Its fields: {ids}");
            return Err(ClientError::new(Kind::BadRequest, message));
        };
        if field.at("type").as_str() == Some("relation") {
            let mut linked = Vec::new();
            if !is_empty(value) {
                for item in list(field, value)? {
                    linked.push(text(field, item)?);
                }
            }
            parsed.relations.insert(id, linked);
        } else if is_empty(value) {
            if field.at("required").is_truthy() {
                return Err(refusal(field, "is required"));
            }
            parsed.values.insert(id, Value::Null);
        } else {
            parsed.values.insert(id, parse(field, value)?);
        }
    }
    let missing = fields.iter().filter(|field| {
        field.at("required").is_truthy()
            && field.at("type").as_str() != Some("relation")
            && is_empty(values.at(id_of(field)))
    });
    for field in missing.filter(|_| creating) {
        // A switch nobody touched shows as off, so it is saved as off.
        if field.at("type").as_str() == Some("boolean") {
            parsed.values.insert(id_of(field), false);
        } else {
            return Err(refusal(field, "is required"));
        }
    }
    Ok(parsed)
}

/// What a record is called where it is linked: its main field, or the first text it has.
pub fn title(fields: &[Value], values: &Value) -> String {
    let main = fields.iter().find(|field| field.at("primary").is_truthy());
    let texts = fields
        .iter()
        .filter(|field| field.at("type").as_str() == Some("text"));
    let candidates = main
        .map(id_of)
        .into_iter()
        .chain(["title", "name"])
        .chain(texts.map(id_of));
    let mut titles = candidates.filter_map(|id| values.at(id).as_str().map(trim));
    let title = titles.find(|title| !title.is_empty());
    title.unwrap_or("Untitled").to_owned()
}
