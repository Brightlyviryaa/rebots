//! Requests that say all about themselves, for servers that keep no sessions. Mirrors
//! `packages/adapters/src/mcp/{mcp-request-mode,mcp-request-protocol}.ts`.

use std::sync::Arc;
use std::time::Duration;

use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use rakazo_core::js;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};

use crate::answer::{Answer, EVENTS, text_of};
use crate::events::Events;
use crate::remote::{Asked, header_value};
use crate::wire::Wire;

pub const VERSION: &str = "2026-07-28";
const ID: u64 = 1;
/// How long a server may take to say that it understands such requests.
const DISCOVERY: Duration = Duration::from_secs(2);
const MOST_BYTES: usize = 256 * 1024;
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";

/// Who asks, and what they can do for the server.
#[derive(Clone)]
pub struct Decoration {
    info: Value,
    capabilities: Value,
    asks: bool,
}

impl Decoration {
    /// `asks` says that the server may ask the person something.
    pub fn new(name: &str, asks: bool) -> Self {
        Self {
            info: json!({ "name": name, "version": "0.1.0" }),
            capabilities: match asks {
                true => json!({ "elicitation": { "form": {} } }),
                false => json!({}),
            },
            asks,
        }
    }

    pub fn asks(&self) -> bool {
        self.asks
    }

    pub fn info(&self) -> &Value {
        &self.info
    }

    pub fn capabilities(&self) -> &Value {
        &self.capabilities
    }

    /// What a request for tools says of itself where the server keeps a session.
    pub fn about_asking(&self) -> Option<Value> {
        self.asks
            .then(|| json!({ CAPABILITIES: self.capabilities }))
    }

    fn params(&self, method: &str, params: Option<&Value>, headers: &mut HeaderMap) -> Value {
        for name in ["mcp-session-id", "mcp-name"] {
            headers.remove(name);
        }
        headers.insert("mcp-protocol-version", HeaderValue::from_static(VERSION));
        if let Ok(method) = HeaderValue::from_str(method) {
            headers.insert("mcp-method", method);
        }
        let params = params.and_then(Value::as_object);
        let mut params = params.cloned().unwrap_or_default();
        let about = params.get("_meta").and_then(Value::as_object);
        let mut about: Map<String, Value> = about.cloned().unwrap_or_default();
        about.insert(CAPABILITIES.into(), self.capabilities.clone());
        about.insert(
            "io.modelcontextprotocol/protocolVersion".into(),
            VERSION.into(),
        );
        about.insert(
            "io.modelcontextprotocol/clientInfo".into(),
            self.info.clone(),
        );
        params.insert("_meta".into(), about.into());
        params.into()
    }

    /// Makes a request for tools complete in itself. Other messages stay as they are.
    pub fn apply(&self, message: &Value, headers: &mut HeaderMap) -> Option<Value> {
        const LIST: &str = "tools/list";
        let mut whole = message.as_object().cloned()?;
        whole.get("method").filter(|method| *method == LIST)?;
        let params = self.params(LIST, whole.get("params"), headers);
        whole.insert("params".into(), params);
        Some(whole.into())
    }
}

/// The answer to the one request, whether it comes alone or among events.
async fn reply(mut answer: Answer) -> Option<Value> {
    let kind = answer.header(CONTENT_TYPE).unwrap_or_default();
    if !kind.to_ascii_lowercase().starts_with(EVENTS) {
        let body = answer.body.look(MOST_BYTES).await?;
        return js::parse_json(&text_of(&body)).ok();
    }
    let mut events = Events::new(answer.body);
    let mut size = 0;
    while let Some(event) = events.next().await.ok()? {
        size += event.data.len();
        if size > MOST_BYTES {
            return None;
        }
        if event.data.is_empty() {
            continue;
        }
        let value: Value = js::parse_json(&event.data).ok()?;
        if is_reply(&value) {
            return Some(value);
        }
    }
    None
}

fn is_reply(value: &Value) -> bool {
    value.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
        && value.get("method").is_none()
        && value.get("id").and_then(Value::as_f64) == Some(ID as f64)
}

fn is_understood(value: &Value) -> bool {
    let versions = value.pointer("/result/supportedVersions");
    let versions = versions.and_then(Value::as_array);
    is_reply(value)
        && value.get("error").is_none()
        && versions.is_some_and(|versions| {
            versions.iter().all(Value::is_string) && versions.iter().any(|it| it == VERSION)
        })
}

async fn is_supported(wire: &Wire) -> Option<bool> {
    // Asking must not begin a new sign-in, only use the one there is.
    let token = match &wire.sign_in {
        Some(sign_in) => sign_in.token().await.ok()?,
        None => None,
    };
    let mut headers: HeaderMap = wire.fetcher.given().iter().cloned().collect();
    let params = wire
        .decoration
        .params("server/discover", None, &mut headers);
    if let Some(token) = token.filter(|_| !headers.contains_key(AUTHORIZATION)) {
        let bearer = header_value(&format!("Bearer {}", token.reveal())).ok()?;
        headers.insert(AUTHORIZATION, bearer);
    }
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let both = HeaderValue::from_static("application/json, text/event-stream");
    headers.insert(ACCEPT, both);
    let body = json!({
        "jsonrpc": "2.0",
        "id": ID,
        "method": "server/discover",
        "params": params,
    });
    let asked = Asked::post(wire.endpoint().clone(), headers, js::json_text(&body));
    let answer = wire.fetcher.send(asked).await.ok()?;
    if answer.status.as_u16() != 200 {
        return Some(false);
    }
    Some(is_understood(&reply(answer).await?))
}

/// Asks once whether the server understands such requests. A server that does not say so is
/// asked as before.
pub(crate) async fn discover(wire: &Arc<Wire>, until: Instant, spoken: &str) {
    let until = until.min(Instant::now() + DISCOVERY);
    let is_single = timeout_at(until, is_supported(wire)).await;
    let is_single = is_single.ok().flatten() == Some(true);
    wire.state().is_single = is_single;
    let (mode, version) = match is_single {
        true => ("request", VERSION),
        false => ("negotiated", spoken),
    };
    // The line names neither the person nor the server.
    let fields = [
        ("user.id", Value::Null),
        ("mode", mode.into()),
        ("protocolVersion", version.into()),
    ];
    wire.fetcher
        .network()
        .log
        .info("mcp.protocol.mode", &fields);
}
