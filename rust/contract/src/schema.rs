//! The schemas, as `packages/contracts` exported them.

use std::collections::{HashMap, HashSet};

use rakazo_core::js;
use regress::Regex;
use serde::Deserialize;

use crate::rules::{self, Refine, SuperRefine, Transform};
use crate::value::{Object, Value};

pub(crate) type NodeId = usize;

/// What a schema does with a missing property.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Presence {
    /// Accepts it, giving nothing.
    Optional,
    /// Gives a value in its place.
    Defaulted,
}

/// A literal, which JSON cannot hold when it is `undefined`.
#[derive(Deserialize)]
struct Literal {
    #[serde(default)]
    value: Value,
}

fn literals(values: Vec<Literal>) -> Vec<Value> {
    values.into_iter().map(|literal| literal.value).collect()
}

type Pattern = (String, String);

#[derive(Deserialize)]
struct RawContract {
    procedures: HashMap<String, RawProcedure>,
    shapes: HashMap<String, NodeId>,
    nodes: Vec<RawNode>,
}

#[derive(Deserialize)]
struct RawProcedure {
    input: Option<NodeId>,
    output: Option<RawOutput>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawOutput {
    Value(NodeId),
    Events { events: NodeId },
}

#[derive(Deserialize)]
struct RawNode {
    #[serde(flatten)]
    schema: RawSchema,
    optin: Option<Presence>,
    optout: Option<Presence>,
    message: Option<String>,
    #[serde(default)]
    checks: Vec<RawCheck>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RawSchema {
    String,
    Number,
    Boolean,
    Null,
    Any,
    Unknown,
    Never,
    Void,
    Object {
        shape: Vec<(String, NodeId)>,
        catchall: Option<NodeId>,
    },
    Array {
        element: NodeId,
    },
    Tuple {
        items: Vec<NodeId>,
        rest: Option<NodeId>,
    },
    Record {
        key: NodeId,
        element: NodeId,
        mode: Option<String>,
        #[serde(default)]
        partial: bool,
        keys: Option<Vec<Value>>,
    },
    Enum {
        values: Vec<Value>,
    },
    Literal {
        values: Vec<Literal>,
    },
    Union {
        options: Vec<NodeId>,
        discriminator: Option<String>,
        #[serde(default)]
        tags: Vec<Vec<Literal>>,
    },
    Intersection {
        left: NodeId,
        right: NodeId,
    },
    Optional {
        inner: NodeId,
    },
    Nullable {
        inner: NodeId,
    },
    #[serde(rename = "nonoptional")]
    NonOptional {
        inner: NodeId,
    },
    Default {
        inner: NodeId,
        default: Literal,
    },
    Catch {
        inner: NodeId,
        instead: Literal,
    },
    Pipe {
        r#in: NodeId,
        out: NodeId,
    },
    Transform {
        rule: String,
        #[serde(default)]
        given: Value,
    },
    Lazy {
        inner: NodeId,
    },
    TemplateLiteral {
        pattern: Pattern,
    },
}

#[derive(Deserialize)]
struct RawCheck {
    #[serde(flatten)]
    test: RawTest,
    #[serde(default)]
    abort: bool,
    message: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "check", rename_all = "snake_case")]
enum RawTest {
    MinLength {
        limit: f64,
    },
    MaxLength {
        limit: f64,
    },
    GreaterThan {
        limit: f64,
        inclusive: bool,
    },
    LessThan {
        limit: f64,
        inclusive: bool,
    },
    Safeint,
    StartsWith {
        prefix: String,
    },
    Url {
        protocol: Option<Pattern>,
    },
    Pattern {
        format: String,
        pattern: Pattern,
    },
    Overwrite {
        rule: String,
    },
    Refine {
        rule: String,
        #[serde(default)]
        given: Value,
        #[serde(default)]
        path: Vec<String>,
    },
    SuperRefine {
        rule: String,
        #[serde(default)]
        given: Value,
    },
}

pub(crate) enum Schema {
    String,
    Number,
    Boolean,
    Null,
    Anything,
    Never,
    Void,
    Object {
        shape: Vec<(String, NodeId)>,
        known: HashSet<String>,
        rest: Rest,
    },
    Array(NodeId),
    Tuple {
        items: Vec<NodeId>,
        rest: Option<NodeId>,
    },
    Record {
        key: NodeId,
        element: NodeId,
        loose: bool,
        /// Every key there must be.
        required: Option<Vec<Value>>,
        /// Whether the key schema lists its keys, so any other is unrecognized.
        listed: bool,
    },
    OneOf(Vec<Value>),
    Union(Vec<NodeId>),
    Tagged {
        tag: String,
        /// Tags of more than one option have none.
        options: Vec<(Value, Option<NodeId>)>,
    },
    Intersection(NodeId, NodeId),
    Optional(NodeId),
    Nullable(NodeId),
    NonOptional(NodeId),
    Default(NodeId, Value),
    /// What the value is instead of one that is wrong.
    Catch(NodeId, Value),
    Pipe(NodeId, NodeId),
    Transform(Transform, Object),
    Lazy(NodeId),
    Template(Regex),
}

/// What an object does with properties outside its shape.
pub(crate) enum Rest {
    Drop,
    Refuse,
    Check(NodeId),
}

pub(crate) enum Test {
    MinLength(f64),
    MaxLength(f64),
    AtLeast { limit: f64, inclusive: bool },
    AtMost { limit: f64, inclusive: bool },
    SafeInteger,
    StartsWith(String),
    Url { protocol: Option<Regex> },
    Pattern { shown: String, pattern: Regex },
    Overwrite(fn(&str) -> String),
    Refine(Refine, Object, Vec<String>),
    SuperRefine(SuperRefine, Object),
}

pub(crate) struct Check {
    pub test: Test,
    pub abort: bool,
    pub message: Option<String>,
}

pub(crate) struct Node {
    pub schema: Schema,
    pub optin: Option<Presence>,
    pub optout: bool,
    pub message: Option<String>,
    pub checks: Vec<Check>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Output {
    /// Whatever the handler returns.
    Anything,
    Value(NodeId),
    Events(NodeId),
}

#[derive(Clone, Copy)]
pub(crate) struct Procedure {
    pub input: Option<NodeId>,
    pub output: Output,
}

pub(crate) struct Contract {
    pub procedures: HashMap<String, Procedure>,
    /// Schemas no procedure names.
    pub shapes: HashMap<String, NodeId>,
    pub nodes: Vec<Node>,
}

type Loaded<T> = Result<T, String>;

fn regex((source, flags): &Pattern) -> Loaded<Regex> {
    Regex::with_flags(source, flags.as_str())
        .map_err(|error| format!("Pattern {source} cannot be read: {error}"))
}

/// A rule's constants, if it has any.
fn object(given: Value) -> Object {
    match given {
        Value::Object(given) => given,
        _ => Object::new(),
    }
}

fn missing(id: &str) -> String {
    format!("Rule {id} of rust/contract/generated/rules.json has no Rust version in rules.rs")
}

impl RawTest {
    fn load(self) -> Loaded<Test> {
        Ok(match self {
            Self::MinLength { limit } => Test::MinLength(limit),
            Self::MaxLength { limit } => Test::MaxLength(limit),
            Self::GreaterThan { limit, inclusive } => Test::AtLeast { limit, inclusive },
            Self::LessThan { limit, inclusive } => Test::AtMost { limit, inclusive },
            Self::Safeint => Test::SafeInteger,
            Self::StartsWith { prefix } => Test::StartsWith(prefix),
            Self::Url { protocol } => Test::Url {
                protocol: protocol.as_ref().map(regex).transpose()?,
            },
            Self::Pattern { format, pattern } => Test::Pattern {
                shown: format_message(&format, &pattern),
                pattern: regex(&pattern)?,
            },
            Self::Overwrite { rule } => {
                Test::Overwrite(rules::overwrite(&rule).ok_or_else(|| missing(&rule))?)
            }
            Self::Refine { rule, given, path } => Test::Refine(
                rules::refine(&rule).ok_or_else(|| missing(&rule))?,
                object(given),
                path,
            ),
            Self::SuperRefine { rule, given } => Test::SuperRefine(
                rules::super_refine(&rule).ok_or_else(|| missing(&rule))?,
                object(given),
            ),
        })
    }
}

/// What to say about text without the format.
fn format_message(format: &str, (source, flags): &Pattern) -> String {
    match format {
        "email" => "Invalid email address".into(),
        "uuid" => "Invalid UUID".into(),
        "datetime" => "Invalid ISO datetime".into(),
        "date" => "Invalid ISO date".into(),
        _ => format!("Invalid string: must match pattern /{source}/{flags}"),
    }
}

impl RawSchema {
    fn load(self, never: impl Fn(NodeId) -> bool) -> Loaded<Schema> {
        Ok(match self {
            Self::String => Schema::String,
            Self::Number => Schema::Number,
            Self::Boolean => Schema::Boolean,
            Self::Null => Schema::Null,
            Self::Any | Self::Unknown => Schema::Anything,
            Self::Never => Schema::Never,
            Self::Void => Schema::Void,
            Self::Object { shape, catchall } => Schema::Object {
                known: shape.iter().map(|(key, _)| key.clone()).collect(),
                shape,
                rest: match catchall {
                    None => Rest::Drop,
                    Some(node) if never(node) => Rest::Refuse,
                    Some(node) => Rest::Check(node),
                },
            },
            Self::Array { element } => Schema::Array(element),
            Self::Tuple { items, rest } => Schema::Tuple { items, rest },
            Self::Record {
                key,
                element,
                mode,
                partial,
                keys,
            } => Schema::Record {
                key,
                element,
                loose: mode.as_deref() == Some("loose"),
                listed: keys.is_some(),
                required: keys.filter(|_| !partial),
            },
            Self::Enum { values } => Schema::OneOf(values),
            Self::Literal { values } => Schema::OneOf(literals(values)),
            Self::Union {
                options,
                discriminator: None,
                ..
            } => Schema::Union(options),
            Self::Union {
                options,
                discriminator: Some(tag),
                tags,
            } => {
                let mut tagged: Vec<(Value, Option<NodeId>)> = Vec::new();
                for (option, tags) in options.into_iter().zip(tags) {
                    for value in literals(tags) {
                        match tagged.iter_mut().find(|(known, _)| *known == value) {
                            Some(taken) => taken.1 = None,
                            None => tagged.push((value, Some(option))),
                        }
                    }
                }
                Schema::Tagged {
                    tag,
                    options: tagged,
                }
            }
            Self::Intersection { left, right } => Schema::Intersection(left, right),
            Self::Optional { inner } => Schema::Optional(inner),
            Self::Nullable { inner } => Schema::Nullable(inner),
            Self::NonOptional { inner } => Schema::NonOptional(inner),
            Self::Default { inner, default } => Schema::Default(inner, default.value),
            Self::Catch { inner, instead } => Schema::Catch(inner, instead.value),
            Self::Pipe { r#in, out } => Schema::Pipe(r#in, out),
            Self::Transform { rule, given } => Schema::Transform(
                rules::transform(&rule).ok_or_else(|| missing(&rule))?,
                object(given),
            ),
            Self::Lazy { inner } => Schema::Lazy(inner),
            Self::TemplateLiteral { pattern } => Schema::Template(regex(&pattern)?),
        })
    }
}

impl Contract {
    pub fn load(json: &str) -> Loaded<Self> {
        let raw: RawContract = js::parse_json(json).map_err(|error| error.to_string())?;
        let never: Vec<_> = raw
            .nodes
            .iter()
            .map(|node| matches!(node.schema, RawSchema::Never))
            .collect();
        let nodes = raw.nodes.into_iter().map(|node| {
            let checks = node.checks.into_iter().map(|check| {
                Ok(Check {
                    test: check.test.load()?,
                    abort: check.abort,
                    message: check.message,
                })
            });
            Ok(Node {
                schema: node.schema.load(|id| never.get(id) == Some(&true))?,
                optin: node.optin,
                optout: node.optout.is_some(),
                message: node.message,
                checks: checks.collect::<Loaded<_>>()?,
            })
        });
        let procedures = raw.procedures.into_iter().map(|(path, sides)| {
            let output = match sides.output {
                None => Output::Anything,
                Some(RawOutput::Value(node)) => Output::Value(node),
                Some(RawOutput::Events { events }) => Output::Events(events),
            };
            let input = sides.input;
            (path, Procedure { input, output })
        });
        Ok(Self {
            procedures: procedures.collect(),
            shapes: raw.shapes,
            nodes: nodes.collect::<Loaded<_>>()?,
        })
    }

    /// The words an enumeration allows.
    pub fn names(&self, id: NodeId) -> Vec<&str> {
        match &self.node(id).schema {
            Schema::OneOf(values) => values.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        }
    }

    /// What an object says a property is, also of the objects in a list.
    pub fn property_of(&self, id: NodeId, key: &str) -> Option<NodeId> {
        match &self.node(id).schema {
            Schema::Object { shape, .. } => {
                let property = shape.iter().find(|(name, _)| name == key)?;
                Some(property.1)
            }
            Schema::Array(inner) | Schema::Optional(inner) | Schema::Nullable(inner) => {
                self.property_of(*inner, key)
            }
            _ => None,
        }
    }

    /// A schema by its number; a number only the generated file could get wrong accepts nothing.
    pub fn node(&self, id: NodeId) -> &Node {
        static NOTHING: Node = Node {
            schema: Schema::Never,
            optin: None,
            optout: false,
            message: None,
            checks: Vec::new(),
        };
        self.nodes.get(id).unwrap_or(&NOTHING)
    }
}
