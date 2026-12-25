//! Stored messages, and what of them a person sees. Mirrors `toThreadMessages` in
//! `apps/api/src/threads/thread-message-pages.ts` and `packages/db/src/threads/visible-messages.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::blocks::{self, Blocks, INPUT, PEER_REPLY, has, may_read, open, present, without_frame};
use super::replies::{Parent, previews};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};
use crate::stored::Column;

const QUOTES: Column = Column {
    table: "messages",
    name: "replyQuotes",
    procedure: "threads/messages",
    path: &["messages", "replyQuotes"],
};

/// What `Message::read` reads, of messages named `m`.
pub const COLUMNS: &str = r#"m."id", m."seq", m."role", m."blocks", m."botId", m."authorUserId",
    m."replyToMessageId", m."replyQuote", m."replyQuotes", m."runId", m."clientNonce", m."createdAt""#;

/// A chat, its Space and who reads it.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    pub services: &'a Arc<Services>,
    pub space: &'a str,
    pub thread: &'a str,
    pub viewer: &'a str,
}

impl<'a> Reader<'a> {
    pub fn of(call: &'a Call, thread: &'a str) -> Self {
        Self {
            services: &call.services,
            space: &call.actor.space_id,
            thread,
            viewer: &call.actor.user_id,
        }
    }
}

#[derive(Clone)]
pub struct Message {
    pub id: String,
    pub seq: i32,
    pub role: String,
    pub blocks: Blocks,
    pub bot: Option<String>,
    pub author: Option<String>,
    pub reply_to: Option<String>,
    quote: Option<String>,
    quotes: Value,
    pub run: Option<String>,
    nonce: Option<String>,
    pub created: Timestamp,
}

impl Message {
    async fn read(reader: &Reader<'_>, row: &Row) -> Result<Self, Error> {
        let id: String = row.try_get(0)?;
        let at = RowRef {
            id: &id,
            owner: reader.thread,
            space_id: Some(reader.space),
        };
        let blocks = Blocks::open(reader.services, &at, row.try_get(3)?).await?;
        let quotes: Option<serde_json::Value> = row.try_get(8)?;
        let vault = reader.services.db.vault();
        let quotes = open(vault, &at, "replyQuotes", quotes.unwrap_or_default()).await?;
        Ok(Self {
            seq: row.try_get(1)?,
            role: row.try_get(2)?,
            blocks,
            bot: row.try_get(4)?,
            author: row.try_get(5)?,
            reply_to: row.try_get(6)?,
            quote: row.try_get(7)?,
            quotes,
            run: row.try_get(9)?,
            nonce: row.try_get(10)?,
            created: row.try_get(11)?,
            id,
        })
    }

    /// The emoji the message is when it only answers another with one.
    pub fn reaction(&self) -> Option<&str> {
        let replies = self.reply_to.as_ref().is_some_and(|id| !id.is_empty());
        blocks::reaction(&self.role, replies, &self.blocks.all, &self.quotes)
    }

    /// The messages a statement over `COLUMNS` answers.
    pub async fn all(
        db: &impl Queries,
        reader: &Reader<'_>,
        sql: &str,
        params: &[&dyn Param],
    ) -> Result<Vec<Self>, Error> {
        let rows = db.rows(sql, params).await?;
        let mut messages = Vec::with_capacity(rows.len());
        for row in &rows {
            messages.push(Self::read(reader, row).await?);
        }
        Ok(messages)
    }
}

pub fn missing() -> Error {
    ClientError::new(Kind::NotFound, "Message not found.").into()
}

/// Something a run may have left in a chat.
pub trait OfRun {
    fn run(&self) -> Option<&str>;
    fn blocks(&self) -> &[Value];
}

impl OfRun for Message {
    fn run(&self) -> Option<&str> {
        self.run.as_deref()
    }

    fn blocks(&self) -> &[Value] {
        &self.blocks.all
    }
}

/// Without what bots do for each other and in the background, except for what a person is shown
/// of it.
pub async fn visible<T: OfRun>(db: &impl Queries, mut messages: Vec<T>) -> Result<Vec<T>, Error> {
    let runs: HashSet<&str> = messages.iter().filter_map(OfRun::run).collect();
    if runs.is_empty() {
        return Ok(messages);
    }
    let runs: Vec<String> = runs.into_iter().map(str::to_owned).collect();
    let sql = r#"SELECT "id", "trigger" = 'tickets' FROM "runs"
        WHERE "id" = ANY($1) AND "trigger" IN ('bot_message', 'tickets')"#;
    let mut background: HashMap<String, bool> = HashMap::new();
    for row in db.rows(sql, &[&runs]).await? {
        background.insert(row.try_get(0)?, row.try_get(1)?);
    }
    messages.retain(|message| {
        let kind = message.run().and_then(|run| background.get(run));
        let blocks = message.blocks();
        match kind {
            None => true,
            Some(true) => has(blocks, &INPUT),
            Some(false) => {
                has(blocks, &["ask", "app"])
                    || blocks::is_peer_receipt(blocks)
                    || has(blocks, &PEER_REPLY)
            }
        }
    });
    Ok(messages)
}

/// Messages read at once to find one a person sees.
const WINDOW: i64 = 32;

/// Whether a person has more to see past this place.
pub async fn any_visible_after(
    db: &impl Queries,
    reader: &Reader<'_>,
    seq: i32,
) -> Result<bool, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m WHERE m."threadId" = $1 AND m."seq" > $2
        ORDER BY m."seq" LIMIT $3"#
    );
    let mut after = seq;
    loop {
        let page = Message::all(db, reader, &sql, &[&reader.thread, &after, &WINDOW]).await?;
        let last = page.last().filter(|_| page.len() as i64 >= WINDOW);
        let last = last.map(|message| message.seq);
        if !visible(db, page).await?.is_empty() {
            return Ok(true);
        }
        match last {
            Some(last) => after = last,
            None => return Ok(false),
        }
    }
}

/// The people behind messages, where they are still known, as messages show them.
pub async fn authors(
    db: &impl Queries,
    people: impl Iterator<Item = &str>,
) -> Result<HashMap<String, Value>, Error> {
    let people = people.filter(|id| !id.is_empty());
    let people: HashSet<&str> = people.collect();
    if people.is_empty() {
        return Ok(HashMap::new());
    }
    let people: Vec<String> = people.into_iter().map(str::to_owned).collect();
    let sql = r#"SELECT "id", "name" FROM "user" WHERE "id" = ANY($1)"#;
    let rows = db.rows(sql, &[&people]).await?;
    let known = rows.iter().map(|row| {
        let (id, name): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let author = present([("id", id.as_str().into()), ("name", name.into())]);
        Ok((id, author.into()))
    });
    known.collect()
}

/// The reader as the author of a message.
pub async fn author(db: &impl Queries, reader: &Reader<'_>) -> Result<Value, Error> {
    let mut known = authors(db, [reader.viewer].into_iter()).await?;
    Ok(known.remove(reader.viewer).unwrap_or_default())
}

/// The messages as their reader sees them.
pub async fn shown(
    db: &impl Queries,
    reader: &Reader<'_>,
    mut messages: Vec<Message>,
) -> Result<Vec<Value>, Error> {
    messages.retain(|message| may_read(&message.blocks.all, reader.viewer));
    let mut parents: HashMap<String, Option<Parent>> = HashMap::new();
    let mut elsewhere = Vec::new();
    for message in &messages {
        let Some(id) = message.reply_to.as_ref().filter(|id| !id.is_empty()) else {
            continue;
        };
        if !parents.contains_key(id) {
            let here = messages.iter().find(|message| message.id == *id);
            if here.is_none() {
                elsewhere.push(id.clone());
            }
            parents.insert(id.clone(), here.map(Parent::of));
        }
    }
    if !elsewhere.is_empty() {
        let sql = r#"SELECT "id", "role", "botId", "authorUserId", "blocks" FROM "messages"
            WHERE "id" = ANY($1) AND "threadId" = $2"#;
        for row in db.rows(sql, &[&elsewhere, &reader.thread]).await? {
            let id: String = row.try_get(0)?;
            let at = RowRef {
                id: &id,
                owner: reader.thread,
                space_id: Some(reader.space),
            };
            let parent = Parent {
                role: row.try_get(1)?,
                bot: row.try_get(2)?,
                author: row.try_get(3)?,
                blocks: Blocks::open(reader.services, &at, row.try_get(4)?).await?,
            };
            let parent = may_read(&parent.blocks.all, reader.viewer).then_some(parent);
            parents.insert(id, parent);
        }
    }
    let people = messages.iter().map(|message| &message.author);
    let people = people.chain(parents.values().flatten().map(|parent| &parent.author));
    let authors = authors(db, people.filter_map(Option::as_deref)).await?;
    let previews = previews(reader.services, parents, &authors).await?;
    let messages = messages.into_iter().map(|message| {
        let reply = message.reply_to.filter(|id| !id.is_empty());
        let preview = match &reply {
            Some(id) => previews.get(id).cloned().unwrap_or(Value::Null),
            None if message.quote.is_some() => Value::Null,
            None => Value::Undefined,
        };
        let quotes = (!message.quotes.is_nullish())
            .then(|| QUOTES.read(reader.services, &message.id, &message.quotes))
            .flatten();
        let quotes = quotes.filter(|quotes| quotes.as_array().is_some_and(|all| !all.is_empty()));
        let blocks = message.blocks.all.into_iter().map(without_frame);
        let author = message.author.and_then(|id| authors.get(&id).cloned());
        let text = |text: Option<String>| text.map_or(Value::Undefined, Value::from);
        let shown = present([
            ("id", message.id.into()),
            ("threadId", reader.thread.into()),
            ("seq", message.seq.into()),
            ("role", message.role.into()),
            ("blocks", blocks.collect::<Vec<_>>().into()),
            ("botId", text(message.bot)),
            ("author", author.unwrap_or_default()),
            ("replyToMessageId", text(reply)),
            ("replyQuote", text(message.quote)),
            ("replyQuotes", quotes.unwrap_or_default()),
            ("replyPreview", preview),
            ("runId", text(message.run)),
            ("callId", text(message.nonce.as_deref().and_then(call_of))),
            ("createdAt", message.created.iso().into()),
        ]);
        Value::from(shown)
    });
    Ok(messages.collect())
}

/// The voice call a message was sent from, which its nonce names. Mirrors
/// `packages/core/src/calls/call-nonce.ts`.
pub fn call_of(nonce: &str) -> Option<String> {
    let (call, _) = nonce.strip_prefix("call:")?.rsplit_once(':')?;
    (!call.is_empty()).then(|| call.to_owned())
}
