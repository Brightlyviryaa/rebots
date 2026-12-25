//! Tries a failed reply again. Mirrors `apps/api/src/threads/thread-retry.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::columns::Columns;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::{EVENT, TASK};
use rakazo_db::query::{Queries, retry_conflicts};
use rakazo_db::value::Param;

use super::blocks::present;
use super::messages::Reader;
use super::target::{Chat, Target};
use super::{Event, append, group, hold, locking};
use crate::bots::teaching;
use crate::roster::ACTIVE;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, Queued};
use crate::spaces::assert_works;
use crate::stored::StoredShape;

const PAYLOAD: StoredShape<'static> = StoredShape {
    table: "events",
    name: "payload",
    shape: "",
};

/// A run that ended.
pub struct Ended<'a> {
    pub id: &'a str,
    pub bot: &'a str,
    pub user: &'a str,
    pub status: &'a str,
    pub trigger: &'a str,
    pub source: Option<&'a str>,
}

/// Whether the worker confirmed that the failure can start a fresh reply.
async fn may_help(db: &impl Queries, reader: &Reader<'_>, run: &str) -> Result<bool, Error> {
    let sql = r#"SELECT "id", "payload" FROM "events"
        WHERE "threadId" = $1 AND "runId" = $2 AND "type" = 'run.failed' ORDER BY "seq" DESC LIMIT 1"#;
    let Some(row) = db.first(sql, &[&reader.thread, &run]).await? else {
        return Ok(false);
    };
    let id: String = row.try_get(0)?;
    let at = RowRef {
        id: &id,
        owner: reader.thread,
        space_id: Some(reader.space),
    };
    let vault = reader.services.db.vault();
    let payload = vault
        .open_json(&EVENT, &at, "payload", row.try_get(1)?)
        .await?;
    let payload = Value::from(payload);
    let retryable = payload
        .as_object()
        .and_then(|_| match payload.at("retryable") {
            Value::Bool(retryable) => Some(*retryable),
            Value::Undefined => Some(false),
            _ => None,
        });
    Ok(retryable.ok_or_else(|| PAYLOAD.refused(&id))?)
}

/// Whether the reader can have the reply again: it was theirs, it is still the latest they asked
/// for, and the bot is free.
pub async fn is_open(
    db: &impl Queries,
    reader: &Reader<'_>,
    run: &Ended<'_>,
) -> Result<bool, Error> {
    let Some(source) = run.source.filter(|source| !source.is_empty()) else {
        return Ok(false);
    };
    if run.user != reader.viewer || run.status != "failed" {
        return Ok(false);
    }
    if !may_help(db, reader, run.id).await? || run.trigger != "user" {
        return Ok(false);
    }
    // A saved update from another bot carries no work, so it replaces nothing.
    let sql = format!(
        r#"SELECT 1 FROM "messages" AS source
        WHERE source."id" = $1 AND source."threadId" = $2 AND source."role" = 'user' AND source."authorUserId" = $3
            AND NOT EXISTS (SELECT 1 FROM "messages" AS newer
                WHERE newer."threadId" = $2 AND newer."role" = 'user' AND newer."seq" > source."seq"
                    AND NOT (newer."runId" IS NULL AND newer."authorUserId" IS NULL
                        AND newer."blocks" @> '[{{"kind":"bot_message_received"}}]'))
            AND NOT EXISTS (SELECT 1 FROM "runs" AS busy
                WHERE busy."threadId" = $2 AND busy."botId" = $4 AND busy."status" IN {ACTIVE})"#
    );
    let params: [&dyn Param; 4] = [&source, &reader.thread, &reader.viewer, &run.bot];
    Ok(db.first(&sql, &params).await?.is_some())
}

fn stale() -> Error {
    ClientError::new(Kind::Conflict, "This reply can no longer be retried.").into()
}

/// The run that tries again.
struct Again {
    run: String,
    /// Whether it waits to be started.
    waits: bool,
    /// Its event, when it is new.
    seq: Option<i32>,
}

async fn start(call: &Call, target: &Target, failed: &str) -> Result<Again, Error> {
    let reader = Reader::of(call, &target.thread);
    let tx = call.db.begin(locking()).await?;
    assert_works(&tx, reader.space).await?;
    let members = match &target.chat {
        Chat::Bot(_) => None,
        Chat::Group { id, .. } => Some(group::members(&tx, &reader, id).await?),
    };
    let left = |bot: &String| {
        let members = members.as_ref();
        members.is_some_and(|members| !members.contains(bot))
    };
    hold(&tx, reader.thread).await?;
    let sql = r#"SELECT "id", "botId", "status", "threadId" = $2 AND "userId" = $3
        FROM "runs" WHERE "retryOfRunId" = $1"#;
    let params: [&dyn Param; 3] = [&failed, &reader.thread, &reader.viewer];
    if let Some(row) = tx.first(sql, &params).await? {
        let is_own: bool = row.try_get(3)?;
        if !is_own {
            return Err(Error::Missing);
        }
        let status: &str = row.try_get(2)?;
        if status == "cancelled" || left(&row.try_get(1)?) {
            return Err(stale());
        }
        return Ok(Again {
            run: row.try_get(0)?,
            waits: matches!(status, "queued" | "waiting_takeover"),
            seq: None,
        });
    }
    let sql = r#"SELECT run."botId", run."userId", run."status", run."trigger", run."sourceMessageId",
            run."groupReplyOptional", run."modelPinned", run."modelProvider", run."modelId", run."thinkingLevel",
            task."id", task."spaceId", task."threadId", task."prompt"
        FROM "runs" AS run JOIN "tasks" AS task ON task."id" = run."taskId"
        WHERE run."id" = $1 AND run."spaceId" = $2 AND run."threadId" = $3"#;
    let params: [&dyn Param; 3] = [&failed, &reader.space, &reader.thread];
    let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    let bot: String = row.try_get(0)?;
    if left(&bot) {
        return Err(stale());
    }
    let (trigger, source): (String, Option<String>) = (row.try_get(3)?, row.try_get(4)?);
    let ended = Ended {
        id: failed,
        bot: &bot,
        user: row.try_get(1)?,
        status: row.try_get(2)?,
        trigger: &trigger,
        source: source.as_deref(),
    };
    if !is_open(&tx, &reader, &ended).await? {
        return Err(stale());
    }
    if members.is_none() {
        teaching::assert_over(&tx, &call.actor, &bot).await?;
    }
    let (task, space): (String, String) = (row.try_get(10)?, row.try_get(11)?);
    let at = RowRef {
        id: &task,
        owner: row.try_get(12)?,
        space_id: Some(&space),
    };
    let vault = call.services.db.vault();
    let prompt = vault.open_text(&TASK, &at, "prompt", row.try_get(13)?);
    let queued = Queued {
        bot: &bot,
        thread: reader.thread,
        user: reader.viewer,
        trigger: &trigger,
    };
    let mut more = Columns::default();
    let task = queued.task(call, &tx, prompt.await?, &more).await?;
    more.set("groupReplyOptional", row.try_get::<_, bool>(5)?);
    more.set("sourceMessageId", source.clone());
    more.set("retryOfRunId", failed.to_owned());
    if row.try_get(6)? {
        for (column, at) in [("modelProvider", 7), ("modelId", 8), ("thinkingLevel", 9)] {
            more.set(column, row.try_get::<_, Option<String>>(at)?);
        }
        more.set("modelPinned", true);
    }
    let run = queued.run(call, &tx, &task, &more).await?;
    let sql = r#"UPDATE "messages" SET "runId" = $3 WHERE "id" = $1 AND "runId" = $2"#;
    tx.execute(sql, &[&source, &failed, &run]).await?;
    if let Chat::Group { id, .. } = &target.chat {
        group::touch(&tx, id).await?;
    }
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: &bot,
        run_id: Some(&run),
        kind: "thread.meta",
        payload: present([("retryQueued", true.into())]),
    };
    let seq = append(&call.services.db, &tx, event).await?;
    tx.commit().await?;
    Ok(Again {
        run,
        waits: true,
        seq: Some(seq),
    })
}

/// Runs a failed reply again from the message that started it, once: asking again answers the same
/// run, and wakes it in case the first time was lost.
pub async fn again(call: &Call, target: &Target, failed: &str) -> Result<String, Error> {
    let again = retry_conflicts(|| start(call, target, failed)).await?;
    if again.waits {
        runs::wake(call, &again.run).await;
    }
    if let Some(seq) = again.seq {
        let signals = &call.services.signals;
        signals.thread_changed(&target.thread, seq);
        signals.space_changed(&call.actor.space_id, "runs");
    }
    Ok(again.run)
}
