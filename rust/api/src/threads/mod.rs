//! What happens in a chat, in order. Mirrors `appendEventInTransaction` in
//! `packages/db/src/threads/events.ts`.

pub mod answer;
pub mod asks;
pub mod blocks;
pub mod cart;
pub mod clear;
pub mod diagnosis;
pub mod export;
pub mod follow_up;
pub mod group;
pub mod history_prompt;
pub mod live;
pub mod messages;
pub mod pages;
pub mod pictures;
pub mod pins;
pub mod point;
pub mod react;
pub mod reads;
pub mod replies;
pub mod retire;
pub mod retry;
pub mod send;
pub mod snapshot;
pub mod target;
pub mod tool_questions;
pub mod write;

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_db::Database;
use rakazo_db::content::models::{EVENT, MESSAGE};
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Options, Queries, THREAD_LOCK_TRANSACTION, Transaction};
use rakazo_db::row_id;
use rakazo_db::text::stored_json;
use rakazo_db::value::{Param, Timestamp};

use crate::auth::session::Actor;
use crate::rpc::Call;
use crate::rpc::error::Error;

pub struct Event<'a> {
    pub space_id: &'a str,
    pub thread_id: &'a str,
    pub bot_id: &'a str,
    /// The run it is of, which the caller found in this transaction.
    pub run_id: Option<&'a str>,
    pub kind: &'a str,
    pub payload: Object,
}

impl<'a> Event<'a> {
    /// One about a bot's message, which holds these blocks from now on.
    pub fn of_message(
        (space_id, thread_id, bot_id): (&'a str, &'a str, &'a str),
        kind: &'a str,
        (message, blocks): (&str, Vec<Value>),
    ) -> Self {
        let payload = [
            ("messageId", Value::from(message)),
            ("role", "bot".into()),
            ("blocks", blocks.into()),
        ];
        Self {
            space_id,
            thread_id,
            bot_id,
            run_id: None,
            kind,
            payload: payload.into_iter().collect(),
        }
    }
}

/// Refuses a chat of another member's.
pub async fn assert_visible(call: &Call, thread: &str) -> Result<(), Error> {
    match is_visible(&call.db, &call.actor, thread).await? {
        true => Ok(()),
        false => Err(Error::Missing),
    }
}

pub async fn is_visible(db: &impl Queries, actor: &Actor, thread: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "threads" WHERE "id" = $1 AND "spaceId" = $2
        AND "memberUserId" IS NOT NULL AND "memberUserId" <> $3"#;
    let params: [&dyn Param; 3] = [&thread, &actor.space_id, &actor.user_id];
    Ok(db.first(sql, &params).await?.is_none())
}

/// Adds an event, and answers its place in the chat. The chat stays locked until the transaction
/// ends, so that events commit in their order.
pub async fn append(db: &Database, tx: &Transaction, event: Event<'_>) -> Result<i32, Error> {
    add(db, tx, event, false).await
}

/// The same for what a run left behind, which may have been cancelled since.
pub async fn append_after_end(
    db: &Database,
    tx: &Transaction,
    event: Event<'_>,
) -> Result<i32, Error> {
    add(db, tx, event, true).await
}

async fn add(
    db: &Database,
    tx: &Transaction,
    event: Event<'_>,
    is_over: bool,
) -> Result<i32, Error> {
    let Event {
        space_id,
        thread_id,
        bot_id,
        run_id,
        kind,
        payload,
    } = event;
    let sql = r#"UPDATE "threads" SET "nextEventSeq" = "nextEventSeq" + 1 WHERE "id" = $1
        RETURNING "nextEventSeq" - 1"#;
    let row = tx.first(sql, &[&thread_id]).await?.ok_or_else(missing)?;
    let seq: i32 = row.try_get(0)?;
    let id = row_id::create()?;
    let at = RowRef {
        id: &id,
        owner: thread_id,
        space_id: Some(space_id),
    };
    // Sealing hides from the database what it does not take, so that goes first.
    let payload = serde_json::Value::from(Value::from(payload));
    let given = [("payload", Content::Json(stored_json(&payload).into_owned()))];
    let sealed = db.vault().seal(&EVENT, &at, Write::Create, &given).await?;
    let [(_, plain)] = given;
    let payload = sealed.values.into_iter().next().unwrap_or(plain);
    // A run that was cancelled meanwhile adds nothing more, except that it was.
    let sql = r#"INSERT INTO "events" ("id", "spaceId", "threadId", "botId", "seq", "type", "payload", "createdAt", "runId")
        SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9 WHERE $9::text IS NULL OR EXISTS (SELECT 1 FROM "runs"
            WHERE "id" = $9 AND ($10 OR ("status" = 'cancelled') = ($6 = 'run.cancelled')))"#;
    let now = Timestamp::now();
    let params: [&dyn Param; 10] = [
        &id, &space_id, &thread_id, &bot_id, &seq, &kind, &payload, &now, &run_id, &is_over,
    ];
    if tx.execute(sql, &params).await? == 0 {
        let message = "Run cannot write thread history";
        return Err(Failure::named("RunHistoryWriteError", message).into());
    }
    Ok(seq)
}

fn missing() -> Failure {
    Failure::new("Thread not found")
}

/// Keeps everyone else from changing the chat until the transaction ends.
pub async fn hold(tx: &Transaction, thread: &str) -> Result<(), Error> {
    let sql = r#"SELECT "id" FROM "threads" WHERE "id" = $1 FOR UPDATE"#;
    tx.execute(sql, &[&thread]).await?;
    Ok(())
}

/// Adds an event of the member's Space on its own, and tells the chat's readers.
pub async fn say(
    call: &Call,
    thread_id: &str,
    bot_id: &str,
    kind: &str,
    payload: Object,
) -> Result<(), Error> {
    let tx = call.db.begin(locking()).await?;
    let event = Event {
        space_id: &call.actor.space_id,
        thread_id,
        bot_id,
        run_id: None,
        kind,
        payload,
    };
    let seq = append(&call.services.db, &tx, event).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(thread_id, seq);
    Ok(())
}

/// A transaction that may wait for others to be done with the chat.
pub fn locking() -> Options {
    Options {
        budget: THREAD_LOCK_TRANSACTION,
        ..Options::default()
    }
}

/// What the server says in a chat by itself.
pub struct Note<'a> {
    pub thread_id: &'a str,
    pub bot_id: Option<&'a str>,
    pub role: &'a str,
    /// Whether it is new to everyone who reads the chat.
    pub unread: bool,
    pub blocks: Value,
}

/// Adds the note as the chat's next message, and answers its id.
pub async fn note(db: &Database, tx: &Transaction, note: Note<'_>) -> Result<String, Error> {
    let Note {
        thread_id,
        bot_id,
        role,
        unread,
        blocks,
    } = note;
    let sql = r#"UPDATE "threads" SET "nextMessageSeq" = "nextMessageSeq" + 1 WHERE "id" = $1
        RETURNING "nextMessageSeq" - 1, "spaceId""#;
    let row = tx.first(sql, &[&thread_id]).await?.ok_or(Error::Missing)?;
    let (seq, space_id): (i32, String) = (row.try_get(0)?, row.try_get(1)?);
    if unread {
        write::announce(tx, thread_id, &space_id, "", seq).await?;
    }
    let id = row_id::create()?;
    let at = RowRef {
        id: &id,
        owner: thread_id,
        space_id: Some(&space_id),
    };
    let given = [("blocks", Content::Json(blocks.into()))];
    let vault = db.vault();
    let sealed = vault.seal(&MESSAGE, &at, Write::Create, &given).await?;
    let [(_, plain)] = given;
    let blocks = sealed.values.into_iter().next().unwrap_or(plain);
    let sql = r#"INSERT INTO "messages" ("id", "threadId", "seq", "role", "blocks", "searchTokens", "botId", "createdAt")
        VALUES ($1, $2, $3, $8, $4, COALESCE($5, ARRAY[]::integer[]), $6, $7)"#;
    let now = Timestamp::now();
    let tokens = &sealed.search_tokens;
    let params: [&dyn Param; 8] = [&id, &thread_id, &seq, &blocks, tokens, &bot_id, &now, &role];
    tx.execute(sql, &params).await?;
    Ok(id)
}
