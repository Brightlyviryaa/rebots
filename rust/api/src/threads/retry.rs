//! Whether a failed reply can be tried again. Mirrors `findRetryableReplySource` in
//! `apps/api/src/threads/thread-retry.ts`.

use rakazo_contract::value::Value;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::EVENT;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::messages::Reader;
use crate::roster::ACTIVE;
use crate::rpc::error::Error;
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
