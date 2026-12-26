//! What a bot's page shows apart from the bot. Mirrors `apps/api/src/routes/bot-details.ts`.

mod email;
mod imports;
mod settings;
mod templates;
mod webhook_keys;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;
use uuid::Uuid;

use super::{given, ok, text};
use crate::auth::session::Actor;
use crate::bots::{self, archive, sharing};
use crate::inbox::GROUP_MIN;
use crate::roster::bots::{self as roster, Which};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub fn all() -> impl Iterator<Item = (&'static str, Handler)> {
    let own = PROCEDURES.into_iter().chain(email::PROCEDURES);
    let own = own.chain(imports::PROCEDURES);
    let own = own.chain(settings::PROCEDURES);
    let own = own.chain(templates::PROCEDURES);
    own.chain(webhook_keys::PROCEDURES)
}

const PROCEDURES: [(&str, Handler); 8] = procedures![
    "bots/archive" => archive,
    "bots/browserEgress" => browser_egress,
    "bots/clearBrowserEgress" => clear_browser_egress,
    "bots/get" => get,
    "bots/list" => list,
    "bots/listArchived" => list_archived,
    "bots/removePreview" => remove_preview,
    "bots/restore" => restore,
];

async fn archive(call: Call, input: Value) -> Result<Value, Error> {
    let bot = given(&input, "botId");
    archive::archive(&call, bot).await?;
    sharing::tell_of(&call, &[bot.to_owned()]).await?;
    Ok(ok())
}

async fn restore(call: Call, input: Value) -> Result<Value, Error> {
    let bot = given(&input, "botId");
    archive::restore(&call, bot).await?;
    sharing::tell_of(&call, &[bot.to_owned()]).await?;
    Ok(ok())
}

/// Whether the bot's websites can go through its owner's computer, and how they are set to.
async fn browser_egress(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, input.at("botId").as_str().unwrap_or_default()).await?;
    let answer = |available: bool, setting: Value| {
        let answer: Object = [("available", available.into()), ("setting", setting)]
            .into_iter()
            .collect();
        Ok(answer.into())
    };
    if bot.user_id != call.actor.user_id {
        return answer(false, Value::Null);
    }
    // A computer or Space that anyone else can use never reaches sites as the owner.
    let sql = r#"SELECT 1 FROM "bots" AS bot JOIN "computers" AS computer ON computer."id" = bot."computerId"
        WHERE bot."id" = $1 AND bot."userId" = $2 AND bot."archivedAt" IS NULL
            AND computer."userId" = $2 AND computer."scope" = 'dedicated'
            AND NOT EXISTS (SELECT 1 FROM "space_members" AS member
                WHERE member."spaceId" = bot."spaceId" AND member."userId" <> $2)"#;
    let available = call.services.site.browser_egress
        && call
            .db
            .first(sql, &[&bot.id, &bot.user_id])
            .await?
            .is_some();
    let procedure = call.services.contract.procedure("bots/browserEgress");
    let setting = procedure.and_then(|own| own.part(&["setting"], &bot.browser_egress));
    let Some(setting) = setting.filter(Value::is_truthy) else {
        return answer(available, Value::Null);
    };
    let system = call
        .services
        .db
        .system("check the bot owner's browser routing pairing");
    let sql = r#"SELECT 1 FROM "user_devices"
        WHERE "id" = $1 AND "userId" = $2 AND "kind" = 'computer' AND "revokedAt" IS NULL"#;
    let device = setting.at("deviceId").as_str().unwrap_or_default();
    let paired = system.first(sql, &[&device, &bot.user_id]).await?;
    answer(available, paired.map_or(Value::Null, |_| setting))
}

async fn clear_browser_egress(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, input.at("botId").as_str().unwrap_or_default()).await?;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    if bot.user_id != *user {
        let message = "Only the bot owner can set browser routing.";
        return Err(ClientError::new(Kind::Forbidden, message).into());
    }
    // Move the consent revision even if no route has been saved yet.
    let cleared = serde_json::json!({ "revision": Uuid::new_v4().to_string() });
    let sql = r#"UPDATE "bots" SET "browserEgress" = $4, "updatedAt" = $5
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
    let now = Timestamp::now();
    let changed = call
        .db
        .execute(sql, &[&bot.id, space, user, &cleared, &now])
        .await?;
    if changed == 0 {
        return Err(ClientError::new(Kind::NotFound, "Bot not found.").into());
    }
    call.services.signals.space_changed(space, "browserRouting");
    Ok(Value::Null)
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    Ok(Value::Array(roster::list(&call, Which::Active).await?))
}

async fn list_archived(call: Call, _: Value) -> Result<Value, Error> {
    Ok(Value::Array(roster::list(&call, Which::Archived).await?))
}

/// One bot with its settings. `Rpc::is_ported` leaves servers that send bots to meetings to the
/// TypeScript API; elsewhere only a finished meeting shows them.
async fn get(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "botId");
    let mut bot = shown(&call, id).await?;
    let sql = r#"SELECT 1 FROM "meeting_sessions"
        WHERE "spaceId" = $1 AND "userId" = $2 AND "botId" = $3 AND "status" = 'ready'"#;
    let Actor { user_id, space_id } = &call.actor;
    let met = call.db.first(sql, &[space_id, user_id, &id]).await?;
    bot.insert("meetingVoiceAvailable", false);
    bot.insert("meetingsEnabled", met.is_some());
    Ok(bot.into())
}

/// One bot as the member sees it, with its settings.
async fn shown(call: &Call, id: &str) -> Result<Object, Error> {
    let bots = roster::list(call, Which::Whole(id)).await?;
    match bots.into_iter().next() {
        Some(Value::Object(bot)) => Ok(bot),
        _ => Err(Error::Missing),
    }
}

/// The groups that would go with the bot, as they would be left with too few others.
async fn remove_preview(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::removable(&call, given(&input, "botId")).await?;
    let sql = r#"SELECT chat."id", chat."name" FROM "chat_groups" AS chat
        WHERE EXISTS (SELECT 1 FROM "chat_group_members" WHERE "groupId" = chat."id" AND "botId" = $1)
            AND (SELECT count(*) FROM "chat_group_members" AS member JOIN "bots" AS bot ON bot."id" = member."botId"
                WHERE member."groupId" = chat."id" AND member."botId" <> $1 AND bot."archivedAt" IS NULL) < $2
        ORDER BY chat."name", chat."id""#;
    let rows = call.db.rows(sql, &[&bot.id, &GROUP_MIN]).await?;
    let groups = rows.iter().map(|row| {
        let group: Object = [("id", text(row, 0)?), ("name", text(row, 1)?)]
            .into_iter()
            .collect();
        Ok(group.into())
    });
    Ok(Value::Array(groups.collect::<Result<_, Error>>()?))
}
