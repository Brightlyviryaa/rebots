//! How much of a model subscription is used, which its provider tells the member's own sign-in.
//! Mirrors `packages/adapters/src/billing/{plan-limits,plan-limits-providers}.ts`.

use std::sync::Mutex;
use std::time::Duration;

use futures_util::future::try_join_all;
use http::header::HeaderMap;
use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::body::empty;
use rakazo_core::dates::instant;
use rakazo_core::locks::{KeyedLocks, hold};
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::catalog::{CLAUDE, CODEX};
use super::display::secret;
use super::outside::{Asker, ask, header, json, request};
use super::refresh::{account, credential, expires, renew_soon};
use crate::rpc::Call;
use crate::rpc::error::Error;

const MINUTE: i64 = 60_000;
/// How long a reading holds, and how soon one that failed or is asked for anew is made again.
const FRESH: i64 = MINUTE;
const AGAIN: i64 = 15_000;
/// Older readings are not shown.
const STALE: i64 = 30 * MINUTE;
const MAX_ENTRIES: usize = 512;
const LIMIT: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 64 * 1024;
/// The last moment a date can name.
const LAST: f64 = 8.64e15;

/// One allowance, which fills up and starts again.
#[derive(Clone, Debug, PartialEq)]
struct Window {
    period: &'static str,
    percent: f64,
    resets: Option<Timestamp>,
}

struct Entry {
    windows: Vec<Window>,
    read: i64,
    retry: i64,
    refresh: i64,
    /// Whether asking again failed since.
    stale: bool,
}

struct Reading {
    status: &'static str,
    fetched: Option<Timestamp>,
    windows: Vec<Window>,
}

const UNKNOWN: Reading = Reading {
    status: "unavailable",
    fetched: None,
    windows: Vec::new(),
};

impl Entry {
    fn reading(&self, now: i64) -> Reading {
        if self.windows.is_empty() || now - self.read >= STALE {
            return UNKNOWN;
        }
        let stale = self.stale || now - self.read >= FRESH;
        Reading {
            status: if stale { "stale" } else { "ok" },
            fetched: Some(Timestamp(self.read)),
            windows: self.windows.clone(),
        }
    }
}

/// What providers said last, by member and secret.
#[derive(Default)]
pub struct Plans {
    kept: Mutex<IndexMap<String, Entry>>,
    turns: KeyedLocks,
}

impl Plans {
    /// What is known, unless it is time to ask again.
    fn recent(&self, key: &str, anew: bool) -> Option<Reading> {
        let now = Timestamp::now().0;
        let kept = hold(&self.kept);
        let entry = kept.get(key)?;
        let until = if anew { entry.refresh } else { entry.retry };
        (until > now).then(|| entry.reading(now))
    }

    fn keep(&self, key: String, asked: Option<Vec<Window>>) -> Reading {
        let now = Timestamp::now().0;
        let mut kept = hold(&self.kept);
        let old = kept.shift_remove(&key);
        let mut entry = match (asked, old) {
            (Some(windows), _) => Entry {
                retry: now + if windows.is_empty() { AGAIN } else { FRESH },
                windows,
                read: now,
                refresh: 0,
                stale: false,
            },
            // The last good reading is shown for a while.
            (None, Some(old)) => Entry {
                retry: now + AGAIN,
                stale: true,
                ..old
            },
            (None, None) => Entry {
                windows: Vec::new(),
                read: 0,
                retry: now + AGAIN,
                refresh: 0,
                stale: true,
            },
        };
        entry.refresh = now + AGAIN;
        let reading = entry.reading(now);
        if kept.len() >= MAX_ENTRIES {
            kept.shift_remove_index(0);
        }
        kept.insert(key, entry);
        reading
    }

    /// Readers of one sign-in wait for the same answer.
    async fn read(
        &self,
        asker: &Asker,
        secret: &str,
        provider: &str,
        credential: &Value,
        anew: bool,
    ) -> Reading {
        // A new sign-in has a new secret, so that it never shows what was read of another account.
        let key = format!("{}:{secret}", asker.actor.user_id);
        let now = Timestamp::now().0;
        if expires(credential) <= now as f64 {
            let kept = hold(&self.kept);
            return kept.get(&key).map_or(UNKNOWN, |entry| entry.reading(now));
        }
        if let Some(reading) = self.recent(&key, anew) {
            return reading;
        }
        let _turn = self.turns.lock(&key).await;
        if let Some(reading) = self.recent(&key, anew) {
            return reading;
        }
        let asked = windows(asker, provider, credential, now).await;
        self.keep(key, asked)
    }
}

/// Seconds since 1970 or a written time.
fn moment(value: &Value) -> Option<Timestamp> {
    let millis = match value {
        Value::Number(seconds) => seconds * 1_000.0,
        Value::String(text) => instant(text)? as f64,
        _ => return None,
    };
    date(millis)
}

fn date(millis: f64) -> Option<Timestamp> {
    (millis > 0.0 && millis <= LAST).then_some(Timestamp(millis as i64))
}

fn percent(value: &Value) -> Option<f64> {
    let percent = value.as_number().filter(|percent| *percent >= 0.0)?;
    Some(percent.min(100.0))
}

/// The windows all models share. Those of single models do not hold the others back.
fn of_claude(body: &Value) -> Option<Vec<Window>> {
    body.as_object()?;
    let mut windows = Vec::new();
    for (name, period) in [("five_hour", "session"), ("seven_day", "week")] {
        let window = body.at(name);
        if window.is_nullish() {
            continue;
        }
        window.as_object()?;
        windows.push(Window {
            period,
            percent: percent(window.at("utilization"))?,
            resets: moment(window.at("resets_at")),
        });
    }
    Some(windows)
}

/// The windows of an account, named by how long they are. Of two of one length the fuller counts.
fn of_chatgpt(body: &Value, now: i64) -> Option<Vec<Window>> {
    const DAY: f64 = 86_400.0;
    let limits = body.at("rate_limit");
    limits.as_object()?;
    let mut windows: Vec<Window> = Vec::new();
    for name in ["primary_window", "secondary_window"] {
        let window = limits.at(name);
        if window.is_nullish() {
            continue;
        }
        window.as_object()?;
        let period = match window.at("limit_window_seconds").as_number() {
            Some(seconds) if seconds <= 0.0 => continue,
            Some(seconds) if seconds <= DAY => "session",
            Some(seconds) if seconds <= 8.0 * DAY => "week",
            Some(_) => "month",
            None => continue,
        };
        let after = || {
            let after = window.at("reset_after_seconds").as_number();
            let after = after.filter(|after| *after > 0.0)?;
            date(now as f64 + after * 1_000.0)
        };
        let read = Window {
            period,
            percent: percent(window.at("used_percent"))?,
            resets: moment(window.at("reset_at")).or_else(after),
        };
        match windows.iter_mut().find(|known| known.period == period) {
            Some(known) if read.percent > known.percent => *known = read,
            Some(_) => {}
            None => windows.push(read),
        }
    }
    Some(windows)
}

/// Asks the provider. What went wrong can tell of the account, so it is not said.
async fn windows(
    asker: &Asker,
    provider: &str,
    credential: &Value,
    now: i64,
) -> Option<Vec<Window>> {
    let token = credential.at("access").as_str().unwrap_or_default();
    let mut sent = vec![
        ("authorization", format!("Bearer {token}")),
        ("accept", "application/json".to_owned()),
    ];
    let url = if provider == CLAUDE {
        sent.push(("anthropic-beta", "oauth-2025-04-20".into()));
        "https://api.anthropic.com/api/oauth/usage"
    } else {
        sent.push(("chatgpt-account-id", account(credential)?));
        sent.push(("originator", "rakazo".into()));
        "https://chatgpt.com/backend-api/wham/usage"
    };
    let headers = sent.iter().map(|(name, value)| header(name, value));
    let headers: HeaderMap = headers.collect::<Result<_, _>>().ok()?;
    let request = request(url, headers, empty()).ok()?;
    let client = &asker.services.outside.plain;
    let answer = ask(asker, client, request, LIMIT, MAX_BYTES).await;
    let answer = answer.ok().filter(|answer| answer.status.is_success())?;
    let body = json(&answer.body.ok()?)?;
    if provider == CLAUDE {
        of_claude(&body)
    } else {
        of_chatgpt(&body, now)
    }
}

/// The allowances of each of the member's subscriptions. `input` can ask for new readings, and for
/// those that cannot be read as well.
pub async fn of_member(call: &Call, input: &Value) -> Result<Vec<Object>, Error> {
    let models = &call.services.site.models;
    let providers = [CODEX, CLAUDE].into_iter().filter(|id| models.allows(id));
    let providers: Vec<String> = providers.map(str::to_owned).collect();
    let sql = r#"SELECT "id", "provider", "label", "secretId" FROM "user_model_credentials"
        WHERE "userId" = $1 AND "provider" = ANY($2) ORDER BY "createdAt""#;
    let params: [&dyn Param; 2] = [&call.actor.user_id, &providers];
    let rows = call.db.rows(sql, &params).await?;
    let asker = &Asker::of(call);
    let plans = rows.iter().map(|row| async move {
        let (id, provider): (&str, &str) = (row.try_get(0)?, row.try_get(1)?);
        let (label, secret_id): (&str, &str) = (row.try_get(2)?, row.try_get(3)?);
        let Some(secret) = secret(call, secret_id).await? else {
            return Ok(None);
        };
        let stored = secret.stored(call, "selection").await;
        // A key has no subscription.
        let Some(credential) = stored.as_ref().and_then(credential) else {
            return Ok(None);
        };
        if expires(credential) <= Timestamp::now().0 as f64 {
            renew_soon(asker, secret_id, provider);
        }
        let only = input.at("credentialId").as_str();
        let anew = input.at("refresh").is_truthy() && only.is_none_or(|only| only == id);
        let plans = &call.services.outside.plans;
        let read = plans.read(asker, secret_id, provider, credential, anew);
        let read = read.await;
        if read.windows.is_empty() && !input.at("includeUnavailable").is_truthy() {
            return Ok(None);
        }
        let iso = |moment: Option<Timestamp>| moment.map_or(Value::Null, |it| it.iso().into());
        let windows = read.windows.into_iter().map(|window| {
            let window = Object::from_iter([
                ("period", Value::from(window.period)),
                ("usedPercent", window.percent.into()),
                ("resetsAt", iso(window.resets)),
            ]);
            Value::from(window)
        });
        let name = if provider == CLAUDE {
            "Claude"
        } else {
            "ChatGPT"
        };
        Ok::<_, Error>(Some(Object::from_iter([
            ("credentialId", Value::from(id)),
            ("name", name.into()),
            ("label", label.into()),
            ("status", read.status.into()),
            ("fetchedAt", iso(read.fetched)),
            ("windows", windows.collect::<Vec<_>>().into()),
        ])))
    });
    Ok(try_join_all(plans).await?.into_iter().flatten().collect())
}
