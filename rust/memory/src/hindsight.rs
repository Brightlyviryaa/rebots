//! Hindsight, in its cloud or on a server that a member runs. Mirrors
//! `packages/adapters/src/providers/memory/hindsight`.

use futures_util::future::{FutureExt, join_all};
use http::Method;
use percent_encoding::utf8_percent_encode;
use rakazo_core::failure::Failure;
use rakazo_core::js::{COMPONENT, is_space, json_text, length};
use serde_json::json;

use crate::form::items;
use crate::http::{Refusal, Request, ask, bearer, within};
use crate::place::{self, Way};
use crate::{Outside, Prepared, Service, TRUST, Values, Work, is, trimmed, values};

const CLOUD: &str = "https://api.hindsight.vectorize.io";
/// For the look-up and all requests together.
const LIMIT: u64 = 10;
const MOST_BANKS: usize = 10;
const RESERVED: &str = "rakazo-";
const USUAL_BUDGET: &str = "mid";

pub struct Hindsight;

/// The banks of other apps that a member wants read.
fn banks(settings: &Values) -> Result<Vec<&str>, Failure> {
    let given = settings.get("recallBanks").map(String::as_str);
    let mut banks: Vec<&str> = Vec::new();
    for bank in items(given.unwrap_or_default()) {
        if !banks.contains(&bank) {
            banks.push(bank);
        }
    }
    let is_wrong = |letter: char| is_space(letter) || "/?#%\\".contains(letter);
    let refused = if banks
        .iter()
        .any(|bank| length(bank) > 256 || bank.contains(is_wrong))
    {
        "recallBanks may not contain spaces, /, ?, #, % or \\"
    } else if banks.iter().any(|bank| matches!(*bank, "." | "..")) {
        "recallBanks may not include . or .."
    } else if banks.iter().any(|bank| {
        let start = bank.get(..RESERVED.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(RESERVED))
    }) {
        // A bot's own are read anyway, and those of another Space must not be.
        "Bank names starting with rakazo- are reserved."
    } else if banks.len() > MOST_BANKS {
        "recallBanks may list at most 10 banks"
    } else {
        return Ok(banks);
    };
    Err(Failure::new(refused))
}

fn said(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Status(status) => format!("Hindsight request failed: {status}"),
        Refusal::Lost(_) => "Hindsight is unreachable or the request timed out.".into(),
    }
}

async fn prepare(
    settings: &Values,
    credentials: &Values,
    outside: &Outside,
) -> Result<Prepared, Failure> {
    let network = &outside.network;
    let own = match place::is_own(settings, Some("cloud"))? {
        true => Some(place::own(settings, CLOUD, "Hindsight", network)?),
        false => None,
    };
    let key = trimmed(credentials, "apiKey");
    let fits = (8..=4_096).contains(&length(key));
    match &own {
        None if !fits => return Err(Failure::new("apiKey must contain 8–4096 characters")),
        // A server of one's own needs no key.
        Some(_) if !fits && !key.is_empty() => {
            let message = "apiKey must be empty or contain 8–4096 characters";
            return Err(Failure::new(message));
        }
        _ => {}
    }
    let text = |name: &str| settings.get(name).map(String::as_str);
    let budget = text("recallBudget").unwrap_or(USUAL_BUDGET);
    if !["low", USUAL_BUDGET, "high"].contains(&budget) {
        return Err(Failure::new("recallBudget must be low, mid or high"));
    }
    if !matches!(text("recallFacts"), None | Some("true" | "false")) {
        return Err(Failure::new("recallFacts must be true or false"));
    }
    let banks = banks(settings)?;
    let until = within(LIMIT);
    let way = match &own {
        Some(address) => place::way(address, network, Some(until)).await?,
        None => Way::Plain,
    };
    let start = own.as_deref().unwrap_or(CLOUD).trim_end_matches('/');
    let get = |path: String| {
        let request = bearer(key).map(|headers| Request {
            method: Method::GET,
            url: format!("{start}/v1/default/banks{path}"),
            headers,
            body: None,
            reads: None,
        });
        async move {
            match request {
                Ok(request) => ask(outside, way, request, until).await,
                Err(failure) => Err(Refusal::Lost(failure)),
            }
        }
    };
    let listed = get("?limit=1".into()).await;
    listed.map_err(|refusal| Failure::new(said(&refusal)))?;
    // Bots make their own banks, but one of another app has to be there.
    let encoded = |bank: &&str| format!("/{}/config", utf8_percent_encode(bank, COMPONENT));
    let found = join_all(banks.iter().map(|bank| get(encoded(bank)))).await;
    for (bank, found) in banks.iter().zip(found) {
        let message = match found {
            Ok(_) => continue,
            Err(Refusal::Status(404)) => format!("Hindsight bank \"{bank}\" was not found."),
            Err(refusal) => {
                let refusal = said(&refusal);
                format!("Hindsight bank \"{bank}\" could not be verified: {refusal}")
            }
        };
        return Err(Failure::new(message));
    }
    let off = |name: &str| is(settings, name, "false").then_some("false");
    let on = |name: &str| is(settings, name, "true").then_some("true");
    let listed = (!banks.is_empty()).then(|| banks.join(","));
    Ok(Prepared {
        settings: values([
            ("mode", own.as_ref().map(|_| "local")),
            ("baseUrl", own.as_deref()),
            (TRUST, own.as_ref().and_then(|_| place::saved(way))),
            ("recallBanks", listed.as_deref()),
            ("retainConversations", off("retainConversations")),
            ("autoRecall", off("autoRecall")),
            ("recallBudget", (budget != USUAL_BUDGET).then_some(budget)),
            ("recallFacts", on("recallFacts")),
            ("skipUnrelated", on("skipUnrelated")),
        ]),
        credentials: values([("apiKey", Some(key))]),
    })
}

impl Service for Hindsight {
    fn label(&self, settings: &Values) -> String {
        match is(settings, "mode", "local") {
            true => place::own_label(settings),
            false => "Hindsight Cloud".into(),
        }
    }

    fn target(&self, settings: &Values) -> Result<String, Failure> {
        let mut banks = banks(settings)?;
        banks.sort_by(|one, other| one.encode_utf16().cmp(other.encode_utf16()));
        let place = place::target(settings, Some("cloud"));
        Ok(json_text(&json!([place, banks])))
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
