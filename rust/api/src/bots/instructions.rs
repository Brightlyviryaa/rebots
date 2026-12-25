//! Changes what a bot is told, and keeps what it was told before. Mirrors
//! `packages/db/src/bots/bot-instructions.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::Kind;
use rakazo_core::js::length;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Timestamp;
use uuid::Uuid;

use super::refused;
use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::Column;

/// The versions before the one a bot has, newest first.
pub const HISTORY: Column = Column {
    table: "bots",
    name: "instructionHistory",
    procedure: "bots/get",
    path: &["instructionHistory"],
};
const MAX_LENGTH: usize = 20_000;
/// How many earlier versions a bot keeps.
const KEPT: usize = 20;
const CHANGED: &str = "Instructions changed; review the current instructions first.";

pub enum Next<'a> {
    Text(&'a str),
    /// An earlier version. `undo` takes back the last change, so nothing may have changed since.
    Version {
        id: &'a str,
        undo: bool,
    },
}

/// Writes them where they are still as whoever changes them saw them.
pub async fn write(
    services: &Services,
    tx: &Transaction,
    bot_id: &str,
    next: Next<'_>,
    expected: Option<&str>,
) -> Result<(), Error> {
    let sql =
        r#"SELECT "instructions", "instructionHistory" FROM "bots" WHERE "id" = $1 FOR UPDATE"#;
    let row = tx.first(sql, &[&bot_id]).await?.ok_or(Error::Missing)?;
    let before: String = row.try_get(0)?;
    if expected.is_some_and(|expected| expected != before) {
        return Err(refused(Kind::Conflict, CHANGED));
    }
    let history = Value::from(row.try_get::<_, serde_json::Value>(1)?);
    let history = HISTORY.required(services, bot_id, &history)?;
    let history = history.as_array().unwrap_or_default();
    let (text, reason) = match next {
        Next::Text(text) => (Some(text), "Manual edit"),
        Next::Version { id, undo } => {
            let is_it = |version: &&Value| version.at("id").as_str() == Some(id);
            if undo && !history.first().as_ref().is_some_and(is_it) {
                return Err(refused(Kind::Conflict, CHANGED));
            }
            let version = history.iter().find(is_it);
            let text = version.and_then(|version| version.at("instructions").as_str());
            (text, "Restore")
        }
    };
    let Some(text) = text.filter(|text| length(text) <= MAX_LENGTH) else {
        let message = "Instruction version is unavailable or too large.";
        return Err(refused(Kind::Conflict, message));
    };
    if text == before {
        return Ok(());
    }
    let now = Timestamp::now();
    let version = Object::from_iter([
        ("id", Value::from(Uuid::new_v4().to_string())),
        ("instructions", before.into()),
        ("reason", reason.into()),
        ("createdAt", now.iso().into()),
    ]);
    let versions = std::iter::once(version.into()).chain(history.iter().cloned());
    let versions = Value::Array(versions.take(KEPT).collect());
    let sql = r#"UPDATE "bots" SET "instructions" = $2, "instructionHistory" = $3, "updatedAt" = $4 WHERE "id" = $1"#;
    let versions = serde_json::Value::from(versions);
    tx.execute(sql, &[&bot_id, &text, &versions, &now]).await?;
    Ok(())
}
