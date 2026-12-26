//! Empties a chat. Mirrors `clearThread` in `packages/db/src/threads/events.ts`.

use rakazo_contract::value::Object;
use rakazo_core::failure::Failure;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::target::{Chat, Target};
use super::{Event, append, locking};
use crate::artifacts::{SCREENSHOTS, discard};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::stop::{Which, end, ids, release_computers};

/// The chat as it is found.
struct Found {
    /// The place of its next message.
    next: i32,
    user: String,
}

/// Holds the chat until the transaction ends.
async fn hold(
    call: &Call,
    tx: &Transaction,
    target: &Target,
    member: Option<&str>,
) -> Result<Found, Error> {
    let space = &call.actor.space_id;
    let (column, id) = match &target.chat {
        Chat::Group { id, .. } => {
            // The group goes before its chat, as everywhere.
            let sql = r#"SELECT "id" FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2 FOR NO KEY UPDATE"#;
            tx.execute(sql, &[id, space]).await?;
            ("groupId", id)
        }
        Chat::Bot(bot) if member.is_some() => ("memberBotId", &bot.id),
        Chat::Bot(bot) => ("botId", &bot.id),
    };
    let sql = format!(
        r#"SELECT "nextMessageSeq", "userId" FROM "threads" WHERE "id" = $1 AND "spaceId" = $2
            AND "{column}" = $3 AND "memberUserId" IS NOT DISTINCT FROM $4 FOR UPDATE"#
    );
    let params: [&dyn Param; 4] = [&target.thread, space, id, &member];
    let row = tx.first(&sql, &params).await?;
    // One beside a message goes with that message instead.
    let row = row.ok_or_else(|| Failure::new("No chat of its own to clear"))?;
    Ok(Found {
        next: row.try_get(0)?,
        user: row.try_get(1)?,
    })
}

/// Deletes everything said and done in the chat, in those beside its messages and in those of the
/// helpers its bots started, and ends the work that goes on there. `member` is whose own chat with
/// the bot it is.
pub async fn clear(call: &Call, target: &Target, member: Option<&str>) -> Result<(), Error> {
    let (space, thread) = (&call.actor.space_id, &target.thread);
    let first = target.first_bot()?;
    let is_group = matches!(target.chat, Chat::Group { .. });
    let tx = call.db.begin(locking()).await?;
    let found = hold(call, &tx, target, member).await?;
    forget_reads(&tx, thread, found.next).await?;
    let sql = r#"SELECT side."id" FROM "threads" AS side
        JOIN "messages" AS anchor ON anchor."id" = side."sideChatOfMessageId" WHERE anchor."threadId" = $1"#;
    let mut chats = vec![thread.clone()];
    for row in tx.rows(sql, &[thread]).await? {
        chats.push(row.try_get(0)?);
    }
    let now = Timestamp::now();
    let work = Which {
        chats: Some(&chats),
        ..Which::default()
    };
    let ended = ids(&end(call, &tx, work, now).await?);
    release_computers(&tx, &ended).await?;
    // Found before the cards that lead to them are gone. Those of other chats stay.
    let sql = r#"SELECT "id" FROM "threads" AS helper WHERE "spaceId" = $1 AND (EXISTS (SELECT 1 FROM "runs" AS run
            JOIN "messages" AS card ON card."id" = run."sourceMessageId"
            WHERE run."threadId" = helper."id" AND run."trigger" = 'helper' AND card."threadId" = ANY($2))
        OR "helperBotId" = $3 AND NOT EXISTS (SELECT 1 FROM "runs" WHERE "threadId" = helper."id"))"#;
    let of_bot = (!is_group).then_some(first);
    let mut helpers: Vec<String> = Vec::new();
    for row in tx.rows(sql, &[space, &chats, &of_bot]).await? {
        helpers.push(row.try_get(0)?);
    }
    let mut cleared = chats;
    cleared.extend(helpers.iter().cloned());
    // The pictures that replies kept go with them.
    let sql = format!(
        r#"DELETE FROM "artifacts" WHERE "spaceId" = $1 AND "mimeType" IN ({SCREENSHOTS}) AND "runId" IN (
            SELECT "runId" FROM "messages" WHERE "threadId" = ANY($2)) RETURNING "storageKey""#
    );
    let mut files: Vec<String> = Vec::new();
    for row in tx.rows(&sql, &[space, &cleared]).await? {
        files.push(row.try_get(0)?);
    }
    // The chats beside its messages go with those.
    let sql = r#"DELETE FROM "messages" WHERE "threadId" = $1 OR "threadId" = ANY($2)"#;
    tx.execute(sql, &[thread, &helpers]).await?;
    let sql = r#"DELETE FROM "events" WHERE "threadId" = ANY($1)"#;
    tx.execute(sql, &[&cleared]).await?;
    let sql = r#"UPDATE "threads" SET "historyCompactionSummary" = NULL,
            "historyCompactionGeneration" = "historyCompactionGeneration" + 1
        WHERE "id" = ANY($1) AND "historyCompactionSummary" IS NOT NULL"#;
    tx.execute(sql, &[&helpers]).await?;
    // Places are not given again, so what was deleted counts as summed up already.
    let sql = r#"UPDATE "threads" SET "historyCompactionSummary" = NULL,
            "historyCompactionGeneration" = "historyCompactionGeneration" + 1,
            "historyCompactedUpToSeq" = CASE WHEN "nextMessageSeq" > 0 THEN "nextMessageSeq" - 1
                ELSE "historyCompactedUpToSeq" END
        WHERE "id" = $1"#;
    tx.execute(sql, &[thread]).await?;
    let (sql, id) = match &target.chat {
        Chat::Group { id, .. } => (
            r#"UPDATE "chat_groups" SET "updatedAt" = $2 WHERE "id" = $1"#,
            id,
        ),
        Chat::Bot(bot) => (
            r#"UPDATE "bots" SET "updatedAt" = $2 WHERE "id" = $1"#,
            &bot.id,
        ),
    };
    tx.execute(sql, &[id, &now]).await?;
    let event = Event {
        space_id: space,
        thread_id: thread,
        bot_id: first,
        run_id: None,
        kind: "thread.cleared",
        payload: Object::default(),
    };
    let event = append(&call.services.db, &tx, event).await?;
    tx.commit().await?;

    let signals = &call.services.signals;
    signals.thread_changed(thread, event);
    if !ended.is_empty() {
        signals.space_changed(space, "runs");
    }
    if !is_group {
        signals.calls_changed(&found.user);
    }
    for file in &files {
        // Nothing leads to one that stays.
        let _ = discard(call, file).await;
    }
    Ok(())
}

/// Nobody has anything left to read. What they chose for the chat stays.
async fn forget_reads(tx: &Transaction, thread: &str, next: i32) -> Result<(), Error> {
    let everyone = tx
        .elevate("clear every member's read state for a cleared chat")
        .await?;
    let sql = r#"DELETE FROM "thread_reads" WHERE "threadId" = $1 AND "snoozedUntil" IS NULL AND "muted" IS NULL"#;
    everyone.execute(sql, &[&thread]).await?;
    let sql =
        r#"UPDATE "thread_reads" SET "unread" = false, "lastReadSeq" = $2 WHERE "threadId" = $1"#;
    everyone.execute(sql, &[&thread, &(next - 1)]).await?;
    everyone.restore().await?;
    Ok(())
}
