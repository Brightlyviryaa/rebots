//! Caura, on a server that a member runs. Mirrors
//! `packages/adapters/src/providers/memory/caura/caura-memory.ts`.

use futures_util::future::FutureExt;
use http::Method;
use rakazo_core::failure::Failure;
use rakazo_core::js::length;
use serde_json::{Value, json};

use crate::http::{Refusal, Request, ask, keyed, within};
use crate::{Outside, Prepared, Service, TRUST, Values, Work, place, trimmed, values};

/// For the look-up and the request together.
const LIMIT: u64 = 10;

pub struct Caura;

/// Whether an answer lists what was found.
fn is_found(answer: &Value) -> bool {
    let is_item = |item: &Value| {
        let texts = ["agent_id", "visibility", "id", "content"];
        let is_scored = match item.get("score") {
            None | Some(Value::Null) => true,
            Some(score) => score.is_number(),
        };
        is_scored
            && texts
                .iter()
                .all(|name| item.get(name).is_some_and(Value::is_string))
    };
    let items = answer.get("items").and_then(Value::as_array);
    items.is_some_and(|items| items.iter().all(is_item))
}

async fn prepare(
    settings: &Values,
    credentials: &Values,
    outside: &Outside,
) -> Result<Prepared, Failure> {
    let start = place::start(settings);
    if start.is_empty() {
        return Err(Failure::new("Caura base URL is required."));
    }
    let network = &outside.network;
    place::check(start, network)?;
    let key = trimmed(credentials, "apiKey");
    if !(8..=4_096).contains(&length(key)) || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Failure::new("Invalid Caura API key."));
    }
    let until = within(LIMIT);
    let way = place::way(start, network, Some(until)).await?;
    let request = Request {
        method: Method::POST,
        url: format!("{start}/api/v1/search"),
        headers: keyed("x-api-key", key)?,
        body: Some(json!({
            "query": "connection check",
            "filter_agent_id": "rakazo-probe",
            "top_k": 1,
        })),
        reads: Some("Caura"),
    };
    let found = ask(outside, way, request, until).await;
    let found = found.map_err(|refusal| {
        Failure::new(match refusal {
            Refusal::Status(status) => format!("Caura request failed: {status}"),
            Refusal::Lost(_) => "Caura did not return a readable response.".into(),
        })
    })?;
    if !is_found(&found) {
        return Err(Failure::new("Invalid Caura search response."));
    }
    Ok(Prepared {
        settings: values([("baseUrl", Some(start)), (TRUST, place::saved(way))]),
        credentials: values([("apiKey", Some(key))]),
    })
}

/// It has no cloud, so what was made for servers of one's own always holds.
async fn classify(mut settings: Values, outside: &Outside) -> Result<Values, Failure> {
    settings.insert("mode".into(), "local".into());
    let mut settings = place::classified(settings, &outside.network).await?;
    settings.shift_remove("mode");
    Ok(settings)
}

impl Service for Caura {
    fn label(&self, settings: &Values) -> String {
        format!("Caura ({})", place::shown(settings))
    }

    fn target(&self, settings: &Values) -> Result<String, Failure> {
        Ok(place::start(settings).into())
    }

    fn needs_operator(&self, settings: &Values) -> bool {
        !place::is_public(settings)
    }

    fn classify<'a>(&'a self, settings: Values, outside: &'a Outside) -> Work<'a, Values> {
        classify(settings, outside).boxed()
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
