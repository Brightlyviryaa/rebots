//! Makes tools of what an OpenAPI document describes. Mirrors `importOpenApiDocument` in
//! `packages/adapters/src/integrations/installed-connectors.ts`.

use std::sync::{Arc, LazyLock};

use indexmap::IndexMap;
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::patterns::Pattern;
use rakazo_core::yaml::{Map, Value, read_any};
use regex::{Captures, Regex};
use url::Url;

use super::schemas::{Document, assigned, distinct};
use super::settings::{address, is_sensitive_header, is_transport_header};
use super::{MOST_OPERATIONS, Tools};
use crate::failure::setup;

const LONGEST_ADDRESS: usize = 2_048;
const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

static VARIABLE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"\{([^{}]+)\}"));
static ABSOLUTE: Pattern = Pattern::new(r"^[a-z][a-z\d+.-]*:", "i");
static JSON: Pattern = Pattern::new(r"^application\/(?:[\w.+-]*\+)?json\b", "i");

/// Reads a document, which can be JSON or YAML.
pub fn read(text: &str) -> Result<Value, Failure> {
    let document = read_any(text).filter(|document| document.as_map().is_some());
    document.ok_or_else(|| setup("OpenAPI document is not valid JSON or YAML"))
}

fn too_long() -> Failure {
    let message = format!("OpenAPI server URL exceeds {LONGEST_ADDRESS} characters");
    setup(message)
}

/// Where the API is. An address that is not a whole one starts from the document's.
fn base(document: &Map, from: &Url) -> Result<String, Failure> {
    let servers = document.get("servers").and_then(Value::as_list);
    let server = servers.and_then(|servers| servers.first());
    let server = server.and_then(Value::as_map);
    let given = server.and_then(|server| server.get("url")?.as_str());
    let given = given.filter(|url| !url.is_empty());
    if given.is_none() && servers.is_some_and(|servers| !servers.is_empty()) {
        return Err(setup("OpenAPI document must define servers[0].url"));
    }
    let given = given.unwrap_or("/");
    let variables = server.and_then(|server| server.get("variables")?.as_map());
    let usual = |name: &str| {
        let variable = variables.and_then(|variables| variables.get(name)?.as_map());
        variable.and_then(|variable| variable.get("default")?.as_str())
    };
    let pattern = VARIABLE.as_ref().map_err(|error| Failure::of(error))?;
    // Measured first, since repeating a long value can make a huge address of a small document.
    let mut length = js::length(given);
    for found in pattern.captures_iter(given) {
        let name = found.get(1).map_or("", |name| name.as_str());
        let message = "OpenAPI server variable must define a string default";
        let value = usual(name).ok_or_else(|| setup(message))?;
        length = length + js::length(value) - js::length(name) - 2;
    }
    if length > LONGEST_ADDRESS {
        return Err(too_long());
    }
    let named = |found: &Captures| {
        let name = found.get(1).map_or("", |name| name.as_str());
        usual(name).unwrap_or_default().to_owned()
    };
    let mut base = pattern.replace_all(given, named).into_owned();
    if !ABSOLUTE.is_in(&base) {
        let whole = from.join(&base);
        base = whole
            .map_err(|_| setup("OpenAPI server URL is invalid"))?
            .into();
        if base.len() > LONGEST_ADDRESS {
            return Err(too_long());
        }
    }
    address(&base)?;
    Ok(base)
}

/// `String(value)`, for telling places of parameters apart.
fn place(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(value)) => js::number_text(*value),
        Some(Value::Text(value)) => value.to_string(),
        Some(_) => "[object Object]".into(),
    }
}

struct Parameter {
    name: Arc<str>,
    about: Arc<Map>,
}

impl Parameter {
    fn is_in(&self, place: &str) -> bool {
        self.about.get("in").and_then(Value::as_str) == Some(place)
    }

    /// Whether its value is written as forms write them.
    fn is_form(&self) -> bool {
        match self.about.get("style") {
            None => true,
            style => style.and_then(Value::as_str) == Some("form"),
        }
    }

    fn says(&self, name: &str, wanted: bool) -> bool {
        matches!(self.about.get(name), Some(Value::Bool(value)) if *value == wanted)
    }
}

/// The parameters of a path, each unless the operation has one of the same name and place.
fn parameters(
    document: &mut Document,
    lists: [Option<&Value>; 2],
) -> Result<Vec<Parameter>, Failure> {
    let mut all: IndexMap<(String, Arc<str>), Parameter> = IndexMap::new();
    for value in lists.into_iter().flatten().filter_map(Value::as_list) {
        for value in value.iter() {
            document.spend(1)?;
            let about = document.followed(Some(value))?;
            let about = about.as_ref().and_then(Value::as_map);
            let Some((about, Value::Text(name))) = about.and_then(|it| Some((it, it.get("name")?)))
            else {
                continue;
            };
            let parameter = Parameter {
                name: name.clone(),
                about: about.clone(),
            };
            all.insert((place(about.get("in")), name.clone()), parameter);
        }
    }
    Ok(all.into_values().collect())
}

/// The kind of JSON that a request takes, the plain one before any other.
fn json_type(content: &Map) -> Option<Arc<str>> {
    let mut kinds = content.iter().map(|(kind, _)| kind);
    let plain = "application/json";
    match content.get(plain) {
        Some(_) => Some(plain.into()),
        None => kinds.find(|kind| JSON.is_in(kind)).cloned(),
    }
}

/// What a tool is given, and which of it goes where.
#[derive(Default)]
struct Input {
    properties: IndexMap<Arc<str>, Value>,
    required: Vec<Arc<str>>,
    query: Vec<Arc<str>>,
    /// Those that hold an object, or a list, whose parts are written side by side.
    form_objects: Vec<Arc<str>>,
    comma_separated: Vec<Arc<str>>,
    headers: Vec<Arc<str>>,
    /// The kind of JSON its body is, unless it is the plain one.
    media_type: Option<String>,
}

impl Input {
    fn add(
        &mut self,
        document: &mut Document,
        operation: &str,
        parameter: &Parameter,
    ) -> Result<(), Failure> {
        // A cookie is nothing that a model gives, and none is ever sent.
        if parameter.is_in("cookie") {
            return Ok(());
        }
        let name = &parameter.name;
        let schema = document.inlined(parameter.about.get("schema"), "string")?;
        let schema = schema.as_ref().and_then(Value::as_map).cloned();
        let schema = schema.unwrap_or_else(|| Arc::new(Map::from([("type", "string".into())])));
        let is_object = schema.get("type").and_then(Value::as_str) == Some("object");
        let description = parameter.about.get("description");
        let described = match description.filter(|it| it.as_str().is_some()) {
            Some(description) => assigned(&schema, [("description".into(), description.clone())]),
            None => schema,
        };
        document.spend(name.len() + 20)?;
        self.properties.insert(name.clone(), Value::Map(described));
        if parameter.is_in("query") {
            self.query.push(name.clone());
            if parameter.is_form() && is_object {
                self.form_objects.push(name.clone());
            }
            if parameter.is_form() && parameter.says("explode", false) {
                self.comma_separated.push(name.clone());
            }
        }
        if parameter.is_in("header") {
            if is_sensitive_header(name) || is_transport_header(name) {
                let message =
                    format!("OpenAPI operation {operation} contains unsafe header {name}");
                return Err(setup(message));
            }
            self.headers.push(name.clone());
        }
        if parameter.says("required", true) || parameter.is_in("path") {
            self.required.push(name.clone());
        }
        Ok(())
    }

    fn add_body(&mut self, document: &mut Document, body: Option<&Value>) -> Result<(), Failure> {
        let body = document.followed(body)?;
        let body = body.as_ref().and_then(Value::as_map);
        let content = body.and_then(|body| body.get("content")?.as_map());
        let Some((content, kind)) = content.and_then(|it| Some((it, json_type(it)?))) else {
            // Nothing is counted as a little, as TypeScript does.
            return Ok(());
        };
        let essence = kind.split(';').next().unwrap_or_default();
        let essence = js::trim(essence).to_lowercase();
        let takes = content.get(&kind).and_then(Value::as_map);
        let schema = document.inlined(takes.and_then(|takes| takes.get("schema")), "object")?;
        if let Some(schema @ Value::Map(_)) = schema {
            self.properties.insert("body".into(), schema);
            let is_required = body.and_then(|body| body.get("required"));
            if matches!(is_required, Some(Value::Bool(true))) {
                self.required.push("body".into());
            }
        }
        if !essence.is_empty() && essence != "application/json" {
            self.media_type = Some(essence);
        }
        Ok(())
    }
}

fn names(names: Vec<Arc<str>>) -> Value {
    names.into_iter().map(Value::Text).collect()
}

/// What a tool takes: an object with these parts, in the order JavaScript has them in.
pub fn takes(mut properties: IndexMap<Arc<str>, Value>, required: Vec<Value>) -> Value {
    // JavaScript would take it for what the object is made from.
    properties.shift_remove("__proto__");
    let mut takes = vec![
        ("type", Value::from("object")),
        ("properties", properties.into_iter().collect::<Map>().into()),
    ];
    if !required.is_empty() {
        takes.push(("required", distinct(required).into_iter().collect()));
    }
    let takes = takes.into_iter();
    let takes: Map = takes.map(|(name, value)| (name.into(), value)).collect();
    takes.into()
}

fn tool(
    document: &mut Document,
    path: &str,
    method: &str,
    of_path: &Map,
    operation: &Map,
) -> Result<Option<Value>, Failure> {
    let Some(Value::Text(id)) = operation.get("operationId") else {
        return Ok(None);
    };
    if id.is_empty() {
        return Ok(None);
    }
    document.next_tool();
    let mut input = Input::default();
    let lists = [of_path.get("parameters"), operation.get("parameters")];
    for parameter in parameters(document, lists)? {
        input.add(document, id, &parameter)?;
    }
    input.add_body(document, operation.get("requestBody"))?;
    let method = method.to_uppercase();
    let said = [operation.get("description"), operation.get("summary")];
    let said = said.into_iter().flatten().find(|it| it.as_str().is_some());
    let said = said.cloned();
    let required = input.required.into_iter().map(Value::Text).collect();
    let mut tool = vec![
        ("id", Value::Text(id.clone())),
        ("name", Value::Text(id.clone())),
        (
            "description",
            said.unwrap_or_else(|| format!("{method} {path}").into()),
        ),
        ("readOnly", (method == "GET").into()),
        ("method", method.into()),
        ("path", path.into()),
        ("inputSchema", takes(input.properties, required)),
        ("queryParameters", names(input.query)),
        ("headerParameters", names(input.headers)),
    ];
    for (name, given) in [
        ("formObjectQueryParameters", input.form_objects),
        ("commaSeparatedQueryParameters", input.comma_separated),
    ] {
        if !given.is_empty() {
            tool.push((name, names(given)));
        }
    }
    if let Some(kind) = input.media_type {
        tool.push(("bodyMediaType", kind.into()));
    }
    let tool = tool.into_iter();
    let tool: Map = tool.map(|(name, value)| (name.into(), value)).collect();
    Ok(Some(tool.into()))
}

/// The tools of the API that a document from this address describes.
pub fn import(document: &Value, from: &Url) -> Result<Tools, Failure> {
    let Some(root) = document.as_map() else {
        return Err(setup("OpenAPI document is not valid JSON or YAML"));
    };
    let base = base(root, from)?;
    let paths = root.get("paths").and_then(Value::as_map);
    let paths = paths.ok_or_else(|| setup("OpenAPI document has no paths"))?;
    let mut document = Document::new(document);
    let mut tools = Vec::new();
    for (path, of_path) in paths.iter() {
        let Some(of_path) = of_path.as_map() else {
            continue;
        };
        for method in METHODS {
            let Some(operation) = of_path.get(method).and_then(Value::as_map) else {
                continue;
            };
            if tools.len() < MOST_OPERATIONS {
                tools.extend(tool(&mut document, path, method, of_path, operation)?);
            }
        }
    }
    if tools.is_empty() {
        return Err(setup("OpenAPI document has no operations with operationId"));
    }
    Tools::new(base, &Value::from_iter(tools))
}
