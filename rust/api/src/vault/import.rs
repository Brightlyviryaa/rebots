//! Saving the logins of a password manager's export. Mirrors `importVaultLogins` in
//! `apps/api/src/routes/bots.ts` and `packages/contracts/src/integrations/vault-import.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js;
use serde_json::json;
use url::Url;

use super::items::{Labels, default_title};
use super::save::{Import, Place, create};
use super::values::{login_text, plain_login};
use super::{Refusal, Scope};
use crate::auth::audit::{self, Event};
use crate::routes::given;
use crate::rpc::error::Error;

const REASONS: [&str; 5] = ["notHttps", "noPassword", "duplicate", "invalid", "limit"];

/// An IPv4 address with all four of its parts.
fn is_ipv4(text: &str) -> bool {
    let mut parts = 0;
    let numbers = text.split('.').all(|part| {
        parts += 1;
        !part.is_empty() && part.bytes().all(|one| one.is_ascii_digit())
    });
    numbers && parts == 4
}

/// The first HTTPS site of a cell, which may list several split by commas or lines. One written
/// without a scheme is taken as HTTPS when its host has a dot.
fn site(cell: &str) -> Option<String> {
    let mut sites = cell.split([',', '\r', '\n']).map(js::trim);
    sites.find_map(|typed| {
        let bare = !typed.contains("://");
        let mut url = if bare {
            Url::parse(&format!("https://{typed}")).ok()?
        } else {
            Url::parse(typed).ok()?
        };
        let host = url.host_str().unwrap_or_default();
        if let Some(named) = host.strip_suffix('.').map(str::to_owned) {
            // An address that needs the dot keeps it.
            let _ = url.set_host(Some(&named));
        }
        let typed = typed.replace(['\t', '\r', '\n'], "");
        let written = typed.split(['\\', '/', '?', '#', ':']).next();
        let written = js::decode_component(written.unwrap_or_default())?;
        let written = written.strip_suffix('.').unwrap_or(&written);
        let host = url.host_str().unwrap_or_default();
        // "3.14" is read as the address 3.0.0.14, so a number needs all four parts as written.
        if bare && (!host.contains('.') || is_ipv4(host) && !is_ipv4(written)) {
            return None;
        }
        let plain = url.username().is_empty() && url.password().unwrap_or_default().is_empty();
        (url.scheme() == "https" && plain).then(|| url.origin().ascii_serialization())
    })
}

/// Saves each login as a new item, one at a time, and says which were not saved and why.
pub async fn import(scope: &Scope<'_>, input: &Value) -> Result<Value, Error> {
    let call = scope.call;
    let vault = scope.holder(&call.db).await?;
    let read = Import {
        expected: scope.asked.is_none().then_some(vault),
        ..Import::default()
    };
    // Settled here, so that every login goes to one vault and each event names it.
    let scope = Scope::new(call, Some(vault));
    let mut added = 0;
    let mut not_saved: Vec<Value> = Vec::new();
    let mut skipped = REASONS.map(|reason| (reason, 0));
    // Once a login does not fit, none after it does.
    let mut full = false;
    let rows = input.at("rows").as_array().unwrap_or_default();
    for (index, row) in (0_u32..).zip(rows) {
        let site = site(given(row, "origin"));
        let refused = match &site {
            None => Some("notHttps"),
            Some(_) if given(row, "password").is_empty() => Some("noPassword"),
            Some(_) if full => Some("limit"),
            Some(site) => match save(&scope, &read, site, row).await {
                Ok(()) => None,
                Err(Refusal::Repeat) => Some("duplicate"),
                Err(Refusal::Full) => {
                    full = true;
                    Some("limit")
                }
                Err(Refusal::Given(_)) => Some("invalid"),
                // No login can be saved here now, and another try is safe.
                Err(refusal) => return Err(refusal.into_error()),
            },
        };
        let Some(refused) = refused else {
            added += 1;
            let metadata = json!({
                "procedure": "vault.import", "kind": "vault_credential", "scope": vault.name(),
            });
            let event = Event {
                name: "credential.created",
                metadata: metadata.as_object().cloned().unwrap_or_default(),
            };
            let (db, log) = (&call.services.db, &call.services.log);
            audit::record(db, log, &call.actor, &call.caller, &event).await;
            continue;
        };
        if let Some((_, count)) = skipped.iter_mut().find(|(reason, _)| *reason == refused) {
            *count += 1;
        }
        let row: Object = [("index", Value::from(index)), ("reason", refused.into())]
            .into_iter()
            .collect();
        not_saved.push(row.into());
    }
    let skipped: Object = skipped.into_iter().collect();
    let result: Object = [
        ("added", Value::from(added)),
        ("skipped", skipped.into()),
        ("notSaved", not_saved.into()),
    ]
    .into_iter()
    .collect();
    Ok(result.into())
}

async fn save(scope: &Scope<'_>, import: &Import, site: &str, row: &Value) -> Result<(), Refusal> {
    let contract = &scope.call.services.contract;
    let login = plain_login(row.at("username"), row.at("password"));
    let value = login_text(contract, &login)?;
    let given = given(row, "title");
    let labels = Labels {
        title: Some(given),
        ..Labels::default()
    };
    let title = match given {
        "" => default_title(contract, site, "login", &value)?,
        _ => given.to_owned(),
    };
    let auth: Object = [("type", "login")].into_iter().collect();
    let place = Place {
        name: "",
        origin: site,
        auth: &auth.into(),
    };
    create(scope, &title, place, &value, &labels, Some(import)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::site;

    #[test]
    fn finds_the_site_of_a_cell() {
        for (cell, found) in [
            ("https://Example.com/login?a=b", Some("https://example.com")),
            (
                "http://example.com, example.org.",
                Some("https://example.org"),
            ),
            ("example.com:8443/x", Some("https://example.com:8443")),
            ("my bank.com", None),
            ("3.14", None),
            ("10.0.0.1", Some("https://10.0.0.1")),
            ("localhost\nhttps://localhost", Some("https://localhost")),
            ("https://user:pass@example.com", None),
            ("user@example.com", None),
            ("b%zz.com", None),
            ("", None),
        ] {
            assert_eq!(site(cell).as_deref(), found, "{cell}");
        }
    }
}
