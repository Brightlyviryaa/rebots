//! The labels owners sort their bots' email with.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::Kind;
use rakazo_core::js::trim;
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};

use super::threads::OF_THREAD;
use super::{refused, require_owned};
use crate::routes::{moment, text};
use crate::rpc::Call;
use crate::rpc::error::Error;

const LABEL: &str = r#""id", "botId", "name", "color", "createdAt""#;

/// A label from the columns that start here.
pub fn label(row: &Row, first: usize) -> Result<Value, Error> {
    let shown = Object::from_iter([
        ("id", text(row, first)?),
        ("mailboxId", text(row, first + 1)?),
        ("name", text(row, first + 2)?),
        ("color", text(row, first + 3)?),
        ("createdAt", moment(row, first + 4)?),
    ]);
    Ok(shown.into())
}

/// The mailbox's labels, or those of them that are named here.
async fn read(call: &Call, mailbox: &str, only: Option<&[String]>) -> Result<Vec<Value>, Error> {
    let sql = format!(
        r#"SELECT {LABEL} FROM "email_labels"
            WHERE "spaceId" = $1 AND "botId" = $2 AND ($3::text[] IS NULL OR "id" = ANY($3)) ORDER BY "name""#
    );
    let params: [&dyn Param; 3] = [&call.actor.space_id, &mailbox, &only];
    let rows = call.db.rows(&sql, &params).await?;
    rows.iter().map(|row| label(row, 0)).collect()
}

pub async fn list(call: &Call, mailbox: &str) -> Result<Vec<Value>, Error> {
    require_owned(call, mailbox).await?;
    read(call, mailbox, None).await
}

pub async fn create(
    call: &Call,
    mailbox: &str,
    name: &str,
    color: Option<&str>,
) -> Result<Value, Error> {
    require_owned(call, mailbox).await?;
    let sql = format!(
        r#"INSERT INTO "email_labels" ("id", "spaceId", "botId", "name", "color", "createdAt")
            VALUES ($1, $2, $3, $4, $5, $6) RETURNING {LABEL}"#
    );
    let params: [&dyn Param; 6] = [
        &row_id::create()?,
        &call.actor.space_id,
        &mailbox,
        &Name(trim(name)),
        &color,
        &Timestamp::now(),
    ];
    match call.db.first(&sql, &params).await {
        Ok(row) => label(&row.ok_or(Error::Missing)?, 0),
        Err(error) if error.is_unique_violation() => {
            let message = "A label with that name already exists";
            Err(refused(Kind::Conflict, message))
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn delete(call: &Call, mailbox: &str, id: &str) -> Result<(), Error> {
    require_owned(call, mailbox).await?;
    let sql = r#"DELETE FROM "email_labels" WHERE "id" = $1 AND "spaceId" = $2 AND "botId" = $3"#;
    let params: [&dyn Param; 3] = [&id, &call.actor.space_id, &mailbox];
    match call.db.execute(sql, &params).await? {
        0 => Err(refused(Kind::NotFound, "Label not found")),
        _ => Ok(()),
    }
}

/// Gives every message of a thread exactly these labels.
pub async fn set(
    call: &Call,
    mailbox: &str,
    thread: &str,
    ids: &[&str],
) -> Result<Vec<Value>, Error> {
    require_owned(call, mailbox).await?;
    let ids: HashSet<&str> = ids.iter().copied().collect();
    let ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    let labels = read(call, mailbox, Some(&ids)).await?;
    if labels.len() != ids.len() {
        let message = "One or more labels do not belong to this mailbox";
        return Err(refused(Kind::BadRequest, message));
    }
    let tx = call.db.begin(Options::default()).await?;
    // Held, always in the same order, so that of two changes at once one is whole.
    let sql = format!(
        r#"SELECT m."id" FROM "bot_email_messages" AS m WHERE {OF_THREAD} ORDER BY m."id" FOR UPDATE"#
    );
    let params: [&dyn Param; 3] = [&call.actor.space_id, &mailbox, &thread];
    let rows = tx.rows(&sql, &params).await?;
    if rows.is_empty() {
        return Err(refused(Kind::NotFound, "Thread not found"));
    }
    let messages = rows.iter().map(|row| row.try_get(0));
    let messages: Vec<String> = messages.collect::<Result<_, _>>()?;
    let sql = r#"DELETE FROM "bot_email_message_labels" WHERE "messageId" = ANY($1)"#;
    tx.execute(sql, &[&messages]).await?;
    let sql = r#"INSERT INTO "bot_email_message_labels" ("messageId", "labelId", "createdAt")
        SELECT message, label, $3 FROM unnest($1::text[]) AS message, unnest($2::text[]) AS label
        ON CONFLICT DO NOTHING"#;
    tx.execute(sql, &[&messages, &ids, &Timestamp::now()])
        .await?;
    tx.commit().await?;
    Ok(labels)
}
