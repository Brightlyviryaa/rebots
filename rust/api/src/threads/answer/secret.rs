//! What a person gave a bot that asked for something protected: a login, a code or another secret.
//! Mirrors `packages/adapters/src/secrets/run-secret.ts`.

use std::sync::LazyLock;

use rakazo_contract::Contract;
use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{is_space, json_text, length, trim};
use rakazo_core::random;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use regress::Regex;

use super::{Answer, Card};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::present;
use crate::vault::items::Labels;
use crate::vault::save::{self, Asked, Place, Save};
use crate::vault::{Refusal, Scope};

const LONGEST: usize = 16_384;
const CHANGED: &str = "Secret request changed; retry";
/// The fields a login card asks for when it names none.
const FIELDS: [&str; 2] = ["Username", "Password"];

/// A code in letters and digits, in parts with dashes between them.
static CODE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9]+(-[A-Za-z0-9]+)*$").ok());

/// Whether the card asks for a login of a site.
pub fn is_login(card: &Value) -> bool {
    card.at("credential").at("auth").at("type").as_str() == Some("login")
}

/// The code as the page will take it.
fn code(answer: &str) -> Option<String> {
    let mut code = answer.to_owned();
    code.retain(|one| !is_space(one));
    let signs = code.chars().filter(|one| *one != '-').count();
    let fits = length(&code) <= 12 && signs >= 4;
    let reads = CODE.as_ref().is_some_and(|form| form.find(&code).is_some());
    (fits && reads).then_some(code)
}

/// The login, where the answer has exactly the fields that the card asks for.
fn login(contract: &Contract, card: &Value, answer: &Answer<'_>) -> Option<String> {
    let field = |label: &str, value: Value, hidden: bool| {
        let label = Value::from(label);
        Value::from(present([
            ("label", label),
            ("value", value),
            ("hidden", hidden.into()),
        ]))
    };
    let (given, username) = (answer.fields, answer.username);
    let fields = match (given.as_array(), username) {
        (Some(fields), None) if answer.text.is_empty() => fields.to_vec(),
        (None, Some(username)) => {
            let [name, password] = FIELDS;
            let password = field(password, answer.text.into(), true);
            vec![field(name, username.into(), false), password]
        }
        _ => return None,
    };
    let asked = card.at("loginFields").as_array();
    let asked: Vec<_> = match asked {
        Some(asked) => asked.iter().filter_map(Value::as_str).collect(),
        None => FIELDS.to_vec(),
    };
    let labels = fields
        .iter()
        .map(|field| field.at("label").as_str().map(trim));
    if !labels.eq(asked.into_iter().map(Some)) {
        return None;
    }
    let login = present([("fields", fields.into())]);
    let login = contract.shape("vault/login", &login.into()).ok()?;
    Some(json_text(&login))
}

/// What the answer gives for a card, as it is kept. Nothing when it is not what the card asks for.
pub fn value(
    contract: &Contract,
    card: &Value,
    answer: &Answer<'_>,
) -> Result<Option<String>, Error> {
    let code = match card.at("oneTimeCode").is_truthy() {
        true => match code(answer.text) {
            Some(code) => Some(code),
            None => return Ok(None),
        },
        false => None,
    };
    if is_login(card) {
        return Ok(login(contract, card, answer));
    }
    if !answer.fields.is_undefined() || answer.username.is_some() || answer.forget {
        return Ok(None);
    }
    if length(answer.text) > LONGEST {
        return Err(ClientError::new(Kind::BadRequest, "This answer is too long.").into());
    }
    Ok(Some(code.unwrap_or_else(|| answer.text.to_owned())))
}

/// A secret that is sealed for its card, before anything is locked, since that takes a while.
pub struct Prepared {
    /// The card it was made for.
    card: Value,
    value: String,
    kept: Kept,
}

enum Kept {
    /// For good, in the person's vault.
    Item(Box<save::Prepared>),
    /// Until the run has used it.
    Run {
        id: String,
        kind: String,
        sealed: String,
    },
}

/// How a card's item is saved in the person's vault.
fn item<'a>(
    scope: &'a Scope<'a>,
    labels: &'a Labels<'a>,
    bot: &'a str,
    card: &'a Value,
    value: &'a str,
) -> Save<'a> {
    let credential = card.at("credential");
    let part = |name| credential.at(name).as_str().unwrap_or_default();
    Save {
        scope,
        place: Place {
            name: part("name"),
            origin: part("origin"),
            auth: credential.at("auth"),
        },
        value,
        labels,
        new: false,
        import: None,
        asked: Some(Asked {
            bot,
            replaces: card.at("replaces").at("id").as_str(),
        }),
        provided: None,
    }
}

/// Seals what the answer gives for the card, where it asks for a secret and gets one.
pub async fn prepare(
    call: &Call,
    card: Card,
    answer: &Answer<'_>,
) -> Result<Option<Prepared>, Error> {
    let Card { ask, bot, .. } = card;
    // Whoever answers learns of what does not fit once nothing else keeps the card from it.
    let Ok(Some(value)) = value(&call.services.contract, &ask, answer) else {
        return Ok(None);
    };
    let credential = ask.at("credential");
    let kept = if credential.is_truthy() && !answer.forget {
        let (scope, labels) = (Scope::new(call, None), Labels::default());
        let prepared = item(&scope, &labels, &bot, &ask, &value).prepare().await;
        Kept::Item(Box::new(prepared.map_err(Refusal::into_error)?))
    } else {
        let run = answer.run;
        let at = |site: &Value, name: &'static str| {
            let site = site.at("origin").clone();
            let kept = present([("origin", site), (name, value.as_str().into())]);
            json_text(&Value::from(kept))
        };
        let code = ask.at("oneTimeCode");
        let (kind, text) = if code.is_truthy() {
            (code_kind(run), at(code, "code"))
        } else if credential.is_truthy() {
            (login_kind(run, credential), at(credential, "login"))
        } else {
            (format!("run-secret:{run}"), value.clone())
        };
        let id = hex::encode(random::bytes::<12>()?);
        let sealed = call.services.sealer.seal(&text, &id).await?;
        Kept::Run { id, kind, sealed }
    };
    Ok(Some(Prepared {
        card: ask,
        value,
        kept,
    }))
}

fn code_kind(run: &str) -> String {
    format!("run-code:{run}")
}

fn login_kind(run: &str, credential: &Value) -> String {
    let name = credential.at("name").as_str().unwrap_or_default();
    format!("run-login:{run}:{name}")
}

/// Keeps what was prepared for the card, and tells the bot's request that it may go on.
pub async fn keep(
    call: &Call,
    tx: &Transaction,
    prepared: Option<&Prepared>,
    card: &Card,
    run: &str,
) -> Result<(), Error> {
    let Card { ask, bot, .. } = card;
    let prepared = prepared.filter(|prepared| prepared.card == *ask);
    let prepared = prepared.ok_or(Error::Conflict(CHANGED))?;
    let (user, space) = (&call.actor.user_id, &call.actor.space_id);
    let credential = ask.at("credential");
    // A later answer takes the place of a login that was not saved, and of a code no page took yet.
    let replaced = [
        is_login(ask).then(|| login_kind(run, credential)),
        ask.at("oneTimeCode").is_truthy().then(|| code_kind(run)),
    ];
    let replaced: Vec<String> = replaced.into_iter().flatten().collect();
    let sql =
        r#"DELETE FROM "secrets" WHERE "userId" = $1 AND "spaceId" = $2 AND "kind" = ANY($3)"#;
    tx.execute(sql, &[user, space, &replaced]).await?;
    let now = Timestamp::now();
    match &prepared.kept {
        Kept::Item(sealed) => {
            let (scope, labels) = (Scope::new(call, None), Labels::default());
            let save = item(&scope, &labels, bot, ask, &prepared.value);
            save.write(tx, sealed).await.map_err(Refusal::into_error)?;
        }
        Kept::Run { id, kind, sealed } => {
            let sql = r#"INSERT INTO "secrets" ("id", "userId", "spaceId", "kind", "ciphertext", "createdAt")
                VALUES ($1, $2, $3, $4, $5, $6)"#;
            let params: [&dyn Param; 6] = [id, user, space, kind, sealed, &now];
            tx.execute(sql, &params).await?;
        }
    }
    let saved = credential.is_truthy().then(|| {
        let saved = present([("credentialSaved", credential.clone())]);
        serde_json::Value::from(Value::from(saved))
    });
    settle(call, tx, run, "approved", saved).await
}

async fn settle(
    call: &Call,
    tx: &Transaction,
    run: &str,
    status: &str,
    result: Option<serde_json::Value>,
) -> Result<(), Error> {
    let sql = r#"UPDATE "external_effects"
        SET "status" = $3, "result" = COALESCE($4, "result"), "updatedAt" = $5
        WHERE "runId" = $1 AND "spaceId" = $2 AND "kind" = 'request_secret' AND "status" = 'intended'"#;
    let space = &call.actor.space_id;
    let params: [&dyn Param; 5] = [&run, space, &status, &result, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// Whether the run still waits for a secret, so that a person can turn that down.
pub async fn is_awaited(call: &Call, tx: &Transaction, run: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "external_effects"
        WHERE "runId" = $1 AND "spaceId" = $2 AND "kind" = 'request_secret' AND "status" = 'intended'"#;
    let row = tx.first(sql, &[&run, &call.actor.space_id]).await?;
    Ok(row.is_some())
}

/// Tells the bot's request that the person turned it down.
pub async fn turn_down(call: &Call, tx: &Transaction, run: &str) -> Result<(), Error> {
    let result = serde_json::json!({ "ok": false, "dismissed": true });
    settle(call, tx, run, "completed", Some(result)).await
}
