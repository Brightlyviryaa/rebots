//! Chats a member linked from another app. Mirrors
//! `packages/db/src/spaces/external-conversations.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Scoped};
use rakazo_db::text::{stored, stored_json};
use rakazo_db::value::{Param, Timestamp};

use super::threads::answer_card;
use super::{given, text};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::blocks::{kind, present};
use crate::threads::messages::{self, COLUMNS, Message, Reader};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "externalConversations/answer" => answer,
    "externalConversations/asks" => asks,
    "externalConversations/botChoices" => bot_choices,
    "externalConversations/updatePolicy" => update_policy,
];

/// The thread of a chat the member linked, and what the chat is called.
async fn own(call: &Call, input: &Value) -> Result<(String, String), Error> {
    let actor = &call.actor;
    let sql = r#"SELECT thread."id", coalesce(held."displayName", bot."name")
        FROM "external_conversations" AS held
        JOIN "bots" AS bot ON bot."id" = held."botId"
        JOIN "threads" AS thread ON thread."externalConversationId" = held."id"
        WHERE held."id" = $1 AND held."spaceId" = $2 AND held."userId" = $3"#;
    let id = given(input, "externalConversationId");
    let params: [&dyn Param; 3] = [&id, &actor.space_id, &actor.user_id];
    let row = call.db.first(sql, &params).await?.ok_or(Error::Missing)?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

async fn answer(call: Call, input: Value) -> Result<Value, Error> {
    let (thread, _) = own(&call, &input).await?;
    answer_card(&call, &thread, &input).await
}

/// What the linking member still has to answer, which only they may read.
async fn asks(call: Call, input: Value) -> Result<Value, Error> {
    let (thread, title) = own(&call, &input).await?;
    let reader = Reader::of(&call, &thread);
    // A background helper's card sits under the message that started it.
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m JOIN "runs" AS run ON run."id" = m."runId"
        WHERE m."threadId" = $1 AND m."role" = 'bot' AND run."status" = 'waiting_input'
            AND (run."threadId" = $1 OR run."trigger" = 'helper' AND EXISTS (
                SELECT 1 FROM "messages" AS source
                WHERE source."id" = run."sourceMessageId" AND source."threadId" = $1))
        ORDER BY m."seq""#
    );
    let mut waiting = Message::all(&call.db, &reader, &sql, &[&thread]).await?;
    waiting.retain(|message| {
        let mut blocks = message.blocks.all.iter();
        blocks.any(|block| {
            kind(block) == Some("ask") && block.at("status").as_str() != Some("answered")
        })
    });
    let shown = messages::shown(&call.db, &reader, waiting).await?;
    let answer = present([("title", Value::from(title)), ("messages", shown.into())]);
    Ok(answer.into())
}

/// The bots a chat can answer as: its linking member's own. Only one that came in through a
/// workspace that member connected can change bot, and those are keyed under the workspace.
async fn choices(call: &Call, db: &Scoped, id: &str) -> Result<Vec<Value>, Error> {
    let sql = r#"SELECT bot."id", bot."name" FROM "bots" AS bot
        WHERE bot."spaceId" = $2 AND bot."userId" = $3 AND bot."archivedAt" IS NULL
            AND EXISTS (SELECT 1 FROM "external_conversations" AS held
                JOIN "messaging_installations" AS installed
                    ON installed."provider" = held."provider"
                    AND installed."workspaceId" = held."workspaceId"
                    AND installed."spaceId" = $2 AND installed."userId" = $3
                WHERE held."id" = $1 AND held."spaceId" = $2 AND held."userId" = $3
                    AND starts_with(held."externalKey", installed."id" || ':'))
        ORDER BY bot."name", bot."id""#;
    let actor = &call.actor;
    let rows = db
        .rows(sql, &[&id, &actor.space_id, &actor.user_id])
        .await?;
    let mut choices = Vec::with_capacity(rows.len());
    for row in &rows {
        choices.push(present([("id", text(row, 0)?), ("name", text(row, 1)?)]).into());
    }
    Ok(choices)
}

async fn bot_choices(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "externalConversationId");
    Ok(choices(&call, &call.db, id).await?.into())
}

/// Every member sees the chat, but its policy decides when the bot acts with the linking member's
/// connection, so only that member changes it.
async fn update_policy(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "externalConversationId");
    let bot = input.at("botId").as_str();
    if let Some(bot) = bot {
        let choices = choices(&call, &call.db, id).await?;
        if !choices
            .iter()
            .any(|choice| choice.at("id").as_str() == Some(bot))
        {
            return Err(Error::Missing);
        }
    }
    let ambient = |policy: &Value| match policy.at("teamChatAmbientEnabled") {
        Value::Bool(on) => Some(*on),
        _ => None,
    };
    let rules = |policy: &Value| policy.at("teamChatRules").as_str().map(str::to_owned);
    let senders =
        |policy: &Value| serde_json::Value::from(policy.at("automatedSenderPolicies").clone());
    let before = input.at("previousPolicy");
    let is_checked = !before.is_undefined();
    let (user, space) = (&call.actor.user_id, &call.actor.space_id);
    let (kept_ambient, kept_rules, kept_senders) =
        (ambient(before), rules(before), senders(before));
    let new_rules = rules(&input).map(|rules| stored(&rules).into_owned());
    let policies = senders(&input);
    let policies = stored_json(&policies).into_owned();
    let sql = r#"UPDATE "external_conversations" SET "teamChatAmbientEnabled" = $4,
            "teamChatRules" = $5, "automatedSenderPolicies" = $6, "botId" = coalesce($7, "botId"),
            "updatedAt" = $8
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND (NOT $9
            OR "teamChatAmbientEnabled" IS NOT DISTINCT FROM $10
            AND "teamChatRules" IS NOT DISTINCT FROM $11 AND "automatedSenderPolicies" = $12)"#;
    let (on, now) = (ambient(&input), Timestamp::now());
    let params: [&dyn Param; 12] = [
        &id,
        space,
        user,
        &on,
        &new_rules,
        &policies,
        &bot,
        &now,
        &is_checked,
        &kept_ambient,
        &kept_rules,
        &kept_senders,
    ];
    if call.db.execute(sql, &params).await? == 0 {
        let sql = r#"SELECT 1 FROM "external_conversations"
            WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
        if is_checked && call.db.first(sql, &[&id, space, user]).await?.is_some() {
            let changed = "This conversation changed. Reload its settings.";
            return Err(ClientError::new(Kind::Conflict, changed).into());
        }
        return Err(Error::Missing);
    }
    let kept = [
        "teamChatAmbientEnabled",
        "teamChatRules",
        "automatedSenderPolicies",
    ];
    Ok(present(kept.map(|name| (name, input.at(name).clone()))).into())
}
