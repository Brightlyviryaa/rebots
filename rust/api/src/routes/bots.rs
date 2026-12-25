//! What a bot's page shows apart from the bot. Mirrors `apps/api/src/routes/bot-details.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;
use uuid::Uuid;

use crate::bots;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 2] = procedures![
    "bots/browserEgress" => browser_egress,
    "bots/clearBrowserEgress" => clear_browser_egress,
];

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
