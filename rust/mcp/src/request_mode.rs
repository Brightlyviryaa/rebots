//! Requests that say all about themselves, for servers that keep no sessions. Mirrors
//! `packages/adapters/src/mcp/{mcp-request-mode,mcp-request-protocol}.ts`.

use std::time::Duration;

use http::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use rakazo_core::js;
use rmcp::model::ProtocolVersion;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::answer::{Answer, EVENTS, text_of};
use crate::asker::{Asker, with_json};
use crate::events::Events;
use crate::host::Host;
use crate::remote::Asked;

pub const VERSION: &str = "2026-07-28";
const DISCOVER: &str = "server/discover";
const ID: u64 = 1;
/// How long a server may take to say that it understands such requests.
const DISCOVERY: Duration = Duration::from_secs(2);
const MOST_BYTES: usize = 256 * 1024;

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

async fn is_supported(asker: &Asker, host: &Host) -> Option<bool> {
    // Asking must not begin a new sign-in, only use the one there is.
    let mut headers = with_json(asker.headers().await.ok()?);
    for name in ["mcp-session-id", "mcp-name"] {
        headers.remove(name);
    }
    let own = [
        ("mcp-protocol-version", VERSION),
        ("mcp-method", DISCOVER),
        (ACCEPT.as_str(), "application/json, text/event-stream"),
    ];
    for (name, value) in own {
        headers.insert(name, HeaderValue::from_static(value));
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": ID,
        "method": DISCOVER,
        "params": { "_meta": host.about(ProtocolVersion::V_2026_07_28) },
    });
    let asked = Asked::post(asker.endpoint.clone(), headers, js::json_text(&body));
    let answer = asker.fetcher.send(asked).await.ok()?;
    if answer.status.as_u16() != 200 {
        return Some(false);
    }
    Some(is_understood(&reply(answer).await?))
}

/// Asks once whether the server understands such requests. A server that does not say so is
/// asked as before.
pub async fn discover(asker: &Asker, host: &Host, until: Instant, spoken: &str) -> bool {
    let until = until.min(Instant::now() + DISCOVERY);
    let is_single = timeout_at(until, is_supported(asker, host)).await;
    let is_single = is_single.ok().flatten() == Some(true);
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
    let log = &asker.fetcher.network().log;
    log.info("mcp.protocol.mode", &fields);
    is_single
}
