//! What a plugin of the list can do, as its page tells everyone: its skills, and the tools that its
//! servers name without a sign-in. Mirrors `collectPluginActions` in
//! `apps/api/src/integrations/plugin-submissions.ts` and what it reads through
//! `packages/adapters/src/integrations/remote-mcp-details.ts`.

use std::collections::HashSet;
use std::time::Duration;

use bytes::Bytes;
use http::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use rakazo_core::body::full;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::REFUSED;
use rakazo_core::js::{parse_json, trim, trim_end};
use rakazo_core::web::{self, Reading};
use serde_json::{Map, Value, json};
use url::Url;

use super::skills::Skill;
use crate::auth::audit;
use crate::models::outside::header;
use crate::rpc::Call;

const MOST: usize = 100;
const LONGEST_NAME: usize = 120;
const LONGEST_DESCRIPTION: usize = 300;
const LIMIT: Duration = Duration::from_secs(4);
const MOST_WELCOME_BYTES: usize = 64 * 1024;
const MOST_LIST_BYTES: usize = 256 * 1024;
const CARD: &str = "/.well-known/mcp/server-card.json";
const JSON: &str = "application/json";
const EVENTS: &str = "text/event-stream";

/// What it can do, each with a name of its own.
#[derive(Default)]
pub struct Actions {
    all: Vec<Value>,
    names: HashSet<String>,
}

fn cleaned(text: &str, longest: usize) -> String {
    let text = text.replace('\0', "");
    let cut: String = trim(&text).chars().take(longest).collect();
    trim_end(&cut).to_owned()
}

impl Actions {
    pub fn of(skills: &[Skill]) -> Self {
        let mut actions = Self::default();
        for skill in skills {
            actions.add(&skill.name, &skill.description, false);
        }
        actions
    }

    pub fn is_full(&self) -> bool {
        self.all.len() >= MOST
    }

    fn add(&mut self, name: &str, description: &str, read_only: bool) {
        let name = cleaned(name, LONGEST_NAME);
        if name.is_empty() || self.is_full() || !self.names.insert(name.clone()) {
            return;
        }
        let description = cleaned(description, LONGEST_DESCRIPTION);
        let action = json!({ "name": name, "description": description, "readOnly": read_only });
        self.all.push(action);
    }

    /// Adds the tools of a list as a server gives it.
    fn add_tools(&mut self, tools: Option<&Value>) {
        for tool in tools.and_then(Value::as_array).into_iter().flatten() {
            let text = |key| tool.get(key).and_then(Value::as_str).unwrap_or_default();
            let read_only = tool.pointer("/annotations/readOnlyHint") == Some(&Value::Bool(true));
            self.add(text("name"), text("description"), read_only);
        }
    }

    /// Adds the tools that a server names to anyone who asks.
    pub async fn add_server(&mut self, call: &Call, address: &str) -> Result<(), Failure> {
        self.add_tools(lists(call, address).await?.as_ref());
        Ok(())
    }
}

impl From<Actions> for Value {
    fn from(actions: Actions) -> Self {
        Self::Array(actions.all)
    }
}

/// A refused host leaves an entry in the record of security events.
async fn noted<T>(call: &Call, answer: Result<T, Failure>) -> Result<T, Failure> {
    if let Err(failure) = &answer
        && failure.is(REFUSED)
    {
        audit::egress_refused(&call.services, &call.actor, &call.caller, failure).await;
    }
    answer
}

/// Sends one message to a server. `more` is what it wants to be told in every request.
async fn send(
    call: &Call,
    address: &str,
    message: &Value,
    more: &[(&str, String)],
    most_bytes: usize,
) -> Result<Response<Bytes>, Failure> {
    let mut request = Request::new(full(message.to_string()));
    *request.method_mut() = Method::POST;
    let headers = request.headers_mut();
    let accepted = HeaderValue::from_static("application/json, text/event-stream");
    headers.insert(ACCEPT, accepted);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON));
    for (name, value) in more {
        headers.extend([header(name, value)?]);
    }
    let pages = &call.services.outside.pages;
    let answer = web::ask(pages, address, request, LIMIT, most_bytes);
    noted(call, answer.await).await
}

fn text(body: &[u8]) -> String {
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    String::from_utf8_lossy(body).into_owned()
}

/// What a message answers, whether it comes alone or among events.
fn result(answer: &Response<Bytes>) -> Option<Map<String, Value>> {
    let kind = answer.headers().get(CONTENT_TYPE);
    let kind = kind.map(|kind| String::from_utf8_lossy(kind.as_bytes()).to_ascii_lowercase());
    let body = text(answer.body());
    let message = if kind.is_some_and(|kind| kind.contains(EVENTS)) {
        let body = body.replace("\r\n", "\n").replace('\r', "\n");
        let mut events = body.split("\n\n").filter_map(|event| {
            let data = event.split('\n').filter_map(|line| {
                let data = line.strip_prefix("data:")?;
                Some(data.strip_prefix(' ').unwrap_or(data))
            });
            let data = data.collect::<Vec<_>>().join("\n");
            parse_json::<Map<String, Value>>(&data).ok()
        });
        events.find(|message| message.contains_key("result") || message.contains_key("error"))
    } else {
        parse_json(&body).ok()
    };
    match message?.remove("result")? {
        Value::Object(result) => Some(result),
        _ => None,
    }
}

/// The tools on the card that a server shows without being asked anything.
async fn card(call: &Call, address: &str) -> Result<Option<Value>, Failure> {
    let url = Url::parse(address).map_err(|error| Failure::of(&error))?;
    let card = format!("{}{CARD}", url.origin().ascii_serialization());
    let reading = Reading {
        accept: Some(JSON),
        authorization: None,
        limit: LIMIT,
        most_bytes: MOST_LIST_BYTES,
        cut: false,
        hops: 5,
        ports: None,
    };
    let page = web::read(&call.services.outside.pages, &card, &reading).await;
    let mut card: Value = parse_json(&text(&noted(call, page).await?.body))?;
    Ok(card.get_mut("tools").map(Value::take))
}

/// Asks a server that welcomed this one for its tools.
async fn listed(
    call: &Call,
    address: &str,
    more: &[(&str, String)],
) -> Result<Option<Value>, Failure> {
    // One that remembers whom it welcomed answers nothing else before this.
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let ready = send(call, address, &ready, more, MOST_WELCOME_BYTES);
    let label = "send MCP initialized notification";
    call.services.log.best_effort(label, ready).await;
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
    let answer = send(call, address, &list, more, MOST_LIST_BYTES).await?;
    let result = (answer.status() == StatusCode::OK).then(|| result(&answer));
    Ok(result
        .flatten()
        .and_then(|mut result| result.remove("tools")))
}

/// Whether a list names anything that can be shown.
fn is_telling(tools: &Value) -> bool {
    let mut actions = Actions::default();
    actions.add_tools(Some(tools));
    !actions.all.is_empty()
}

/// The first list that names tools, if there is any. Fails for what is no tool server.
async fn lists(call: &Call, address: &str) -> Result<Option<Value>, Failure> {
    let log = &call.services.log;
    let welcome = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "Rakazo", "version": "1" },
        },
    });
    let answer = send(call, address, &welcome, &[], MOST_WELCOME_BYTES).await?;
    if answer.status() != StatusCode::UNAUTHORIZED {
        let welcome = (answer.status() == StatusCode::OK).then(|| result(&answer));
        let welcome = welcome.flatten();
        let welcome = welcome.filter(|it| it.get("serverInfo").is_some_and(Value::is_object));
        let welcome = welcome.ok_or_else(|| Failure::new("This URL is not an MCP server"))?;
        let mut more = Vec::new();
        let sessions = answer.headers().get_all("mcp-session-id").iter();
        let sessions = sessions.map(|id| id.as_bytes().iter().copied().map(char::from).collect());
        let session = sessions.collect::<Vec<String>>().join(", ");
        if !session.is_empty() {
            more.push(("mcp-session-id", session));
        }
        let version = welcome.get("protocolVersion").and_then(Value::as_str);
        let version = version.map(trim).filter(|version| !version.is_empty());
        if let Some(version) = version {
            more.push(("mcp-protocol-version", version.to_owned()));
        }
        let tools = log.best_effort("list public MCP tools", listed(call, address, &more));
        let tools = tools.await.flatten().filter(is_telling);
        if tools.is_some() {
            return Ok(tools);
        }
    }
    let card = log.best_effort("read MCP server card", card(call, address));
    Ok(card.await.flatten())
}
