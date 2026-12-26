//! Computers that members had in their own chats with private bots, once nobody may use them.
//! Mirrors `retireMemberComputers` in `packages/db/src/computers/computers.ts`.

use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::Map;

use crate::jobs::{self, Job};
use crate::rpc::error::Error;

/// How often deleting a computer is tried.
const ATTEMPTS: i16 = 20;

/// Whose computers go.
#[derive(Clone, Copy)]
pub enum Of<'a> {
    /// Those of everyone who has a chat of their own with this bot.
    Bot(&'a str),
    /// Those of this Space's member.
    Member(&'a str, &'a str),
}

/// Takes them out of reach, and has a worker delete each with its machine and files. A member who
/// comes back gets a fresh one.
pub async fn retire(tx: &Transaction, of: Of<'_>) -> Result<(), Error> {
    let (bot, (space, user)) = match of {
        Of::Bot(bot) => (Some(bot), (None, None)),
        Of::Member(space, user) => (None, (Some(space), Some(user))),
    };
    let sql = r#"UPDATE "computers" SET "scopeKey" = 'retired:' || "id", "memberBotId" = NULL
        WHERE "scope" = 'member' AND ($1::text IS NULL OR "memberBotId" = $1)
            AND ($2::text IS NULL OR "spaceId" = $2 AND "userId" = $3) RETURNING "id", "spaceId", "userId""#;
    let params: [&dyn Param; 3] = [&bot, &space, &user];
    for row in tx.rows(sql, &params).await? {
        let id: String = row.try_get(0)?;
        let key = format!("computer.member-cleanup:{id}");
        let payload = [
            ("spaceId", row.try_get(1)?),
            ("userId", row.try_get(2)?),
            ("computerId", id),
        ];
        let payload = payload.map(|(name, id)| (name.to_owned(), id.into()));
        let job = Job {
            attempts: Some(ATTEMPTS),
            ..Job::new(
                "computer.member-cleanup",
                Map::from_iter(payload),
                &key,
                Timestamp::now(),
            )
        };
        jobs::enqueue(tx, job).await?;
    }
    Ok(())
}
