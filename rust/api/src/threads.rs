//! What happens in a chat, in order. Mirrors `appendEventInTransaction` in
//! `packages/db/src/threads/events.ts`.

use rakazo_contract::value::Object;
use rakazo_db::Database;
use rakazo_db::content::models::EVENT;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use crate::rpc::error::Error;

pub struct Event<'a> {
    pub space_id: &'a str,
    pub thread_id: &'a str,
    pub bot_id: &'a str,
    pub kind: &'a str,
    pub payload: Object,
}

/// Adds an event that belongs to no run, and answers its place in the chat. The chat stays locked
/// until the transaction ends, so that events commit in their order.
pub async fn append(db: &Database, tx: &Transaction, event: Event<'_>) -> Result<i32, Error> {
    let Event {
        space_id,
        thread_id,
        bot_id,
        kind,
        payload,
    } = event;
    let sql = r#"UPDATE "threads" SET "nextEventSeq" = "nextEventSeq" + 1 WHERE "id" = $1
        RETURNING "nextEventSeq" - 1"#;
    let row = tx.first(sql, &[&thread_id]).await?.ok_or(Error::Missing)?;
    let seq: i32 = row.try_get(0)?;
    let id = row_id::create()?;
    let at = RowRef {
        id: &id,
        owner: thread_id,
        space_id: Some(space_id),
    };
    let given = [(
        "payload",
        Content::Json(rakazo_contract::value::Value::from(payload).into()),
    )];
    let sealed = db.vault().seal(&EVENT, &at, Write::Create, &given).await?;
    let [(_, plain)] = given;
    let payload = sealed.values.into_iter().next().unwrap_or(plain);
    let sql = r#"INSERT INTO "events" ("id", "spaceId", "threadId", "botId", "seq", "type", "payload", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#;
    let now = Timestamp::now();
    let params: [&dyn Param; 8] = [
        &id, &space_id, &thread_id, &bot_id, &seq, &kind, &payload, &now,
    ];
    tx.execute(sql, &params).await?;
    Ok(seq)
}
