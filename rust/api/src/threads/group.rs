//! A group while its chat changes. Mirrors `lockAndLoadGroupMembers` in
//! `apps/api/src/threads/thread-target.ts` and `packages/db/src/spaces/groups.ts`.

use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Timestamp;

use super::messages::Reader;
use crate::inbox::GROUP_MIN;
use crate::rpc::error::Error;

/// Keeps the group from changing until the transaction ends. Before the chat, as everywhere.
pub async fn lock(tx: &Transaction, reader: &Reader<'_>, group: &str) -> Result<(), Error> {
    let sql =
        r#"SELECT "id" FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2 FOR NO KEY UPDATE"#;
    let row = tx.first(sql, &[&group, &reader.space]).await?;
    row.map(|_| ()).ok_or(Error::Missing)
}

/// Locks the group, and answers its bots and their names as they are now, in the order they were
/// given.
pub async fn members(
    tx: &Transaction,
    reader: &Reader<'_>,
    group: &str,
) -> Result<Vec<(String, String)>, Error> {
    lock(tx, reader, group).await?;
    let sql = r#"SELECT member."botId", bot."name" FROM "chat_groups" AS chat
        JOIN "threads" AS thread ON thread."groupId" = chat."id" AND thread."id" = $2
        JOIN "chat_group_members" AS member ON member."groupId" = chat."id"
        JOIN "bots" AS bot ON bot."id" = member."botId" AND bot."archivedAt" IS NULL
        WHERE chat."id" = $1 AND chat."archivedAt" IS NULL ORDER BY member."createdAt", member."botId""#;
    let rows = tx.rows(sql, &[&group, &reader.thread]).await?;
    if (rows.len() as i64) < GROUP_MIN {
        return Err(Error::Missing);
    }
    let bots = rows
        .iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
    bots.collect()
}

/// The same, without the names.
pub async fn bots(
    tx: &Transaction,
    reader: &Reader<'_>,
    group: &str,
) -> Result<Vec<String>, Error> {
    let members = members(tx, reader, group).await?;
    Ok(members.into_iter().map(|(bot, _)| bot).collect())
}

/// Moves the group up in the lists of chats.
pub async fn touch(tx: &Transaction, group: &str) -> Result<(), Error> {
    let sql = r#"UPDATE "chat_groups" SET "updatedAt" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&group, &Timestamp::now()]).await?;
    Ok(())
}
