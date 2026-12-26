//! The settings of a source: how to sign in to it, what to send with each request and what it can
//! do. Mirrors `packages/adapters/src/integrations/connector-http.ts` and the schemas of
//! `installed-connectors.ts` and `graphql-connectors.ts` beside it.

use rakazo_core::failure::Failure;
use rakazo_core::patterns::Pattern;
use serde_json::{Map, Value, json};
use url::Url;

use super::checks::{Checks, Rule};
use crate::failure::setup;

type Fields = Map<String, Value>;

fn is_header_name(name: &str) -> bool {
    let is_sign = |byte: u8| b"!#$%&'*+.^_`|~-".contains(&byte);
    let mut bytes = name.bytes();
    !name.is_empty() && bytes.all(|byte| byte.is_ascii_alphanumeric() || is_sign(byte))
}

fn is_header_value(value: &str) -> bool {
    let fits = |letter: char| matches!(letter, '\t' | ' '..='~' | '\u{80}'..='\u{ff}');
    value.chars().all(fits)
}

static SENSITIVE: Pattern = Pattern::new("(authorization|cookie|api[-_]?key|token|secret)", "i");
static IN_QUERY: Pattern = Pattern::new("(auth|credential|key|password|secret|token)", "i");

pub fn is_sensitive_header(name: &str) -> bool {
    SENSITIVE.is_in(name)
}

pub fn is_transport_header(name: &str) -> bool {
    let known = [
        "connection",
        "content-length",
        "host",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ];
    known.iter().any(|known| name.eq_ignore_ascii_case(known))
}

const HEADER_NAME: [Rule; 4] = [
    Rule::Least(1),
    Rule::Most(120),
    Rule::Shape(
        is_header_name,
        "/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/",
        Some("Invalid HTTP header name"),
    ),
    Rule::Never(
        is_transport_header,
        "Transport-level headers cannot be customized",
    ),
];
/// One that a model fills in.
const MODEL_HEADER: [Rule; 5] = [
    HEADER_NAME[0],
    HEADER_NAME[1],
    HEADER_NAME[2],
    HEADER_NAME[3],
    Rule::Never(
        is_sensitive_header,
        "Sensitive headers cannot be model-controlled",
    ),
];
const HEADER_VALUE: [Rule; 2] = [
    Rule::Most(2_048),
    Rule::Shape(
        is_header_value,
        r"/^[\t\x20-\x7E\x80-\xFF]*$/",
        Some("Invalid HTTP header value"),
    ),
];
const PARAMETER: [Rule; 2] = [Rule::Least(1), Rule::Most(120)];
const NAME: [Rule; 2] = [Rule::Least(1), Rule::Most(160)];

/// The ways to sign in that a source can have.
#[derive(Clone, Copy, PartialEq)]
pub enum Ways {
    /// Those of a tool server.
    Headers,
    /// Also as a part of the address.
    Any,
}

/// How to sign in: `none`, `bearer`, `header` or `query`, the last two under a name.
#[derive(Clone)]
pub struct Auth(Fields);

impl Auth {
    pub fn read(value: Option<&Value>) -> Result<Self, Failure> {
        let mut checks = Checks::default();
        let read = auth(&mut checks, value, Ways::Any);
        checks.finish(read)
    }

    fn kind(&self) -> &str {
        self.0.get("type").and_then(Value::as_str).unwrap_or("none")
    }

    fn name(&self) -> Option<&str> {
        self.0.get("name").and_then(Value::as_str)
    }

    /// Refuses a credential that is missing, or that a header cannot carry.
    pub fn check(&self, credential: Option<&str>) -> Result<(), Failure> {
        if self.kind() == "none" {
            return Ok(());
        }
        let credential = credential.ok_or_else(|| setup("This connector requires a credential"))?;
        if self.kind() != "query" && !is_header_value(credential) {
            let message = "The credential contains characters a header cannot carry";
            return Err(setup(message));
        }
        Ok(())
    }

    /// Puts the credential where it belongs: into the address, or into the header given back.
    pub fn apply(
        &self,
        url: &mut Url,
        credential: Option<&str>,
    ) -> Result<Option<(String, String)>, Failure> {
        let Some(credential) = credential else {
            return Ok(None);
        };
        let name = || {
            let place = if self.kind() == "query" {
                "query"
            } else {
                "header"
            };
            let message = format!("Authentication {place} name is required");
            self.name().map(str::to_owned).ok_or_else(|| setup(message))
        };
        Ok(match self.kind() {
            "bearer" => Some(("authorization".into(), format!("Bearer {credential}"))),
            "header" => Some((name()?, credential.to_owned())),
            "query" => {
                set_query(url, &name()?, credential);
                None
            }
            _ => None,
        })
    }
}

/// `URLSearchParams.set`: in the place of the first one of this name, and of no other.
pub fn set_query(url: &mut Url, name: &str, value: &str) {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut is_set = false;
    for (known, old) in url.query_pairs() {
        if known != name {
            pairs.push((known.into_owned(), old.into_owned()));
        } else if !is_set {
            is_set = true;
            pairs.push((name.into(), value.into()));
        }
    }
    if !is_set {
        pairs.push((name.into(), value.into()));
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
}

fn auth(checks: &mut Checks, value: Option<&Value>, ways: Ways) -> Option<Auth> {
    let Some(value) = value else {
        return Some(Auth(Fields::from_iter([("type".into(), "none".into())])));
    };
    let given = checks.object(Some(value))?;
    let known = ["none", "bearer", "header", "query"];
    let known = match ways {
        Ways::Any => &known[..],
        Ways::Headers => &known[..3],
    };
    let mut read = Fields::new();
    let kind = match given.get("type") {
        None => Some("none".into()),
        kind => checks.at("type", |checks| checks.one_of(kind, known)),
    };
    read.extend(kind.map(|kind| ("type".into(), kind)));
    if let Some(name) = given.get("name") {
        let name = checks.at("name", |checks| checks.text(Some(name), &HEADER_NAME));
        read.extend(name.map(|name| ("name".into(), name)));
    }
    Some(Auth(read))
}

/// The headers that go with each request, which must hold no credential.
fn headers(checks: &mut Checks, value: Option<&Value>) -> Option<Fields> {
    let Some(value) = value else {
        return Some(Fields::new());
    };
    let look = |checks: &mut Checks, value: &Value| checks.text(Some(value), &HEADER_VALUE);
    checks.record(Some(value), &HEADER_NAME, look, |checks, all| {
        for name in all.keys().filter(|name| is_sensitive_header(name)) {
            checks.say(&format!(
                "Sensitive header {name} must use the encrypted credential field"
            ));
        }
    })
}

pub fn read_headers(value: Option<&Value>) -> Result<Fields, Failure> {
    let mut checks = Checks::default();
    let read = headers(&mut checks, value);
    checks.finish(read)
}

/// What is known about a source, as it is kept.
pub struct Config {
    pub auth: Auth,
    pub headers: Fields,
    pub all: Fields,
}

fn config(first: Option<(&str, Value)>, auth: Auth, headers: Fields) -> Config {
    let first = first.map(|(name, value)| (name.to_owned(), value));
    let own = [
        ("auth".to_owned(), auth.0.clone().into()),
        ("headers".to_owned(), headers.clone().into()),
    ];
    Config {
        all: first.into_iter().chain(own).collect(),
        auth,
        headers,
    }
}

/// The settings of a tool server.
pub fn of_server(
    preset: &str,
    auth_given: Option<&Value>,
    headers_given: Option<&Value>,
) -> Result<Config, Failure> {
    let mut checks = Checks::default();
    let way = checks.at("auth", |checks| auth(checks, auth_given, Ways::Headers));
    let sent = checks.at("headers", |checks| headers(checks, headers_given));
    let read = way.zip(sent);
    let read = read.map(|(auth, headers)| config(Some(("preset", preset.into())), auth, headers));
    checks.finish(read)
}

/// The kinds of API whose operations become tools.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Rest,
    Graphql,
}

/// The settings of an API with what it can do.
pub fn of_api(
    kind: Kind,
    auth: Auth,
    headers: Fields,
    operations: Option<&Value>,
) -> Result<Config, Failure> {
    let mut checks = Checks::default();
    let read = checks.at("operations", |checks| {
        checks.list(
            operations,
            &[Rule::Least(1), Rule::Most(100)],
            |checks, value| match kind {
                Kind::Rest => rest_operation(checks, value),
                Kind::Graphql => graphql_operation(checks, value),
            },
        )
    });
    let operations = checks.finish(read)?;
    let mut config = config(None, auth, headers);
    config.all.insert("operations".into(), operations);
    Ok(config)
}

/// One field of an operation, where it is given or something stands in for it.
struct Reader<'a> {
    given: &'a Fields,
    read: Fields,
}

impl Reader<'_> {
    fn needed(
        &mut self,
        checks: &mut Checks,
        name: &str,
        look: impl FnOnce(&mut Checks, Option<&Value>) -> Option<Value>,
    ) {
        let value = self.given.get(name);
        let read = checks.at(name, |checks| look(checks, value));
        self.read.extend(read.map(|value| (name.to_owned(), value)));
    }

    fn or(
        &mut self,
        checks: &mut Checks,
        name: &str,
        usual: Option<Value>,
        look: impl FnOnce(&mut Checks, Option<&Value>) -> Option<Value>,
    ) {
        if self.given.contains_key(name) {
            return self.needed(checks, name, look);
        }
        self.read
            .extend(usual.map(|usual| (name.to_owned(), usual)));
    }
}

fn texts(rules: &'static [Rule]) -> impl Fn(&mut Checks, Option<&Value>) -> Option<Value> {
    move |checks, value| checks.list(value, &[], |checks, value| checks.text(Some(value), rules))
}

fn text(rules: &'static [Rule]) -> impl Fn(&mut Checks, Option<&Value>) -> Option<Value> {
    move |checks, value| checks.text(value, rules)
}

fn one_of(known: &'static [&str]) -> impl Fn(&mut Checks, Option<&Value>) -> Option<Value> {
    move |checks, value| checks.one_of(value, known)
}

/// What a tool is given, which can be any JSON schema.
fn anything(checks: &mut Checks, value: Option<&Value>) -> Option<Value> {
    let read = checks.record(value, &[], |_, value| Some(value.clone()), |_, _| ());
    read.map(Value::from)
}

fn of_nothing() -> Option<Value> {
    Some(json!({ "type": "object", "properties": {} }))
}

fn is_media_type(text: &str) -> bool {
    let kind = text.strip_prefix("application/");
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte);
    kind.is_some_and(|kind| !kind.is_empty() && kind.bytes().all(fits))
}

const MEDIA_TYPE: [Rule; 2] = [
    Rule::Shape(is_media_type, r"/^application\/[\w.+-]+$/", None),
    Rule::Most(120),
];

fn rest_operation(checks: &mut Checks, value: &Value) -> Option<Value> {
    let mut fields = Reader {
        given: checks.object(Some(value))?,
        read: Fields::new(),
    };
    let none = || Some(json!([]));
    let methods = &["GET", "POST", "PUT", "PATCH", "DELETE"];
    fields.needed(checks, "id", text(&NAME));
    fields.or(checks, "name", None, text(&NAME));
    fields.or(checks, "description", None, text(&[Rule::Most(2_000)]));
    fields.needed(checks, "method", one_of(methods));
    fields.needed(
        checks,
        "path",
        text(&[Rule::Starts("/"), Rule::Most(2_048)]),
    );
    fields.or(checks, "inputSchema", of_nothing(), anything);
    fields.or(checks, "readOnly", Some(false.into()), Checks::flag);
    fields.or(checks, "queryParameters", none(), texts(&PARAMETER));
    fields.or(checks, "formObjectQueryParameters", None, texts(&PARAMETER));
    fields.or(
        checks,
        "commaSeparatedQueryParameters",
        None,
        texts(&PARAMETER),
    );
    fields.or(checks, "headerParameters", none(), texts(&MODEL_HEADER));
    fields.or(checks, "bodyMediaType", None, text(&MEDIA_TYPE));
    Some(fields.read.into())
}

fn graphql_operation(checks: &mut Checks, value: &Value) -> Option<Value> {
    let mut fields = Reader {
        given: checks.object(Some(value))?,
        read: Fields::new(),
    };
    let types = |checks: &mut Checks, value: Option<&Value>| {
        let rules = &[Rule::Least(1), Rule::Most(200)];
        let look = |checks: &mut Checks, value: &Value| checks.text(Some(value), rules);
        let read = checks.record(value, &[], look, |_, _| ());
        read.map(Value::from)
    };
    fields.needed(checks, "id", text(&NAME));
    fields.or(checks, "name", None, text(&NAME));
    fields.or(checks, "description", None, text(&[Rule::Most(2_000)]));
    fields.needed(checks, "operationType", one_of(&["query", "mutation"]));
    fields.needed(checks, "fieldName", text(&NAME));
    fields.or(checks, "variableTypes", Some(json!({})), types);
    fields.or(checks, "inputSchema", of_nothing(), anything);
    fields.or(checks, "readOnly", Some(false.into()), Checks::flag);
    fields.or(
        checks,
        "selection",
        Some("".into()),
        text(&[Rule::Most(8_000)]),
    );
    Some(fields.read.into())
}

/// The first part of an address's query that looks like a credential.
pub fn sensitive_query(url: &Url) -> Option<String> {
    let mut names = url.query_pairs().map(|(name, _)| name);
    let found = names.find(|name| IN_QUERY.is_in(name));
    found.map(std::borrow::Cow::into_owned)
}

/// Reads an address that must hold no credential.
pub fn address(value: &str) -> Result<Url, Failure> {
    let url = Url::parse(value).map_err(|_| setup("Connector URL is invalid"))?;
    match sensitive_query(&url) {
        Some(name) => Err(setup(format!(
            "Connector URL must put {name} in the encrypted credential field"
        ))),
        None => Ok(url),
    }
}
