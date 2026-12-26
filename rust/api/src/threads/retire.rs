//! Ends a run that waits for an answer once its person writes about something else. Mirrors
//! `retireWaitingQuestionInTransaction` in `packages/db/src/threads/thread-ask.ts`.

use rakazo_contract::value::Value;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::answer::{settled, updated};
use super::asks::is_open;
use super::blocks::present;
use super::messages::Reader;
use super::write::Row;
use super::{Event, append};
use crate::roster::ACTIVE;
use crate::rpc::error::Error;
use crate::runs::ended::{forget_secrets, forget_turns};

/// Whether only a click or a secret settles the card.
fn is_guarded(card: &Value) -> bool {
    card.at("input").as_str() == Some("secret") || card.at("approvalEffectId").is_truthy()
}

/// Ends the bot's run with `text` as the answer to all it asks, unless it asks for a decision or a
/// secret. The caller holds the chat, and `message` is what the person wrote there.
pub async fn retire(
    tx: &Transaction,
    reader: &Reader<'_>,
    (bot, run): (&str, &str),
    text: &str,
    message: &str,
) -> Result<(), Error> {
    // Nothing else ends the run from here on.
    let sql = r#"SELECT "taskId", "trigger", "createdAt" FROM "runs" WHERE "id" = $1 AND "spaceId" = $2
        AND "threadId" = $3 AND "botId" = $4 AND "status" = 'waiting_input' FOR UPDATE"#;
    let place: [&dyn Param; 4] = [&run, &reader.space, &reader.thread, &bot];
    let Some(row) = tx.first(sql, &place).await? else {
        return Ok(());
    };
    let of_run = r#"m."runId" = $2 AND m."role" = 'bot'"#;
    let mut asked = Vec::new();
    for found in Row::all(tx, reader, of_run, &[&run]).await? {
        let blocks = found.blocks(reader).all;
        let mut open = blocks.iter().filter(|block| is_open(block)).peekable();
        if open.peek().is_some() {
            if open.any(is_guarded) {
                return Ok(());
            }
            asked.push(found);
        }
    }
    if asked.is_empty() {
        return Ok(());
    }
    for found in asked {
        let id = found.id.clone();
        let answered = |_, block: &Value| {
            let is_open = is_open(block);
            is_open.then(|| settled(block, text, Some(message)))?
        };
        if let Some(blocks) = found.change(tx, reader, answered).await? {
            updated(tx, reader, bot, run, &id, blocks).await?;
        }
    }
    let now = Timestamp::now();
    let sql = r#"UPDATE "runs" SET "status" = 'cancelled', "completedAt" = $2, "checkpoint" = NULL,
        "leaseOwner" = NULL, "leaseExpiresAt" = NULL, "updatedAt" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&run, &now]).await?;
    let ended = [run.to_owned()];
    forget_turns(tx, &ended).await?;
    forget_secrets(tx, &ended).await?;
    let sql = r#"UPDATE "attempts" SET "status" = 'cancelled', "finishedAt" = $2
        WHERE "runId" = $1 AND "status" = 'waiting_input'"#;
    tx.execute(sql, &[&run, &now]).await?;
    let sql = format!(
        r#"UPDATE "tasks" AS task SET "status" = 'cancelled', "updatedAt" = $2 WHERE task."id" = $1
        AND NOT EXISTS (SELECT 1 FROM "runs" WHERE "taskId" = task."id" AND "status" IN {ACTIVE})"#
    );
    let task: String = row.try_get(0)?;
    tx.execute(&sql, &[&task, &now]).await?;
    let (trigger, created): (String, Timestamp) = (row.try_get(1)?, row.try_get(2)?);
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: bot,
        run_id: Some(run),
        kind: "run.cancelled",
        payload: present([
            ("trigger", trigger.into()),
            ("runCreatedAt", created.iso().into()),
            ("completedAt", now.iso().into()),
        ]),
    };
    append(&reader.services.db, tx, event).await?;
    Ok(())
}
