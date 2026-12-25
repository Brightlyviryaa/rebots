//! The key others start a bot's routines with. Mirrors the webhook keys of
//! `apps/api/src/routes/bots.ts` and `storeBotWebhookKey` in
//! `packages/adapters/src/routines/triggers.ts`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::random;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Param, Timestamp};

use super::super::given;
use crate::auth::audit::{self, Event};
use crate::auth::confirmation;
use crate::bots::{self, Bot};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "bots/ensureWebhookSecret" => ensure,
    "bots/revealWebhookSecret" => reveal,
    "bots/rotateWebhookSecret" => rotate,
];

fn path(bot: &Bot) -> String {
    format!("/api/v1/bots/{}/webhook", bot.id)
}

fn configured(bot: &Bot, secret: Option<String>) -> Value {
    let secret = secret.map(|secret| ("secret", secret.into()));
    let rest = [
        ("path", path(bot).into()),
        ("webhookConfigured", Value::Bool(true)),
    ];
    let answer: Object = secret.into_iter().chain(rest).collect();
    answer.into()
}

/// The bot's own record of its key, as it is now.
async fn current(call: &Call, bot: &Bot) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "webhookSecretId" FROM "bots" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&bot.id]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?.flatten())
}

/// Gives the bot a new key. One it already has is kept unless this replaces it, and of two
/// requests at once only one saves its key.
async fn store(call: &Call, bot: &Bot, replace: bool) -> Result<Option<String>, Error> {
    if !replace && current(call, bot).await?.is_some() {
        return Ok(None);
    }
    let space = &call.actor.space_id;
    let secret = URL_SAFE_NO_PAD.encode(random::bytes::<32>()?);
    let id = hex::encode(random::bytes::<12>()?);
    let sealed = call.services.sealer.seal(&secret, &id).await?;
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"SELECT "webhookSecretId" FROM "bots" WHERE "id" = $1 FOR UPDATE"#;
    let Some(row) = tx.first(sql, &[&bot.id]).await? else {
        return Ok(None);
    };
    let before: Option<String> = row.try_get(0)?;
    if before.is_some() && !replace {
        return Ok(None);
    }
    let now = Timestamp::now();
    let sql = r#"INSERT INTO "secrets" ("id", "userId", "spaceId", "kind", "ciphertext", "createdAt")
        VALUES ($1, $2, $3, 'webhook', $4, $5)"#;
    let params: [&dyn Param; 5] = [&id, &bot.user_id, space, &sealed, &now];
    tx.execute(sql, &params).await?;
    let sql = r#"UPDATE "bots" SET "webhookSecretId" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
    tx.execute(sql, &[&bot.id, &id, &now]).await?;
    if let Some(before) = before {
        let sql = r#"DELETE FROM "secrets"
            WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "kind" = 'webhook'"#;
        tx.execute(sql, &[&before, space, &bot.user_id]).await?;
    }
    tx.commit().await?;
    Ok(Some(secret))
}

async fn record(call: &Call, name: &'static str, procedure: &str, bot: &Bot) {
    let metadata = [
        ("procedure", procedure),
        ("kind", "webhook"),
        ("botId", &bot.id),
    ];
    let metadata = metadata.map(|(name, value)| (name.to_owned(), value.into()));
    let event = Event {
        name,
        metadata: metadata.into_iter().collect(),
    };
    let (db, log) = (&call.services.db, &call.services.log);
    audit::record(db, log, &call.actor, &call.caller, &event).await;
}

fn missing() -> Error {
    ClientError::new(Kind::NotFound, "Not Found").into()
}

/// The bot, for its creator alone: webhook runs act as them.
async fn own(call: &Call, input: &Value) -> Result<Bot, Error> {
    let bot = bots::get(call, given(input, "botId")).await?;
    if bot.user_id == call.actor.user_id {
        Ok(bot)
    } else {
        Err(Refused::new("FORBIDDEN", 403, "Forbidden").into())
    }
}

async fn rotate(call: Call, input: Value) -> Result<Value, Error> {
    let bot = own(&call, &input).await?;
    let secret = store(&call, &bot, true).await?.ok_or_else(missing)?;
    Ok(configured(&bot, Some(secret)))
}

/// Gives the bot a key unless it has one. Any member can add a webhook to their routine on a bot
/// that has a key; only making one is the creator's.
async fn ensure(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, given(&input, "botId")).await?;
    if bot.user_id != call.actor.user_id {
        if current(&call, &bot).await?.is_some() {
            return Ok(configured(&bot, None));
        }
        let message = "Only the bot's creator can set its webhook key.";
        return Err(ClientError::new(Kind::Forbidden, message).into());
    }
    let made = store(&call, &bot, false).await?;
    if made.is_some() {
        // Recorded here, so a call that keeps the key records nothing.
        record(
            &call,
            "credential.created",
            "bots.ensureWebhookSecret",
            &bot,
        )
        .await;
    } else if current(&call, &bot).await?.is_none() {
        // The bot was deleted while its key was made.
        return Err(missing());
    }
    Ok(configured(&bot, made))
}

async fn reveal(call: Call, input: Value) -> Result<Value, Error> {
    // Checked first, so another member never confirms who they are for nothing.
    let bot = own(&call, &input).await?;
    confirmation::require(&call).await?;
    let sql = r#"SELECT secret."id", secret."ciphertext" FROM "bots" AS bot
        JOIN "secrets" AS secret ON secret."id" = bot."webhookSecretId"
        WHERE bot."id" = $1 AND secret."userId" = $2 AND secret."spaceId" = $3 AND secret."kind" = 'webhook'"#;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let row = call.db.first(sql, &[&bot.id, user, space]).await?;
    let not_found = || Refused::new("NOT_FOUND", 404, "Webhook key not found");
    let row = row.ok_or_else(not_found)?;
    let id: String = row.try_get(0)?;
    let secret = call.services.sealer.open(row.try_get(1)?, &id).await?;
    // The key can change while this one is opened; never hand back one that was revoked.
    if current(&call, &bot).await? != Some(id) {
        return Err(Refused::new("CONFLICT", 409, "The webhook key just changed").into());
    }
    record(
        &call,
        "credential.revealed",
        "bots.revealWebhookSecret",
        &bot,
    )
    .await;
    let origin = call.services.site.inbound_origin.as_deref();
    let url = origin.map(|origin| ("url", format!("{origin}{}", path(&bot))));
    let answer = [("secret", secret)].into_iter().chain(url);
    Ok(answer.collect::<Object>().into())
}
