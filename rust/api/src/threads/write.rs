//! Writes messages: a person's new one, and other blocks for one that is there. Mirrors
//! `createThreadMessageInTransaction` in `packages/db/src/threads/messages.ts`, `thread-reads.ts`
//! and `changeMessageBlocks` in `message-blocks.ts` beside it.

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_db::columns::Columns;
use rakazo_db::content::models::MESSAGE;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::blocks::{Blocks, kind, open};
use super::messages::Reader;
use crate::bots::chat_moved;
use crate::rpc::error::Error;

/// A message of the reader, for their chat.
#[derive(Default)]
pub struct New {
    pub blocks: Vec<Value>,
    /// The passages of other messages it answers.
    pub quotes: Option<Value>,
    /// What further columns are to have.
    pub more: Columns,
}

/// A message that was added.
pub struct Added {
    pub id: String,
    /// Its place in the chat.
    pub seq: i32,
}

impl New {
    /// Adds the message. It is new to everyone else who reads the chat. The chat stays locked until
    /// the transaction ends.
    pub async fn add(self, tx: &Transaction, reader: &Reader<'_>) -> Result<Added, Error> {
        let sql = r#"WITH advanced AS (
                UPDATE "threads" SET "nextMessageSeq" = "nextMessageSeq" + 1
                WHERE "id" = $1 AND "spaceId" = $2 RETURNING "nextMessageSeq" - 1 AS seq, "memberUserId"
            ), writer AS (
                UPDATE "thread_reads" SET "unread" = false, "lastReadSeq" = GREATEST("lastReadSeq", advanced.seq)
                FROM advanced WHERE "threadId" = $1 AND "userId" = $3
            )
            SELECT seq, EXISTS (SELECT 1 FROM "space_members" AS other WHERE other."spaceId" = $2
                AND other."userId" <> $3
                AND (advanced."memberUserId" IS NULL OR advanced."memberUserId" = other."userId"))
            FROM advanced"#;
        let (thread, space, user) = (&reader.thread, &reader.space, &reader.viewer);
        let row = tx.first(sql, &[thread, space, user]).await?;
        let row = row.ok_or_else(|| Failure::new("Thread not found"))?;
        let (seq, others): (i32, bool) = (row.try_get(0)?, row.try_get(1)?);
        if others {
            announce(tx, thread, space, user, seq).await?;
        }
        let id = row_id::create()?;
        let mut given = vec![("blocks", Content::Json(Value::from(self.blocks).into()))];
        let quotes = self.quotes.map(|quotes| Content::Json(quotes.into()));
        given.extend(quotes.map(|quotes| ("replyQuotes", quotes)));
        let vault = reader.services.db.vault();
        let at = place(reader, &id);
        let sealed = vault.seal(&MESSAGE, &at, Write::Create, &given).await?;
        let mut more = self.more;
        for ((column, _), value) in given.into_iter().zip(sealed.values) {
            more.set(column, value);
        }
        let now = Timestamp::now();
        let tokens = &sealed.search_tokens;
        let mut params: Vec<&dyn Param> = vec![&id, thread, &seq, tokens, user, &now];
        let (names, values) = more.added(params.len() + 1);
        params.extend(more.params());
        let sql = format!(
            r#"INSERT INTO "messages" ("id", "threadId", "seq", "role", "searchTokens", "authorUserId", "createdAt"{names})
            VALUES ($1, $2, $3, 'user', COALESCE($4, ARRAY[]::integer[]), $5, $6{values})"#
        );
        match tx.execute(&sql, &params).await {
            Ok(_) => Ok(Added { id, seq }),
            // A bot's shared chat takes no person's message once each member has their own: the
            // bot switched after the chat was found.
            Err(error) if error.is_refused_row() => Err(chat_moved()),
            Err(error) => Err(error.into()),
        }
    }
}

/// Makes a message at `seq` new to everyone else who reads the chat.
pub async fn announce(
    tx: &Transaction,
    thread: &str,
    space: &str,
    author: &str,
    seq: i32,
) -> Result<(), Error> {
    let system = tx.elevate("update read positions for a new message");
    let system = system.await?;
    let sql = r#"INSERT INTO "thread_reads" ("threadId", "userId", "spaceId", "unread", "lastReadSeq")
        SELECT $1, member."userId", member."spaceId", true, $4
        FROM "space_members" AS member LEFT JOIN "threads" AS thread ON thread."id" = $1
        WHERE member."spaceId" = $2 AND member."userId" <> $3
            AND (thread."memberUserId" IS NULL OR thread."memberUserId" = member."userId")
        ON CONFLICT ("threadId", "userId") DO UPDATE SET "unread" = true"#;
    let params: [&dyn Param; 4] = [&thread, &space, &author, &(seq - 1)];
    tx.execute(sql, &params).await?;
    system.restore().await?;
    Ok(())
}

fn place<'a>(reader: &Reader<'a>, message: &'a str) -> RowRef<'a> {
    RowRef {
        id: message,
        owner: reader.thread,
        space_id: Some(reader.space),
    }
}

/// Says that the work of a run began with a message.
pub async fn link(tx: &Transaction, message: &str, run: &str) -> Result<(), Error> {
    let sql = r#"UPDATE "messages" SET "runId" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&message, &run]).await?;
    Ok(())
}

/// A message whose blocks are to change.
pub struct Row {
    pub id: String,
    pub seq: i32,
    /// The blocks as they are stored, with what is no block.
    stored: Value,
}

impl Row {
    /// The chat's messages, named `m`, that a condition over `$2` and on leaves.
    pub async fn all(
        db: &impl Queries,
        reader: &Reader<'_>,
        condition: &str,
        further: &[&dyn Param],
    ) -> Result<Vec<Self>, Error> {
        let sql = format!(
            r#"SELECT m."id", m."seq", m."blocks" FROM "messages" AS m WHERE m."threadId" = $1 AND {condition}"#
        );
        let mut params: Vec<&dyn Param> = vec![&reader.thread];
        params.extend(further);
        let mut found = Vec::new();
        for row in db.rows(&sql, &params).await? {
            found
                .push(Self::open(reader, row.try_get(0)?, row.try_get(1)?, row.try_get(2)?).await?);
        }
        Ok(found)
    }

    /// One of the chat's messages, as it is stored.
    pub async fn open(
        reader: &Reader<'_>,
        id: String,
        seq: i32,
        blocks: serde_json::Value,
    ) -> Result<Self, Error> {
        let vault = reader.services.db.vault();
        let stored = open(vault, &place(reader, &id), "blocks", blocks).await?;
        Ok(Self { id, seq, stored })
    }

    pub fn blocks(&self, reader: &Reader<'_>) -> Blocks {
        Blocks::of(reader.services, &self.id, self.stored.clone())
    }

    /// Replaces the blocks that `change` answers another one for, told their place among the
    /// blocks. What is no block stays as it is. Answers the blocks as they are read from now on, or
    /// nothing when none changed.
    pub async fn change(
        self,
        tx: &Transaction,
        reader: &Reader<'_>,
        mut change: impl FnMut(usize, &Value) -> Option<Value>,
    ) -> Result<Option<Vec<Value>>, Error> {
        let Value::Array(mut stored) = self.stored else {
            return Ok(None);
        };
        let mut changed = false;
        let blocks = stored.iter_mut().filter(|entry| kind(entry).is_some());
        for (index, block) in blocks.enumerate() {
            if let Some(next) = change(index, block) {
                *block = next;
                changed = true;
            }
        }
        if !changed {
            return Ok(None);
        }
        rewrite(tx, reader, &self.id, stored.clone()).await?;
        stored.retain(|entry| kind(entry).is_some());
        Ok(Some(stored))
    }
}

/// Stores other blocks for a message.
pub async fn rewrite(
    tx: &Transaction,
    reader: &Reader<'_>,
    message: &str,
    blocks: Vec<Value>,
) -> Result<(), Error> {
    let content = [("blocks", Content::Json(Value::from(blocks).into()))];
    let vault = reader.services.db.vault();
    let at = place(reader, message);
    let sealed = vault.seal(&MESSAGE, &at, Write::Update, &content).await?;
    let [(_, plain)] = content;
    let written = sealed.values.into_iter().next().unwrap_or(plain);
    let sql = r#"UPDATE "messages" SET "blocks" = $2, "searchTokens" = COALESCE($3, "searchTokens") WHERE "id" = $1"#;
    let params: [&dyn Param; 3] = [&message, &written, &sealed.search_tokens];
    tx.execute(sql, &params).await?;
    Ok(())
}
