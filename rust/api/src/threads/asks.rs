//! Cards that ask something, and whether what a person types next answers one. Mirrors
//! `eligibleWaitingTextQuestion` in `packages/db/src/threads/thread-ask.ts`.

use rakazo_contract::value::Value;
use rakazo_db::content::RowRef;
use rakazo_db::content::history_text::recorded_speech;
use rakazo_db::content::models::TASK;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::blocks::{asks_secret, checked, kind};
use super::messages::{COLUMNS, Message, Reader};
use crate::rpc::Services;
use crate::rpc::error::Error;

/// How many of a run's newest messages may hold its card.
const SCAN: i64 = 50;

/// Whether a card asks to allow an action, with the choices that takes.
pub fn asks_approval(block: &Value) -> bool {
    let actions = block.at("actions").as_array().unwrap_or_default();
    let named = |id: &str| {
        let mut actions = actions.iter();
        actions.any(|action| action.at("id").as_str() == Some(id))
    };
    let known = |action: &Value| {
        let id = action.at("id").as_str();
        matches!(id, Some("allow" | "always" | "deny"))
    };
    let approval = block.at("approvalEffectId").is_truthy();
    approval && named("allow") && named("deny") && actions.iter().all(known)
}

fn takes_text(ask: &Value) -> bool {
    !asks_approval(ask) && !asks_secret(ask)
}

/// Whether nobody answered the card yet.
pub fn is_open(block: &Value) -> bool {
    kind(block) == Some("ask") && block.at("status").as_str() != Some("answered")
}

/// The first open card among blocks that this release can read, with its place. A block beside it
/// that it cannot read does not hide the card.
pub fn pending(services: &Services, blocks: &[Value]) -> Option<(usize, Value)> {
    let mut open = blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| is_open(block));
    open.find_map(|(at, block)| {
        let card = checked(services, std::slice::from_ref(block))?.pop()?;
        Some((at, card))
    })
}

/// How a person came to write what may answer a card.
#[derive(Clone, Copy, Default)]
pub struct Typed<'a> {
    /// Their message, where it is in the chat already.
    pub before: Option<i32>,
    /// The message it replies to. A reply to the card itself answers it whatever came since.
    pub replies_to: Option<&'a str>,
}

/// The message with the card that a run waits on, where typed text can answer it.
pub async fn question(
    db: &impl Queries,
    reader: &Reader<'_>,
    run: &str,
) -> Result<Option<String>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m
        WHERE m."threadId" = $1 AND m."runId" = $2 AND m."role" = 'bot' ORDER BY m."seq" DESC LIMIT $3"#
    );
    let messages = Message::all(db, reader, &sql, &[&reader.thread, &run, &SCAN]).await?;
    let found = messages.into_iter().find_map(|message| {
        let (_, ask) = pending(reader.services, &message.blocks.all)?;
        Some((message.id, ask))
    });
    let found = found.filter(|(_, ask)| takes_text(ask));
    Ok(found.map(|(message, _)| message))
}

/// The message with the question that what a person typed answers: nothing of the conversation has
/// passed it since.
pub async fn answered(
    db: &impl Queries,
    reader: &Reader<'_>,
    run: &str,
    typed: Typed<'_>,
) -> Result<Option<String>, Error> {
    let Some(asked) = question(db, reader, run).await? else {
        return Ok(None);
    };
    if typed.replies_to == Some(&asked) {
        return Ok(Some(asked));
    }
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m
        WHERE m."threadId" = $1 AND m."seq" < $2 ORDER BY m."seq" DESC LIMIT 1"#
    );
    let mut before = typed.before.unwrap_or(i32::MAX);
    let is_reply = typed.replies_to.is_some();
    let mut notice = is_reply;
    loop {
        let latest = Message::all(db, reader, &sql, &[&reader.thread, &before]).await?;
        let Some(latest) = latest.into_iter().next() else {
            return Ok(None);
        };
        if latest.id == asked {
            return Ok(Some(asked));
        }
        if !latest.blocks.intact {
            return Ok(None);
        }
        before = latest.seq;
        // One word to another bot that this one waits is no reply.
        if !notice && is_status(reader.services, &latest, run) {
            notice = true;
            continue;
        }
        let passed = is_recording(db, reader, &latest, run).await?
            || latest.reaction().is_some()
            || !is_reply && waits_on_another(db, reader, &latest).await?;
        if !passed {
            return Ok(None);
        }
    }
}

fn is_status(services: &Services, message: &Message, run: &str) -> bool {
    if message.role != "bot" || message.run.as_deref() != Some(run) || message.blocks.all.len() != 1
    {
        return false;
    }
    let blocks = message.blocks.checked(services).unwrap_or_default();
    let block = blocks.first();
    block.is_some_and(|block| {
        kind(block) == Some("bot_message_sent") && block.at("intent").as_str() == Some("status")
    })
}

/// Whether the message belongs to a recording: its transcript, or what a bot made of it.
async fn is_recording(
    db: &impl Queries,
    reader: &Reader<'_>,
    message: &Message,
    waiting: &str,
) -> Result<bool, Error> {
    let blocks = &message.blocks.all;
    if message.role == "user" {
        return Ok(match blocks.as_slice() {
            [block] if kind(block) == Some("text") => {
                let text = block.at("text").as_str();
                text.and_then(recorded_speech).is_some()
            }
            _ => false,
        });
    }
    let run = message.run.as_deref().filter(|run| !run.is_empty());
    let Some(run) = run.filter(|run| message.role == "bot" && *run != waiting) else {
        return Ok(false);
    };
    if !blocks.iter().all(|block| kind(block) == Some("text")) {
        return Ok(false);
    }
    let sql = r#"SELECT task."id", task."spaceId", task."threadId", task."prompt" FROM "runs" AS run
        JOIN "tasks" AS task ON task."id" = run."taskId" WHERE run."id" = $1"#;
    let Some(row) = db.first(sql, &[&run]).await? else {
        return Ok(false);
    };
    let (id, space): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let at = RowRef {
        id: &id,
        owner: row.try_get(2)?,
        space_id: Some(&space),
    };
    let vault = reader.services.db.vault();
    let prompt = vault
        .open_text(&TASK, &at, "prompt", row.try_get(3)?)
        .await?;
    Ok(recorded_speech(&prompt).is_some())
}

/// Whether the message is only a question to another member of the group: the reader never answers
/// it, so it is no conversation that moved past their own card.
async fn waits_on_another(
    db: &impl Queries,
    reader: &Reader<'_>,
    message: &Message,
) -> Result<bool, Error> {
    let blocks = &message.blocks.all;
    let questions = |block: &Value| kind(block) == Some("ask") && takes_text(block);
    let run = message.run.as_deref().filter(|run| !run.is_empty());
    let Some(run) = run.filter(|_| message.role == "bot") else {
        return Ok(false);
    };
    if !blocks.iter().all(questions) || !blocks.iter().any(is_open) {
        return Ok(false);
    }
    let sql = r#"SELECT 1 FROM "runs"
        WHERE "id" = $1 AND "spaceId" = $2 AND "status" = 'waiting_input' AND "userId" <> $3"#;
    let params: [&dyn Param; 3] = [&run, &reader.space, &reader.viewer];
    Ok(db.first(sql, &params).await?.is_some())
}
