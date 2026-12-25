//! Renews a member's ChatGPT or Claude sign-in before it ends. Both replace what a sign-in is
//! renewed with each time, so that only one process may do it at a time, and what it gets must be
//! saved. Mirrors `packages/adapters/src/models/model-credential-refresh.ts`, `runtime/pi/models/
//! model-auth-resolution.ts` beside it and the sign-ins of `pi-ai`.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use http::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use http::{Method, Request};
use rakazo_contract::value::{Object, Value};
use rakazo_core::body::{Body, full};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::fetch;
use rakazo_core::js::{json_text, parse_json, trim};
use rakazo_core::locks::{KeyedLocks, hold};
use rakazo_core::logging::inherit;
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::value::{Param, Timestamp};
use regress::Regex;
use tokio::time::Instant;
use url::form_urlencoded;

use super::catalog::CLAUDE;
use super::display::shown;
use super::outside::{Asker, request};
use super::secret::{SIGNED_IN, Stored, field, kind, open, parse, text};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

/// How long a renewal may take that nobody waits for.
const KICKED: Duration = Duration::from_secs(30);
const REQUEST: Duration = Duration::from_secs(15);
/// The rest of a transaction goes to saving, as a sign-in that is renewed but not saved is lost.
const TRANSACTION: Duration = Duration::from_secs(60);
const LOCK_WAIT: &str = "10000ms";
/// How long before a sign-in ends it is renewed, in milliseconds.
const BEFORE: f64 = 5.0 * 60.0 * 1_000.0;
const MAX_ANSWER: usize = 1024 * 1024;

const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const CLAIMS: &str = "https://api.openai.com/auth";
const ACCOUNT: &str = "chatgpt_account_id";
/// What is said of a sign-in that will never work again.
const ENDED: [&str; 4] = [
    "invalid_grant",
    "refresh_token_expired",
    "refresh_token_reused",
    "refresh_token_invalidated",
];

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The renewals of this process.
#[derive(Default)]
pub struct Renewals {
    turns: KeyedLocks,
    /// The secrets someone already asked to renew.
    asked: Arc<Mutex<HashSet<String>>>,
}

/// A secret being renewed, until this is dropped.
struct Asked(Arc<Mutex<HashSet<String>>>, String);

impl Drop for Asked {
    fn drop(&mut self) {
        hold(&self.0).remove(&self.1);
    }
}

fn claims(token: &str) -> Option<Value> {
    let parts: Vec<&str> = token.split('.').collect();
    let [_, payload, _] = parts[..] else {
        return None;
    };
    let payload = BASE64.decode(payload).ok()?;
    parse_json(&String::from_utf8_lossy(&payload)).ok()
}

/// The ChatGPT account a sign-in is of, where it says.
pub fn account(credential: &Value) -> Option<String> {
    let named = |value: &Value| {
        let id = value.as_str().filter(|id| !trim(id).is_empty());
        id.map(str::to_owned)
    };
    named(credential.at("accountId")).or_else(|| {
        let claims = claims(credential.at("access").as_str()?)?;
        named(claims.at(CLAIMS).at(ACCOUNT)).or_else(|| named(claims.at(ACCOUNT)))
    })
}

/// The sign-in a stored connection holds, while it can be used.
pub fn credential(stored: &Stored) -> Option<&Value> {
    let ended = field(stored, "reconnectRequired").is_truthy();
    let credential = field(stored, "credential");
    (kind(stored) == SIGNED_IN && !ended && credential.is_truthy()).then_some(credential)
}

pub fn expires(credential: &Value) -> f64 {
    credential.at("expires").as_number().unwrap_or_default()
}

/// Why a sign-in was not renewed.
struct Unrenewed {
    status: Option<u16>,
    /// What it said, or why nothing arrived.
    text: String,
}

impl Unrenewed {
    fn of(text: impl Into<String>) -> Self {
        Self {
            status: None,
            text: text.into(),
        }
    }

    /// The word for a sign-in that ended for good. A failing server that quotes one says nothing.
    fn ended(&self) -> Option<&'static str> {
        let word = |byte: Option<&u8>| {
            byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        };
        let says = |marker: &&str| {
            let text = self.text.as_bytes();
            self.text.match_indices(*marker).any(|(at, _)| {
                let before = at.checked_sub(1).and_then(|at| text.get(at));
                !word(before) && !word(text.get(at + marker.len()))
            })
        };
        matches!(self.status, Some(400 | 401 | 403))
            .then(|| ENDED.into_iter().find(says))
            .flatten()
    }

    /// Why, without anything else the answer said.
    fn reason(&self) -> String {
        static CODE: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r#""error"\s*:\s*"([A-Za-z0-9_.-]{1,64})""#).ok());
        static LATE: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::with_flags(r"\b(?:timed out|timeout|aborted)\b", "i").ok());
        if let Some(ended) = self.ended() {
            return ended.into();
        }
        let code = CODE.as_ref().and_then(|code| code.find(&self.text));
        let code = code.and_then(|found| self.text.get(found.group(1)?));
        let late = || LATE.as_ref()?.find(&self.text);
        match (code, self.status) {
            (Some(code), _) => code.into(),
            (None, Some(status)) => format!("http_{status}"),
            (None, None) if late().is_some() => "timeout".into(),
            (None, None) => "unknown".into(),
        }
    }
}

fn asking(provider: &str, token: &str) -> Result<Request<Body>, Failure> {
    let mut headers = HeaderMap::new();
    let (url, kind, body) = if provider == CLAUDE {
        let json = HeaderValue::from_static("application/json");
        headers.insert(ACCEPT, json.clone());
        let asked = Object::from_iter([
            ("grant_type", Value::from("refresh_token")),
            ("client_id", CLAUDE_CLIENT_ID.into()),
            ("refresh_token", token.into()),
        ]);
        (CLAUDE_TOKEN_URL, json, json_text::<Value>(&asked.into()))
    } else {
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "refresh_token")
            .append_pair("refresh_token", token)
            .append_pair("client_id", CLIENT_ID)
            .finish();
        let kind = HeaderValue::from_static("application/x-www-form-urlencoded");
        (TOKEN_URL, kind, form)
    };
    headers.insert(CONTENT_TYPE, kind);
    let mut request = request(url, headers, full(body))?;
    *request.method_mut() = Method::POST;
    Ok(request)
}

/// Spends what a sign-in is renewed with, and gives the sign-in that takes its place.
async fn renewed(
    services: &Services,
    provider: &str,
    old: &Value,
    limit: Duration,
) -> Result<Value, Unrenewed> {
    let token = old.at("refresh").as_str().unwrap_or_default();
    let failed = |failure: Failure| Unrenewed::of(failure.message);
    let request = asking(provider, token).map_err(failed)?;
    let answer = fetch(&services.outside.plain, request, limit, MAX_ANSWER).await;
    let answer = answer.map_err(failed)?;
    if !answer.status.is_success() {
        let body = answer.body.unwrap_or_default();
        return Err(Unrenewed {
            status: Some(answer.status.as_u16()),
            text: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    let body = answer.body.map_err(failed)?;
    let answer: Value = parse_json(&String::from_utf8_lossy(&body))
        .map_err(|_| Unrenewed::of("The answer is not JSON"))?;
    let text = |name: &str| answer.at(name).as_str().filter(|text| !text.is_empty());
    let given = text("access_token").zip(text("refresh_token"));
    let lasts = answer.at("expires_in").as_number();
    let Some(((access, refresh), lasts)) = given.zip(lasts) else {
        return Err(Unrenewed::of(json_text::<Value>(&answer)));
    };
    let ends = Timestamp::now().0 as f64 + lasts * 1_000.0;
    let mut new = Object::from_iter([
        ("type", Value::from(SIGNED_IN)),
        ("access", access.into()),
        ("refresh", refresh.into()),
    ]);
    if provider == CLAUDE {
        new.insert("expires", ends - BEFORE);
        return Ok(new.into());
    }
    let claims = claims(access);
    let account = claims.as_ref().map(|claims| claims.at(CLAIMS).at(ACCOUNT));
    let account = account
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Unrenewed::of("Failed to extract accountId from token"))?;
    new.insert("expires", ends);
    new.insert("accountId", account);
    Ok(new.into())
}

fn log_refused(
    services: &Services,
    provider: &str,
    age: Timestamp,
    now: Timestamp,
    reason: &str,
    status: Option<u16>,
    ended: bool,
) {
    let mut fields = vec![
        ("model.sign_in.provider", provider.into()),
        ("model.sign_in.reason", reason.into()),
        ("model.sign_in.terminal", ended.into()),
        ("model.sign_in.age_ms", (now.0 - age.0).max(0).into()),
    ];
    if let Some(status) = status {
        fields.push(("model.sign_in.http_status", status.into()));
    }
    let message = "model sign-in refresh refused";
    services.log.warn(message, &fields);
}

/// Begins a transaction that no other change of the secret runs beside, in any process.
async fn in_turn(db: &Scoped, secret: &str) -> Result<Transaction, Error> {
    let options = Options {
        budget: TRANSACTION,
        ..Options::default()
    };
    let transaction = db.begin(options).await?;
    let sql = "SELECT set_config('lock_timeout', $1, true)";
    transaction.rows(sql, &[&LOCK_WAIT]).await?;
    let sql = "SELECT pg_advisory_xact_lock(hashtext('model-credential'), hashtext($1))";
    transaction.rows(sql, &[&secret]).await?;
    Ok(transaction)
}

/// Changes what a stored connection holds. It takes turns with renewals, so that neither undoes
/// the other. Says whether the connection was still there.
pub async fn change(
    call: &Call,
    secret: &str,
    change: impl FnOnce(Stored) -> Result<Stored, Error>,
) -> Result<bool, Error> {
    let services = &*call.services;
    let _turn = services.outside.renewals.turns.lock(secret).await;
    let transaction = in_turn(&call.db, secret).await?;
    let sql = r#"SELECT "ciphertext" FROM "secrets"
        WHERE "id" = $1 AND "userId" = $2 AND "spaceId" IS NULL"#;
    let params: [&dyn Param; 2] = [&secret, &call.actor.user_id];
    let Some(row) = transaction.first(sql, &params).await? else {
        return Ok(false);
    };
    let plain = open(services, row.try_get(0)?, secret, "refresh").await?;
    let text = text(&change(parse(&services.contract, &plain)?)?);
    let sealed = services.sealer.seal(&text, secret).await?;
    let stored = parse(&services.contract, &text)?;
    let shown = shown(&services.contract, &stored, &sealed)?;
    let shown = shown.map(|shown| json_text::<Value>(&shown.into()));
    let sql = r#"UPDATE "secrets" SET "ciphertext" = $2, "modelDisplay" = $3::text::jsonb WHERE "id" = $1"#;
    let params: [&dyn Param; 3] = [&secret, &sealed, &shown];
    transaction.execute(sql, &params).await?;
    transaction.commit().await?;
    Ok(true)
}

async fn renew(asker: &Asker, secret: &str, provider: &str) -> Result<(), Error> {
    let end = Instant::now() + KICKED;
    let services = &*asker.services;
    let (space_id, user_id) = (&asker.actor.space_id, &asker.actor.user_id);
    let _turn = services.outside.renewals.turns.lock(secret).await;
    let db = services.db.tenant(space_id, user_id);
    let sql = r#"SELECT "ciphertext" FROM "secrets"
        WHERE "id" = $1 AND "userId" = $2 AND "spaceId" IS NULL"#;
    let Some(row) = db.first(sql, &[&secret, user_id]).await? else {
        return Ok(());
    };
    let plain = open(services, row.try_get(0)?, secret, "refresh").await?;
    let now = Timestamp::now();
    let due = |stored: &Stored| {
        let expires = credential(stored).map(expires);
        expires.is_some_and(|expires| expires - (now.0 as f64) < BEFORE)
    };
    if !due(&parse(&services.contract, &plain)?) {
        return Ok(());
    }
    // Other processes renew the same sign-ins, so that what is stored is read again in turn.
    let transaction = in_turn(&db, secret).await?;
    let sql = r#"SELECT "ciphertext", "createdAt" FROM "secrets" WHERE "id" = $1"#;
    let Some(row) = transaction.first(sql, &[&secret]).await? else {
        // A sign-in that was disconnected meanwhile is not used again.
        return Ok(());
    };
    let plain = open(services, row.try_get(0)?, secret, "refresh").await?;
    let created: Timestamp = row.try_get(1)?;
    let mut stored = parse(&services.contract, &plain)?;
    let Some(old) = credential(&stored).filter(|_| due(&stored)) else {
        return Ok(());
    };
    let left = end.saturating_duration_since(Instant::now());
    let new = match renewed(services, provider, old, left.min(REQUEST)).await {
        Ok(new) => new,
        Err(refused) => {
            let (reason, ended) = (refused.reason(), refused.ended().is_some());
            log_refused(
                services,
                provider,
                created,
                now,
                &reason,
                refused.status,
                ended,
            );
            return Ok(());
        }
    };
    if account(old).is_some_and(|old| account(&new).is_some_and(|new| new != old)) {
        log_refused(
            services,
            provider,
            created,
            now,
            "account_changed",
            None,
            true,
        );
        return Ok(());
    }
    // The settings its member made stay.
    stored.insert("credential", new);
    let sealed = services.sealer.seal(&text(&stored), secret).await?;
    let sql = r#"UPDATE "secrets" SET "ciphertext" = $2, "modelDisplay" = NULL WHERE "id" = $1"#;
    transaction.execute(sql, &[&secret, &sealed]).await?;
    transaction.commit().await?;
    Ok(())
}

/// Renews a sign-in in the background when it is about to end. Nobody waits for it, and one that
/// cannot be renewed is left for the run that needs it to say so.
pub fn renew_soon(asker: &Asker, secret: &str, provider: &str) {
    let asked = asker.services.outside.renewals.asked.clone();
    if !hold(&asked).insert(secret.to_owned()) {
        return;
    }
    let asked = Asked(asked, secret.to_owned());
    let (asker, provider) = (asker.clone(), provider.to_owned());
    let tasks = asker.services.signals.tasks.clone();
    tasks.spawn(inherit(async move {
        // Boxed, as most of it is only needed once a sign-in is really about to end.
        let _ = Box::pin(renew(&asker, &asked.1, &provider)).await;
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_told_without_what_it_quotes() {
        let refused = |status: u16, text: &str| {
            let refused = Unrenewed {
                status: Some(status),
                text: text.into(),
            };
            (refused.reason(), refused.ended().is_some())
        };
        let quoted = r#"{"error":{"code":"refresh_token_reused"}}"#;
        assert_eq!(refused(401, quoted), ("refresh_token_reused".into(), true));
        assert_eq!(refused(500, quoted), ("http_500".into(), false));
        let other = r#"{"error" : "slow_down", "x": "not_invalid_grant"}"#;
        assert_eq!(refused(400, other), ("slow_down".into(), false));
        let late = "The operation was aborted due to timeout";
        assert_eq!(Unrenewed::of(late).reason(), "timeout");
        assert_eq!(Unrenewed::of("fetch failed").reason(), "unknown");
    }

    #[test]
    fn an_account_is_read_from_the_sign_in_or_its_token() {
        let read = |credential: &str| account(&parse_json(credential).unwrap());
        assert_eq!(read(r#"{"accountId":"a"}"#).as_deref(), Some("a"));
        let token = |claims: &str| {
            let claims = BASE64.encode(claims);
            let claims = claims.trim_end_matches('=');
            read(&format!(r#"{{"accountId":" ","access":"x.{claims}.y"}}"#))
        };
        let nested = r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"b"}}"#;
        assert_eq!(token(nested).as_deref(), Some("b"));
        assert_eq!(token(r#"{"chatgpt_account_id":"c"}"#).as_deref(), Some("c"));
        assert_eq!(read(r#"{"access":"no token"}"#), None);
    }
}
