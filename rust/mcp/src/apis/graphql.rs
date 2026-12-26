//! Makes tools of what a GraphQL API can be asked. Mirrors `importGraphqlSchema` in
//! `packages/adapters/src/integrations/graphql-connectors.ts`.

use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::yaml::{Map, Value};

use super::openapi::takes;
use super::schemas::{assigned, size};
use super::{MOST_OPERATIONS, Tools};
use crate::failure::setup;

const LONGEST_SELECTION: usize = 6_000;
/// The bytes of all tools of one API. A few types that hold each other can stand for a huge one.
const MOST_BYTES: usize = 8_000_000;
/// How many objects are inside each other in what a tool takes and in what it answers.
const DEEPEST: usize = 2;

pub const INTROSPECTION: &str = "query RakazoIntrospection {
  __schema {
    queryType { name }
    mutationType { name }
    types {
      kind
      name
      fields(includeDeprecated: true) {
        name
        description
        args {
          name
          description
          type { ...TypeRef }
          defaultValue
        }
        type { ...TypeRef }
      }
      inputFields {
        name
        description
        type { ...TypeRef }
        defaultValue
      }
      enumValues(includeDeprecated: true) { name }
      possibleTypes { kind name }
    }
  }
}
fragment TypeRef on __Type {
  kind
  name
  ofType {
    kind
    name
    ofType {
      kind
      name
      ofType {
        kind
        name
        ofType {
          kind
          name
          ofType {
            kind
            name
            ofType {
              kind
              name
              ofType { kind name }
            }
          }
        }
      }
    }
  }
}";

// What is not shaped as the specification says is left out.

/// A field that is given and not `null`.
fn given<'a>(map: &'a Map, name: &str) -> Option<&'a Value> {
    map.get(name).filter(|value| !matches!(value, Value::Null))
}

/// What somebody wrote of it, if anything.
fn described(map: &Map) -> Option<&Value> {
    given(map, "description").filter(|value| match value {
        Value::Text(text) => !text.is_empty(),
        Value::Bool(value) => *value,
        Value::Number(value) => *value != 0.0,
        _ => true,
    })
}

/// The objects of a list, or none where there is no list.
fn objects<'a>(map: &'a Map, name: &str) -> Vec<&'a Arc<Map>> {
    let items = map.get(name).and_then(Value::as_list);
    items.map_or_else(Vec::new, |items| {
        items.iter().filter_map(Value::as_map).collect()
    })
}

/// A name, unless there is none or an empty one.
fn name(map: &Map) -> Option<&Arc<str>> {
    match map.get("name") {
        Some(Value::Text(name)) => Some(name).filter(|name| !name.is_empty()),
        _ => None,
    }
}

/// The schema of any value of a kind.
fn plain(kind: &str) -> Value {
    Map::from([("type", kind.into())]).into()
}

fn kind(kind: &Map) -> &str {
    kind.get("kind").and_then(Value::as_str).unwrap_or_default()
}

/// The type of a field, or what a list or a type that is never `null` is made of.
fn of<'a>(map: &'a Map, name: &str) -> Option<&'a Arc<Map>> {
    map.get(name)?.as_map()
}

fn is_needed(kind_of: Option<&Arc<Map>>) -> bool {
    kind_of.is_some_and(|it| kind(it) == "NON_NULL")
}

/// Whether nothing works without a value for it.
fn must_be_given(argument: &Map) -> bool {
    is_needed(of(argument, "type")) && given(argument, "defaultValue").is_none()
}

/// The name of a type as GraphQL writes it.
fn written(kind_of: Option<&Arc<Map>>) -> String {
    let Some(kind_of) = kind_of else {
        return "String".into();
    };
    let inner = || written(of(kind_of, "ofType"));
    match kind(kind_of) {
        "NON_NULL" => format!("{}!", inner()),
        "LIST" => format!("[{}]", inner()),
        _ => name(kind_of).map_or_else(|| "String".into(), ToString::to_string),
    }
}

fn unwrapped(kind_of: Option<&Arc<Map>>) -> Option<&Arc<Map>> {
    let mut kind_of = kind_of;
    while let Some(outer) = kind_of.filter(|it| matches!(kind(it), "NON_NULL" | "LIST")) {
        kind_of = of(outer, "ofType");
    }
    kind_of
}

/// Parts of a selection, no longer than one may be.
#[derive(Default)]
struct Parts {
    text: String,
    length: usize,
}

impl Parts {
    /// Adds a part if there is room for it.
    fn add(&mut self, part: &str) -> bool {
        let space = usize::from(!self.text.is_empty());
        let length = self.length + space + js::length(part);
        if length > LONGEST_SELECTION {
            return false;
        }
        if space > 0 {
            self.text.push(' ');
        }
        self.text.push_str(part);
        self.length = length;
        true
    }
}

const NAME_OF_TYPE: &str = "__typename";

#[derive(Default)]
struct Schema<'a> {
    types: HashMap<&'a str, &'a Arc<Map>>,
    /// What was made of a type already, by its kind, its name and how deep it is.
    taken: HashMap<(&'a str, usize), Value>,
    enums: HashMap<&'a str, Value>,
    selected: HashMap<(&'a str, &'a str, usize), Arc<str>>,
}

impl<'a> Schema<'a> {
    fn parts(&self, name: &str, of: &str) -> Vec<&'a Arc<Map>> {
        let found = self.types.get(name);
        found.map_or_else(Vec::new, |found| objects(found, of))
    }

    /// The schema of a value of this type, which may be `null` where the type lets it.
    fn takes(&mut self, kind_of: Option<&'a Arc<Map>>, depth: usize) -> Value {
        let Some(outer) = kind_of else {
            return Map::default().into();
        };
        if kind(outer) == "NON_NULL" {
            return self.takes_some(of(outer, "ofType"), depth);
        }
        let either = [self.takes_some(kind_of, depth), plain("null")];
        Map::from([("anyOf", Value::from_iter(either))]).into()
    }

    fn takes_some(&mut self, kind_of: Option<&'a Arc<Map>>, depth: usize) -> Value {
        let Some(kind_of) = kind_of else {
            return Map::default().into();
        };
        let own = name(kind_of).map(|name| &**name);
        match (kind(kind_of), own) {
            ("LIST", _) => {
                let items = self.takes(of(kind_of, "ofType"), depth);
                Map::from([("type", "array".into()), ("items", items)]).into()
            }
            ("SCALAR", Some("Int" | "Long")) => plain("integer"),
            ("SCALAR", Some("Float")) => plain("number"),
            ("SCALAR", Some("Boolean")) => plain("boolean"),
            ("SCALAR", _) => plain("string"),
            ("ENUM", Some(own)) => self.one_of(own),
            ("INPUT_OBJECT" | "OBJECT", Some(own)) if depth < DEEPEST => self.object(own, depth),
            _ => plain("object"),
        }
    }

    fn one_of(&mut self, own: &'a str) -> Value {
        if let Some(known) = self.enums.get(own) {
            return known.clone();
        }
        let values = self.parts(own, "enumValues").into_iter();
        let values: Vec<_> = values.filter_map(|value| name(value)).collect();
        let schema = if values.is_empty() {
            plain("string")
        } else {
            let values = values.into_iter().cloned().map(Value::Text).collect();
            Map::from([("type", "string".into()), ("enum", values)]).into()
        };
        self.enums.insert(own, schema.clone());
        schema
    }

    fn object(&mut self, own: &'a str, depth: usize) -> Value {
        if let Some(known) = self.taken.get(&(own, depth)) {
            return known.clone();
        }
        let found = self.types.get(own);
        let is_input = found.is_some_and(|found| given(found, "inputFields").is_some());
        let of = if is_input { "inputFields" } else { "fields" };
        let taken = self.arguments(self.parts(own, of), depth + 1);
        let taken = takes(taken.properties, taken.required);
        self.taken.insert((own, depth), taken.clone());
        taken
    }

    /// What is given by name: to a field that is asked for, or as the parts of an object.
    fn arguments(&mut self, all: Vec<&'a Arc<Map>>, depth: usize) -> Arguments {
        let mut read = Arguments::default();
        for argument in all {
            let Some(own) = name(argument) else {
                continue;
            };
            let kind_of = of(argument, "type");
            let mut schema = self.takes(kind_of, depth);
            if let (Some(description), Some(map)) = (described(argument), schema.as_map()) {
                let description = ("description".into(), description.clone());
                schema = Value::Map(assigned(map, [description]));
            }
            read.properties.insert(own.clone(), schema);
            if must_be_given(argument) {
                read.required.push(Value::Text(own.clone()));
            }
            let has_usual = is_needed(kind_of) && given(argument, "defaultValue").is_some();
            let kind_of = match kind_of.filter(|_| has_usual) {
                Some(outer) => of(outer, "ofType"),
                None => kind_of,
            };
            read.types.push((own.clone(), written(kind_of).into()));
        }
        read
    }

    /// What to ask back of an answer of this type.
    fn selection(&mut self, kind_of: Option<&'a Arc<Map>>, depth: usize) -> Arc<str> {
        let Some((kind_of, own)) = unwrapped(kind_of).and_then(|it| Some((it, name(it)?))) else {
            return "".into();
        };
        let kind = kind(kind_of);
        if matches!(kind, "SCALAR" | "ENUM") {
            return "".into();
        }
        if depth >= DEEPEST {
            return NAME_OF_TYPE.into();
        }
        if let Some(known) = self.selected.get(&(kind, own, depth)) {
            return known.clone();
        }
        let selected: Arc<str> = match kind {
            "UNION" => self.of_union(own, depth).into(),
            _ => self.of_fields(own, depth).into(),
        };
        self.selected.insert((kind, own, depth), selected.clone());
        selected
    }

    fn of_union(&mut self, own: &'a str, depth: usize) -> String {
        let mut parts = Parts::default();
        parts.add(NAME_OF_TYPE);
        for possible in self.parts(own, "possibleTypes") {
            let Some(name) = name(possible).filter(|_| kind(possible) == "OBJECT") else {
                continue;
            };
            let selected = self.selection(Some(possible), depth);
            if !parts.add(&format!("... on {name} {{ {selected} }}")) {
                break;
            }
        }
        parts.text
    }

    fn of_fields(&mut self, own: &'a str, depth: usize) -> String {
        let mut parts = Parts::default();
        for field in self.parts(own, "fields") {
            let Some(name) = name(field).filter(|name| !name.starts_with("__")) else {
                continue;
            };
            // Nobody can make up what a field needs to be given.
            if objects(field, "args").iter().any(|it| must_be_given(it)) {
                continue;
            }
            let Some(kind_of) = unwrapped(of(field, "type")) else {
                continue;
            };
            let had_room = match kind(kind_of) {
                "SCALAR" | "ENUM" => parts.add(name),
                "OBJECT" | "INTERFACE" | "UNION" if depth == 0 => {
                    let nested = self.selection(Some(kind_of), depth + 1);
                    nested.is_empty() || parts.add(&format!("{name} {{ {nested} }}"))
                }
                _ => true,
            };
            if !had_room {
                break;
            }
        }
        if parts.text.is_empty() {
            return NAME_OF_TYPE.into();
        }
        parts.text
    }

    /// The tools that a query or a mutation is.
    fn operations(&mut self, root: Option<&Arc<Map>>, of: &str) -> Vec<Value> {
        let root = root.and_then(|root| name(root));
        let mut tools = Vec::new();
        for field in root.map_or_else(Vec::new, |root| self.parts(root, "fields")) {
            let Some(own) = name(field).filter(|name| !name.starts_with("__")) else {
                continue;
            };
            let id = format!("{of}_{own}");
            let asked = self.arguments(objects(field, "args"), 0);
            // JavaScript would take it for what the object is made from.
            let types = asked.types.into_iter();
            let types: Map = types.filter(|(name, _)| &**name != "__proto__").collect();
            let description = given(field, "description").cloned();
            let description = description.unwrap_or_else(|| format!("{of} {own}").into());
            let selection = self.selection(self::of(field, "type"), 0);
            let tool = [
                ("id", js::prefix(&id, 160).into()),
                ("name", Value::Text(own.clone())),
                ("description", description),
                ("operationType", of.into()),
                ("fieldName", Value::Text(own.clone())),
                ("variableTypes", types.into()),
                ("inputSchema", takes(asked.properties, asked.required)),
                ("readOnly", (of == "query").into()),
                ("selection", Value::Text(selection)),
            ];
            tools.push(Map::from(tool).into());
        }
        tools
    }
}

/// What is given by name.
#[derive(Default)]
struct Arguments {
    properties: IndexMap<Arc<str>, Value>,
    required: Vec<Value>,
    types: Vec<(Arc<str>, Value)>,
}

/// As many of each as there is room for, so that neither is left out.
fn bounded(mut queries: Vec<Value>, mut mutations: Vec<Value>) -> Vec<Value> {
    if queries.len() + mutations.len() > MOST_OPERATIONS {
        let half = mutations.len().min(MOST_OPERATIONS / 2);
        queries.truncate(MOST_OPERATIONS - half);
        mutations.truncate(MOST_OPERATIONS - queries.len());
    }
    queries.extend(mutations);
    queries
}

/// Reads what an API answered to [`INTROSPECTION`].
pub fn read(text: &str) -> Result<Value, Failure> {
    let answer: Value = js::parse_json(text).map_err(|error| {
        let message = "GraphQL introspection response was not valid JSON";
        setup(message).caused_by(Failure::of(&error))
    })?;
    let object = answer
        .as_map()
        .ok_or_else(|| setup("GraphQL introspection response was not a JSON object"))?;
    let errors = object.get("errors").and_then(Value::as_list);
    if let Some(first) = errors.and_then(|errors| errors.first()) {
        let said = first
            .as_map()
            .and_then(|error| error.get("message")?.as_str());
        return Err(setup(said.unwrap_or("GraphQL introspection failed")));
    }
    Ok(answer)
}

/// The tools of an API that answered [`INTROSPECTION`] so.
pub fn import(source: &str, answer: &Value) -> Result<Tools, Failure> {
    let answer = answer.as_map();
    let data = answer.and_then(|answer| within(answer, "data").or(Some(answer)));
    let schema = data.and_then(|data| within(data, "__schema"));
    let schema = schema.ok_or_else(|| setup("GraphQL introspection returned no schema"))?;
    let mut known = Schema::default();
    let types = objects(schema, "types").into_iter();
    known.types = types.filter_map(|it| Some((&**name(it)?, it))).collect();
    let queries = known.operations(within(schema, "queryType"), "query");
    let mutations = known.operations(within(schema, "mutationType"), "mutation");
    let operations = bounded(queries, mutations);
    if operations.is_empty() {
        let message = "GraphQL schema has no query or mutation fields";
        return Err(setup(message));
    }
    let operations = Value::from_iter(operations);
    if size(Some(&operations), &mut HashMap::new()) > MOST_BYTES {
        return Err(too_large());
    }
    Tools::new(source.to_owned(), &operations)
}

pub fn too_large() -> Failure {
    setup("GraphQL introspection response is too large")
}

fn within<'a>(map: &'a Map, name: &str) -> Option<&'a Arc<Map>> {
    map.get(name)?.as_map()
}
