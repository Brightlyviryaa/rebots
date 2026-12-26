//! Honcho, in its cloud or on a server that a member runs. Mirrors
//! `packages/adapters/src/providers/memory/honcho`.

use futures_util::future::FutureExt;
use http::Method;
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, length};
use serde_json::json;

use crate::http::{Refusal, Request, ask, bearer, within};
use crate::place::{self, Way};
use crate::{Outside, Prepared, Service, TRUST, Values, Work, is, trimmed, values};

const CLOUD: &str = "https://api.honcho.dev";
const LIMIT: u64 = 15;
const LEVELS: [&str; 5] = ["minimal", "low", "medium", "high", "max"];
const USUAL_LEVEL: &str = "low";
const SHARED_PEER: &str = "rakazo-shared";
const BOT_PEER: &str = "bot-";

pub struct Honcho;

/// The id of a workspace or a peer, empty where none is given.
fn resource<'a>(settings: &'a Values, name: &str) -> Result<&'a str, Failure> {
    let id = trimmed(settings, name);
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    if id.len() <= 512 && id.bytes().all(fits) {
        return Ok(id);
    }
    let message = format!("{name} may contain only letters, digits, '_' and '-'");
    Err(Failure::new(message))
}

async fn prepare(
    settings: &Values,
    credentials: &Values,
    outside: &Outside,
) -> Result<Prepared, Failure> {
    let network = &outside.network;
    let own = match place::is_own(settings, Some("cloud"))? {
        true => Some(place::own(settings, CLOUD, "Honcho", network)?),
        false => None,
    };
    let key = trimmed(credentials, "apiKey");
    if !(8..=4_096).contains(&length(key)) {
        return Err(Failure::new("apiKey must contain 8–4096 characters"));
    }
    let level = match trimmed(settings, "reasoningLevel") {
        "" => USUAL_LEVEL,
        level => level,
    };
    if !LEVELS.contains(&level) {
        let message = format!("reasoningLevel must be one of {}", LEVELS.join(", "));
        return Err(Failure::new(message));
    }
    let workspace = resource(settings, "workspaceId")?;
    let peer = resource(settings, "userPeerId")?;
    // Rakazo writes to its own peers, so none of them can be one that is only read.
    if peer == SHARED_PEER || peer.starts_with(BOT_PEER) {
        let message = "userPeerId uses a peer ID reserved for Rakazo";
        return Err(Failure::new(message));
    }
    if !peer.is_empty() && workspace.is_empty() {
        let message = "userPeerId requires the workspace that holds that peer";
        return Err(Failure::new(message));
    }
    let way = match &own {
        Some(address) => place::way(address, network, None).await?,
        None => Way::Plain,
    };
    // Without a workspace each Space makes its own, which only an admin's key may do. Listing them
    // shows that without making any.
    let (path, body) = match workspace {
        "" => ("list?size=1", json!({})),
        id => ("", json!({ "id": id })),
    };
    let start = own.as_deref().unwrap_or(CLOUD).trim_end_matches('/');
    let slash = if path.is_empty() { "" } else { "/" };
    let asked = async {
        let request = Request {
            method: Method::POST,
            url: format!("{start}/v3/workspaces{slash}{path}"),
            headers: bearer(key).map_err(Refusal::Lost)?,
            body: Some(body),
            reads: None,
        };
        ask(outside, way, request, within(LIMIT)).await
    };
    asked.await.map_err(|refusal| {
        let mut message = match refusal {
            Refusal::Status(status) => format!("Honcho request failed: {status}"),
            Refusal::Lost(_) => "Honcho is unreachable or the request timed out.".into(),
        };
        if workspace.is_empty() {
            message.push_str(". A key scoped to one workspace needs that workspace entered.");
        }
        Failure::new(message)
    })?;
    let given = |id: &'_ str| (!id.is_empty()).then_some(id.to_owned());
    let (workspace, peer) = (given(workspace), given(peer));
    Ok(Prepared {
        settings: values([
            ("mode", own.as_ref().map(|_| "local")),
            ("baseUrl", own.as_deref()),
            (TRUST, own.as_ref().and_then(|_| place::saved(way))),
            ("reasoningLevel", Some(level)),
            ("workspaceId", workspace.as_deref()),
            ("userPeerId", peer.as_deref()),
        ]),
        credentials: values([("apiKey", Some(key))]),
    })
}

impl Service for Honcho {
    fn label(&self, settings: &Values) -> String {
        let workspace = settings.get("workspaceId").filter(|id| !id.is_empty());
        if is(settings, "mode", "local") {
            let parts = std::iter::once(place::own_label(settings)).chain(workspace.cloned());
            return parts.collect::<Vec<_>>().join(", ");
        }
        match workspace {
            Some(id) => format!("Honcho Cloud ({id})"),
            None => "Honcho Cloud".into(),
        }
    }

    fn target(&self, settings: &Values) -> Result<String, Failure> {
        let place = place::target(settings, Some("cloud"));
        let workspace = trimmed(settings, "workspaceId");
        let peer = trimmed(settings, "userPeerId");
        Ok(json_text(&[place.as_str(), workspace, peer]))
    }

    fn needs_operator(&self, settings: &Values) -> bool {
        place::needs_leave(settings)
    }

    fn classify<'a>(&'a self, settings: Values, outside: &'a Outside) -> Work<'a, Values> {
        place::classified(settings, &outside.network).boxed()
    }

    fn prepare<'a>(
        &'a self,
        settings: &'a Values,
        credentials: &'a Values,
        outside: &'a Outside,
    ) -> Work<'a, Prepared> {
        prepare(settings, credentials, outside).boxed()
    }
}
