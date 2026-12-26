//! `vault/*`, `botSecrets/*` and `agentSecrets/*`: what a member keeps for their bots. Mirrors
//! `apps/api/src/routes/bots.ts` and `apps/api/src/bots/agent-secrets.ts`.

pub mod organization;
pub mod providers;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;

use super::{given, space_owner};
use crate::auth::audit::{self, Event};
use crate::auth::confirmation;
use crate::bots::{self, assert_changeable};
use crate::roster::AVATARS;
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};
use crate::spaces::overrides::Holder;
use crate::spaces::owner_required;
use crate::vault::bots::{Choice, homes};
use crate::vault::destination::{self, is_exported, kind, variable};
use crate::vault::items::Labels;
use crate::vault::save::{Place, Save, put};
use crate::vault::{Refusal, Scope, activity, import, items, logins};

pub const PROCEDURES: [(&str, Handler); 13] = procedures![
    "agentSecrets/list" => variables,
    "agentSecrets/put" => put_variable,
    "agentSecrets/remove" => remove_variable,
    "botSecrets/list" => bot_list,
    "botSecrets/put" => bot_put,
    "botSecrets/remove" => bot_remove,
    "vault/activity" => uses,
    "vault/bots" => every_bot,
    "vault/import" => import_logins,
    "vault/list" => list,
    "vault/put" => save,
    "vault/remove" => remove,
    "vault/reveal" => reveal,
];

fn scope<'a>(call: &'a Call, input: &Value) -> Scope<'a> {
    let asked = input.at("scope").as_str().and_then(Holder::named);
    Scope {
        every_space: input.at("everySpace").is_truthy(),
        ..Scope::new(call, asked)
    }
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let scope = scope(&call, &input);
    // Logins that a provider fills are brought in step first.
    logins::refresh(&scope).await;
    Ok(items::list(&scope, None).await?.into())
}

/// The bots an account item can be limited to, in the caller's Spaces that use the account's vault.
async fn every_bot(call: Call, _: Value) -> Result<Value, Error> {
    let db = &call.services.db;
    let system = db.system("the bots an account vault item can be limited to");
    let mut listed: Vec<Value> = Vec::new();
    for home in homes(&system, &call.actor.user_id).await? {
        for bot in home.bots {
            let mut shown: Object = [
                ("id", Value::from(bot.id)),
                ("name", bot.name.into()),
                ("color", bot.color.into()),
                ("spaceId", home.id.as_str().into()),
                ("spaceName", home.name.as_str().into()),
                ("archived", bot.archived.into()),
            ]
            .into_iter()
            .collect();
            if AVATARS.contains(&bot.avatar_set.as_str()) {
                shown.insert("avatarSet", bot.avatar_set);
            }
            listed.push(shown.into());
        }
    }
    Ok(listed.into())
}

/// The texts of a list, where one is given.
fn texts<'a>(input: &'a Value, name: &str) -> Option<Vec<&'a str>> {
    let items = input.at(name).as_array()?;
    Some(items.iter().filter_map(Value::as_str).collect())
}

async fn save_item(scope: &Scope<'_>, input: &Value) -> Result<Value, Error> {
    let destination = input.at("destination");
    let place = Place {
        name: given(destination, "name"),
        origin: given(destination, "origin"),
        auth: destination.at("auth"),
    };
    let bots = texts(input, "botIds");
    let labels = Labels {
        title: input.at("title").as_str(),
        note: input.at("note").as_str(),
        policy: input.at("policy").as_str(),
        also_on: texts(input, "alsoOn"),
        bots: Choice {
            all: match input.at("allBots") {
                Value::Bool(all) => Some(*all),
                _ => None,
            },
            bots: bots.map(|bots| bots.into_iter().map(str::to_owned).collect()),
        },
    };
    let saved = put(scope, place, input.at("value").as_str(), &labels).await;
    saved.map_err(Refusal::into_error)
}

async fn save(call: Call, input: Value) -> Result<Value, Error> {
    save_item(&scope(&call, &input), &input).await
}

async fn reveal(call: Call, input: Value) -> Result<Value, Error> {
    confirmation::require(&call).await?;
    // Settled here, so that the event names the vault that was read also when none was asked for.
    let holder = scope(&call, &input).holder(&call.db).await?;
    let name = given(&input, "name");
    let revealed = items::reveal(&Scope::new(&call, Some(holder)), name).await?;
    let metadata = json!({
        "procedure": "vault.reveal", "kind": "vault_credential", "scope": holder.name(), "name": name,
    });
    let event = Event {
        name: "credential.revealed",
        metadata: metadata.as_object().cloned().unwrap_or_default(),
    };
    let (db, log) = (&call.services.db, &call.services.log);
    audit::record(db, log, &call.actor, &call.caller, &event).await;
    Ok(revealed)
}

async fn import_logins(call: Call, input: Value) -> Result<Value, Error> {
    import::import(&scope(&call, &input), &input).await
}

async fn uses(call: Call, input: Value) -> Result<Value, Error> {
    let scope = scope(&call, &input);
    Ok(activity::list(&scope, given(&input, "name")).await?.into())
}

async fn remove_item(scope: &Scope<'_>, name: &str) -> Result<Value, Error> {
    let removed = items::remove(scope, name).await?;
    let answer: Object = [("ok", true), ("removed", removed)].into_iter().collect();
    Ok(answer.into())
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    remove_item(&scope(&call, &input), given(&input, "name")).await
}

async fn bot_list(call: Call, input: Value) -> Result<Value, Error> {
    bots::get(&call, given(&input, "botId")).await?;
    Ok(items::list(&Scope::new(&call, None), None).await?.into())
}

/// Refuses a member who may not change the bot. Its items are those of the vault its Space uses.
async fn changeable(call: &Call, input: &Value) -> Result<(), Error> {
    let bot = bots::get(call, given(input, "botId")).await?;
    assert_changeable(&call.db, &call.actor, &bot.id).await
}

async fn bot_put(call: Call, input: Value) -> Result<Value, Error> {
    changeable(&call, &input).await?;
    save_item(&Scope::new(&call, None), &input).await
}

async fn bot_remove(call: Call, input: Value) -> Result<Value, Error> {
    changeable(&call, &input).await?;
    remove_item(&Scope::new(&call, None), given(&input, "name")).await
}

/// A command item as the Space variable it replaced, for callers that know only those. It is
/// addressed by its name in the vault.
fn shown(name: &str, created: Timestamp, updated: Timestamp) -> Value {
    let variable: Object = [
        ("id", name.into()),
        ("name", variable(name)),
        ("createdAt", created.iso()),
        ("updatedAt", updated.iso()),
    ]
    .into_iter()
    .collect();
    variable.into()
}

/// The command items of the vault the Space uses, for an owner of the Space.
async fn commands(call: &Call) -> Result<Vec<(String, Timestamp, Timestamp)>, Error> {
    if !space_owner(call).await? {
        return Err(owner_required());
    }
    let own = Scope::new(call, None).holder(&call.db).await? == Holder::Space;
    let sql = r#"SELECT "name", "createdAt", "updatedAt", "auth" FROM "vault_credentials"
        WHERE "userId" = $1 AND "spaceId" IS NOT DISTINCT FROM $2 ORDER BY "name""#;
    let space = own.then_some(&call.actor.space_id);
    let params: [&dyn Param; 2] = [&call.actor.user_id, &space];
    let mut found = Vec::new();
    for row in call.db.rows(sql, &params).await? {
        let auth: serde_json::Value = row.try_get(3)?;
        let auth = destination::auth(&call.services, &auth.into());
        if auth.is_some_and(|auth| kind(&auth) == "command") {
            found.push((row.try_get(0)?, row.try_get(1)?, row.try_get(2)?));
        }
    }
    Ok(found)
}

async fn variables(call: Call, _: Value) -> Result<Value, Error> {
    let mut listed: Vec<Value> = Vec::new();
    for (name, created, updated) in commands(&call).await? {
        if is_exported(&call.services, &variable(&name)) {
            listed.push(shown(&name, created, updated));
        }
    }
    Ok(listed.into())
}

/// A name a new item can have.
fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|first: char| first.is_ascii_lowercase())
        && name
            .bytes()
            .all(|one| matches!(one, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

async fn put_variable(call: Call, input: Value) -> Result<Value, Error> {
    let wanted = given(&input, "name");
    let saved = commands(&call).await?;
    let saved = saved.into_iter().map(|(name, ..)| name);
    let mut saved = saved.filter(|name| variable(name) == wanted);
    let name = saved.next().unwrap_or_else(|| wanted.to_lowercase());
    if !is_name(&name) {
        let message = "Variable names must start with a letter";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    let auth: Object = [("type", "command")].into_iter().collect();
    let save = Save {
        scope: &Scope::new(&call, None),
        place: Place {
            name: &name,
            origin: "",
            auth: &auth.into(),
        },
        value: given(&input, "value"),
        labels: &Labels::default(),
        new: false,
        import: None,
        asked: None,
        provided: None,
    };
    let saved = save.store().await.map_err(Refusal::into_error)?;
    Ok(shown(&name, saved.created, saved.updated))
}

async fn remove_variable(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "id");
    if !commands(&call).await?.iter().any(|(name, ..)| name == id) {
        return Err(Refused::new("NOT_FOUND", 404, "Not Found").into());
    }
    items::remove(&Scope::new(&call, None), id).await?;
    Ok(super::ok())
}
