//! Supermemory, in its cloud or on a server that a member runs. Mirrors
//! `packages/adapters/src/providers/memory/supermemory`.

use futures_util::future::FutureExt;
use http::Method;
use percent_encoding::utf8_percent_encode;
use rakazo_core::failure::Failure;
use rakazo_core::js::{COMPONENT, length, trim};
use serde_json::Value;
use url::Url;
use uuid::Uuid;

use crate::http::{Refusal, Request, ask, bearer, within};
use crate::place::{self, Way};
use crate::{Outside, Prepared, Service, TRUST, Values, Work, is, required, values};

const CLOUD: &str = "https://api.supermemory.ai";
const LIMIT: u64 = 15;
const FORBIDDEN: &str =
    "Supermemory needs an owner or admin API key to delete memory from cleared conversations.";

pub struct Supermemory;

struct Connection<'a> {
    outside: &'a Outside,
    way: Way,
    /// Without a slash at its end.
    start: String,
    key: &'a str,
}

impl Connection<'_> {
    async fn ask(&self, method: Method, path: &str) -> Result<Value, Refusal> {
        let request = Request {
            method,
            url: format!("{}{path}", self.start),
            headers: bearer(self.key).map_err(Refusal::Lost)?,
            body: None,
            reads: None,
        };
        ask(self.outside, self.way, request, within(LIMIT)).await
    }
}

fn unreachable(refusal: &Refusal) -> Failure {
    Failure::new(format!("Supermemory is unreachable: {}", refusal.said()))
}

/// The cloud where the settings say so, or else the address of a member's own server.
fn address(settings: &Values, outside: &Outside) -> Result<Option<String>, Failure> {
    if is(settings, "mode", "cloud") {
        return Ok(None);
    }
    let address = required(settings, "baseUrl")?;
    let origin = Url::parse(address).map(|url| url.origin().ascii_serialization());
    if origin.is_ok_and(|origin| origin == CLOUD) {
        let message = "Local mode cannot use the Supermemory Cloud URL.";
        return Err(Failure::new(message));
    }
    place::check(address, &outside.network)?;
    Ok(Some(address.to_owned()))
}

async fn prepare(
    settings: &Values,
    credentials: &Values,
    outside: &Outside,
) -> Result<Prepared, Failure> {
    place::is_own(settings, None)?;
    let key = required(credentials, "apiKey")?;
    if length(key) < 8 {
        return Err(Failure::new("apiKey must contain at least 8 characters"));
    }
    let own = address(settings, outside)?;
    let way = match &own {
        Some(address) => place::way(address, &outside.network, None).await?,
        None => Way::Plain,
    };
    let address = own.as_deref().unwrap_or(CLOUD);
    let connection = Connection {
        outside,
        way,
        start: place::base(address)?.as_str().trim_end_matches('/').into(),
        key,
    };
    let listed = connection.ask(Method::GET, "/namespaces?limit=1").await;
    listed.map_err(|refusal| match refusal {
        Refusal::Status(status) => {
            Failure::new(format!("Supermemory rejected the connection: {status}"))
        }
        Refusal::Lost(_) => unreachable(&refusal),
    })?;
    // Clearing a conversation deletes its memory, which not every key may do. A name that nobody
    // has shows it without touching anything.
    let probe = format!("rakazo:delete-probe:{}", Uuid::new_v4());
    let path = format!("/ns/{}", utf8_percent_encode(&probe, COMPONENT));
    match connection.ask(Method::DELETE, &path).await {
        Ok(_) | Err(Refusal::Status(404)) => {}
        Err(Refusal::Status(403)) => return Err(Failure::new(FORBIDDEN)),
        Err(Refusal::Status(status)) => {
            let message = format!("Supermemory container delete failed: {status}");
            return Err(Failure::new(message));
        }
        Err(refusal) => return Err(unreachable(&refusal)),
    }
    let mode = if own.is_some() { "local" } else { "cloud" };
    let trust = own.as_ref().and_then(|_| place::saved(way));
    Ok(Prepared {
        settings: values([
            ("mode", Some(mode)),
            ("baseUrl", Some(address)),
            (TRUST, trust),
        ]),
        credentials: values([("apiKey", Some(key))]),
    })
}

impl Service for Supermemory {
    fn label(&self, settings: &Values) -> String {
        match is(settings, "mode", "cloud") {
            true => "Supermemory Cloud".into(),
            false => place::own_label(settings),
        }
    }

    fn target(&self, settings: &Values) -> Result<String, Failure> {
        Ok(place::target(settings, None))
    }

    fn needs_operator(&self, settings: &Values) -> bool {
        is(settings, "mode", "local") && !place::is_public(settings)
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

    fn unnamed(&self, text: &str) -> Option<Values> {
        (!trim(text).is_empty()).then(|| values([("apiKey", Some(text))]))
    }
}
