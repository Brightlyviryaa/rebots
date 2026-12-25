//! Messages pinned to the top of a chat. Mirrors `apps/api/src/threads/thread-pins.ts`.

use std::collections::HashMap;
use std::sync::Arc;

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_db::query::{Queries, Scoped, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::blocks::{is_pinnable, present};
use super::locking;
use super::messages::{COLUMNS, Message, Reader, missing, visible};
use super::replies::preview;
use crate::rpc::Services;
use crate::rpc::error::Error;

const MOST: usize = 20;
const ROLES: [&str; 3] = ["user", "bot", "system"];

/// The message as its pin shows it, unless it cannot be pinned.
fn pin(services: &Services, message: &Message) -> Option<Value> {
    if !ROLES.contains(&message.role.as_str()) || !message.blocks.intact {
        return None;
    }
    let blocks = message.blocks.checked(services)?;
    let replies = message.reply_to.as_ref().is_some_and(|id| !id.is_empty());
    if !is_pinnable(&message.id, &message.role, replies, &blocks) {
        return None;
    }
    let shown = preview(&blocks, &message.role, Value::Undefined, None);
    let image = shown.at("attachment").at("kind").as_str() == Some("image");
    let pin = present([
        ("messageId", message.id.as_str().into()),
        ("text", shown.at("text").clone()),
        ("image", if image { true.into() } else { Value::Undefined }),
    ]);
    Some(pin.into())
}

/// The pins these messages show, by message.
async fn shown(
    db: &impl Queries,
    services: &Arc<Services>,
    messages: Vec<Message>,
) -> Result<Vec<(String, Value)>, Error> {
    let messages = visible(db, messages).await?;
    let services = Arc::clone(services);
    let shown = tokio::task::spawn_blocking(move || {
        let pins = messages.into_iter().filter_map(|message| {
            let pin = pin(&services, &message)?;
            Some((message.id, pin))
        });
        pins.collect()
    });
    let failed = |_| Failure::new("A pinned message could not be read");
    Ok(shown.await.map_err(failed)?)
}

async fn pinned(db: &impl Queries, reader: &Reader<'_>) -> Result<Vec<Message>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m WHERE m."threadId" = $1 AND m."pinnedAt" IS NOT NULL
        ORDER BY m."pinnedAt" DESC, m."seq" DESC LIMIT $2"#
    );
    Message::all(db, reader, &sql, &[&reader.thread, &(MOST as i64)]).await
}

pub async fn list(db: &impl Queries, reader: &Reader<'_>) -> Result<Value, Error> {
    let pins = shown(db, reader.services, pinned(db, reader).await?).await?;
    Ok(pins
        .into_iter()
        .map(|(_, pin)| pin)
        .collect::<Vec<_>>()
        .into())
}

/// Holds the chat, so that its pins and its cart change one after another and not while its
/// history is cleared.
pub async fn hold(tx: &Transaction, thread: &str) -> Result<(), Error> {
    let sql = r#"SELECT "id" FROM "threads" WHERE "id" = $1 FOR NO KEY UPDATE"#;
    tx.rows(sql, &[&thread]).await?;
    Ok(())
}

pub async fn set(
    db: &Scoped,
    reader: &Reader<'_>,
    message: &str,
    wanted: bool,
) -> Result<(), Error> {
    let tx = db.begin(locking()).await?;
    hold(&tx, reader.thread).await?;
    let write = r#"UPDATE "messages" SET "pinnedAt" = $3 WHERE "id" = $1 AND "threadId" = $2"#;
    if !wanted {
        let params: [&dyn Param; 3] = [&message, &reader.thread, &None::<Timestamp>];
        tx.execute(write, &params).await?;
        return Ok(tx.commit().await?);
    }
    let sql =
        format!(r#"SELECT {COLUMNS} FROM "messages" AS m WHERE m."id" = $1 AND m."threadId" = $2"#);
    let found = Message::all(&tx, reader, &sql, &[&message, &reader.thread]).await?;
    if shown(&tx, reader.services, found).await?.is_empty() {
        return Err(missing());
    }
    let sql = r#"SELECT 1 FROM "messages" WHERE "id" = $1 AND "pinnedAt" IS NOT NULL"#;
    if tx.first(sql, &[&message]).await?.is_some() {
        return Ok(tx.commit().await?);
    }
    let pins = pinned(&tx, reader).await?;
    if pins.len() == MOST {
        let ids: Vec<String> = pins.iter().map(|pin| pin.id.clone()).collect();
        let seen: HashMap<_, _> = shown(&tx, reader.services, pins)
            .await?
            .into_iter()
            .collect();
        if seen.len() == MOST {
            let full = "Unpin a message before adding another.";
            return Err(ClientError::new(Kind::Conflict, full).into());
        }
        let hidden = ids.into_iter().filter(|id| !seen.contains_key(id));
        let hidden: Vec<String> = hidden.collect();
        let sql =
            r#"UPDATE "messages" SET "pinnedAt" = NULL WHERE "threadId" = $1 AND "id" = ANY($2)"#;
        tx.execute(sql, &[&reader.thread, &hidden]).await?;
    }
    let params: [&dyn Param; 3] = [&message, &reader.thread, &Some(Timestamp::now())];
    if tx.execute(write, &params).await? == 0 {
        return Err(missing());
    }
    Ok(tx.commit().await?)
}
