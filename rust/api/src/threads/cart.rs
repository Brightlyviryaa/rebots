//! What a person set aside to buy from a chat's product cards. Mirrors
//! `apps/api/src/threads/thread-cart.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{is_space, safe_integer};
use rakazo_db::content::RowRef;
use rakazo_db::query::{Queries, Scoped, Transaction};
use rakazo_db::text::strip_directional_controls;
use rakazo_db::value::{Param, Timestamp};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use super::asks::{Typed, answered};
use super::blocks::{Blocks, is_true, present, products};
use super::messages::{OfRun, Reader, visible};
use super::pins::hold;
use super::target::{Chat, Target};
use super::{locking, messages};
use crate::rpc::error::Error;
use crate::stored::StoredShape;

const KEPT_MS: i64 = 14 * 24 * 60 * 60_000;
const MOST: usize = 50;
const ENTRIES: StoredShape<'static> = StoredShape {
    table: "messages",
    name: "cartEntries",
    shape: "",
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    entry_id: Uuid,
    index: u32,
    added_at: i64,
}

struct Row {
    id: String,
    run: Option<String>,
    blocks: Blocks,
    entries: Vec<Entry>,
}

impl OfRun for Row {
    fn run(&self) -> Option<&str> {
        self.run.as_deref()
    }

    fn blocks(&self) -> &[Value] {
        &self.blocks.all
    }
}

fn conflict(message: &'static str) -> Error {
    ClientError::new(Kind::Conflict, message).into()
}

/// Text as one line, or nothing when it shows nothing.
fn flat(text: Option<&str>) -> String {
    let text = strip_directional_controls(text.unwrap_or_default()).into_owned();
    let words = text.split(|character: char| is_space(character) || character.is_control());
    let words = words.filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

/// Whether a shop's own page sells the item. Hotels go on in the chat.
fn is_for_sale(item: &Value) -> bool {
    let sold = is_true(item.at("isHotel"))
        || item.at("orderHref").is_truthy()
        || matches!(item.at("inStock"), Value::Bool(false));
    let link = item
        .at("href")
        .as_str()
        .and_then(|href| Url::parse(href).ok());
    let safe = link.is_some_and(|link| {
        link.scheme() == "https"
            && link.username().is_empty()
            && link.password().is_none_or(str::is_empty)
    });
    !sold && safe && !flat(item.at("title").as_str()).is_empty()
}

impl Row {
    async fn all(
        db: &impl Queries,
        reader: &Reader<'_>,
        sql: &str,
        params: &[&dyn Param],
        after: i64,
    ) -> Result<Vec<Self>, Error> {
        let mut rows = Vec::new();
        for row in db.rows(sql, params).await? {
            let id: String = row.try_get(0)?;
            let at = RowRef {
                id: &id,
                owner: reader.thread,
                space_id: Some(reader.space),
            };
            rows.push(Self {
                run: row.try_get(1)?,
                blocks: Blocks::open(reader.services, &at, row.try_get(2)?).await?,
                entries: entries(&id, row.try_get(3)?, after)?,
                id,
            });
        }
        Ok(rows)
    }

    fn products(&self, reader: &Reader<'_>) -> Vec<Value> {
        let blocks = self.blocks.checked(reader.services).unwrap_or_default();
        products(&blocks).cloned().collect()
    }
}

/// What a message has in the cart. What another shape hides is not written over.
fn entries(id: &str, stored: serde_json::Value, after: i64) -> Result<Vec<Entry>, Error> {
    let read: Result<Vec<Entry>, _> = serde_json::from_value(stored);
    let mut entries = read.map_err(|_| ENTRIES.refused(id))?;
    entries.retain(|entry| entry.added_at > after);
    Ok(entries)
}

async fn read(db: &impl Queries, reader: &Reader<'_>, after: i64) -> Result<Vec<Value>, Error> {
    let sql = r#"SELECT "id", "runId", "blocks", "cartEntries" FROM "messages"
        WHERE "threadId" = $1 AND "cartedAt" > $2 ORDER BY "seq""#;
    let rows = Row::all(db, reader, sql, &[&reader.thread, &Timestamp(after)], after).await?;
    let mut items = Vec::new();
    for row in visible(db, rows).await? {
        let products = row.products(reader);
        for entry in &row.entries {
            let item = products.get(entry.index as usize);
            if let Some(item) = item.filter(|item| is_for_sale(item)) {
                let shown = present([
                    ("entryId", entry.entry_id.to_string().into()),
                    ("messageId", row.id.as_str().into()),
                    ("index", f64::from(entry.index).into()),
                    ("item", item.clone()),
                ]);
                items.push((entry.added_at, Value::from(shown)));
            }
        }
    }
    items.sort_by_key(|(added, _)| *added);
    items.truncate(MOST);
    Ok(items.into_iter().map(|(_, item)| item).collect())
}

fn oldest() -> i64 {
    Timestamp::now().0 - KEPT_MS
}

pub async fn list(db: &impl Queries, reader: &Reader<'_>) -> Result<Value, Error> {
    Ok(read(db, reader, oldest()).await?.into())
}

/// Refuses to check out where no bot would take the message as a purchase.
pub async fn assert_checkout(
    db: &impl Queries,
    reader: &Reader<'_>,
    target: &Target,
    checkout: &Value,
) -> Result<(), Error> {
    let asked = checkout.at("botId").as_str();
    let bot = match &target.chat {
        Chat::Bot(bot) => Some(bot.id.as_str()),
        Chat::Group { members, .. } => {
            asked.filter(|bot| members.iter().any(|member| member.bot == *bot))
        }
    };
    let bot = bot.ok_or_else(|| conflict("Mention one bot in the group before checking out."))?;
    let sql = r#"SELECT "id" FROM "runs"
        WHERE "threadId" = $1 AND "botId" = $2 AND "status" = 'waiting_input' AND "userId" = $3"#;
    let params: [&dyn Param; 3] = [&reader.thread, &bot, &reader.viewer];
    for row in db.rows(sql, &params).await? {
        let run = row.try_get(0)?;
        if answered(db, reader, run, Typed::default()).await?.is_some() {
            return Err(conflict("Answer the pending question before checking out."));
        }
    }
    Ok(())
}

async fn write(tx: &Transaction, id: &str, entries: &[Entry]) -> Result<(), Error> {
    let newest = entries.last().map(|entry| Timestamp(entry.added_at));
    let stored =
        serde_json::to_value(entries).map_err(|_| Failure::new("Cart could not be kept"))?;
    let sql = r#"UPDATE "messages" SET "cartEntries" = $2, "cartedAt" = $3 WHERE "id" = $1"#;
    tx.execute(sql, &[&id, &stored, &newest]).await?;
    Ok(())
}

pub async fn add(db: &Scoped, reader: &Reader<'_>, message: &str, index: f64) -> Result<(), Error> {
    let tx = db.begin(locking()).await?;
    hold(&tx, reader.thread).await?;
    let now = Timestamp::now().0;
    let after = now - KEPT_MS;
    let sql = r#"SELECT "id", "runId", "blocks", "cartEntries" FROM "messages"
        WHERE "id" = $1 AND "threadId" = $2"#;
    let found = Row::all(&tx, reader, sql, &[&message, &reader.thread], after).await?;
    let row = visible(&tx, found).await?.pop();
    let row = row.ok_or_else(messages::missing)?;
    let index = safe_integer(index).and_then(|index| u32::try_from(index).ok());
    let products = row.products(reader);
    let sold = index.filter(|index| {
        let item = products.get(*index as usize);
        item.is_some_and(is_for_sale)
    });
    let index = sold.ok_or_else(|| {
        ClientError::new(Kind::BadRequest, "This item can't be added to the cart.")
    })?;
    if row.entries.iter().any(|entry| entry.index == index) {
        return Ok(tx.commit().await?);
    }
    if read(&tx, reader, after).await?.len() >= MOST {
        return Err(conflict(
            "Remove an item from the cart before adding another.",
        ));
    }
    let mut entries = row.entries;
    entries.push(Entry {
        entry_id: Uuid::new_v4(),
        index,
        added_at: now,
    });
    write(&tx, &row.id, &entries).await?;
    Ok(tx.commit().await?)
}

/// Takes these entries out of the cart.
pub async fn clear(db: &Scoped, reader: &Reader<'_>, only: &[Value]) -> Result<(), Error> {
    let tx = db.begin(locking()).await?;
    hold(&tx, reader.thread).await?;
    let after = oldest();
    let sql =
        r#"SELECT "id", "cartEntries" FROM "messages" WHERE "threadId" = $1 AND "cartedAt" > $2"#;
    for row in tx.rows(sql, &[&reader.thread, &Timestamp(after)]).await? {
        let id: String = row.try_get(0)?;
        let current = entries(&id, row.try_get(1)?, after)?;
        let named = |entry: &&Entry| {
            let id = entry.entry_id.to_string();
            !only.iter().any(|only| only.as_str() == Some(&id))
        };
        let rest: Vec<Entry> = current.iter().filter(named).cloned().collect();
        if rest.len() != current.len() {
            write(&tx, &id, &rest).await?;
        }
    }
    Ok(tx.commit().await?)
}
