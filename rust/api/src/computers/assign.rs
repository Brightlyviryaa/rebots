//! Which computer a bot gets. Mirrors `ensureComputerRecord` in
//! `packages/db/src/computers/computers.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::sealed::digest;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};
use uuid::Uuid;

use crate::models::deployment::Settings;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Where the Space's bots work together, or one bot alone.
#[derive(Clone, Copy)]
pub enum For<'a> {
    Team,
    Bot(&'a str),
}

/// What a computer made now runs on: the machine of this server once someone chose that.
pub async fn kind(call: &Call) -> Result<String, Error> {
    let settings = Settings::load(&call.db).await?;
    Ok(match settings.computer_host.as_deref() {
        Some("this-mac") => "desktop".into(),
        _ => call.services.site.computers.kind.clone(),
    })
}

/// The computer, which is made where there is none yet. It starts once a bot needs it.
pub async fn ensure(
    call: &Call,
    tx: &Transaction,
    of: For<'_>,
    kind: &str,
) -> Result<String, Error> {
    let space = call.actor.space_id.as_str();
    let person = match of {
        For::Team => team_owner(call, tx).await?,
        For::Bot(_) => call.actor.user_id.clone(),
    };
    let key = match of {
        For::Team => format!("team:{space}:{person}"),
        For::Bot(bot) => format!("bot:{bot}"),
    };
    if let Some(most) = call.services.site.computers.most {
        assert_room(tx, &person, &key, most).await?;
    }
    let home = match of {
        For::Bot(bot) => bot.to_owned(),
        For::Team => {
            let home = team_home(&format!("{space}:{person}"));
            // One handed to the Space's owner when this person left keeps its files. Whoever comes
            // back starts with new ones.
            let sql = r#"SELECT 1 FROM "computers" WHERE "homeKey" = $1 AND "scopeKey" <> $2"#;
            match tx.first(sql, &[&home, &key]).await? {
                Some(_) => team_home(&format!("{space}:{person}:{}", Uuid::new_v4())),
                None => home,
            }
        }
    };
    let scope = match of {
        For::Team => "team",
        For::Bot(_) => "dedicated",
    };
    let sql = r#"INSERT INTO "computers"
            ("id", "spaceId", "userId", "scope", "scopeKey", "homeKey", "kind", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)
        ON CONFLICT ("scopeKey") DO UPDATE SET "scopeKey" = EXCLUDED."scopeKey" RETURNING "id""#;
    let (id, now) = (row_id::create()?, Timestamp::now());
    let params: [&dyn Param; 8] = [&id, &space, &person, &scope, &key, &home, &kind, &now];
    let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    Ok(row.try_get(0)?)
}

fn team_home(of: &str) -> String {
    let digest = digest(of);
    format!("team-{}", digest.get(..32).unwrap_or(&digest))
}

/// Whom a Space's computer is kept for: its owner, so that it has one whoever makes the bot.
async fn team_owner(call: &Call, tx: &Transaction) -> Result<String, Error> {
    let sql = r#"SELECT "userId" FROM "space_members" WHERE "spaceId" = $1 AND "role" LIKE '%owner%'
        ORDER BY "createdAt", "id" LIMIT 1"#;
    Ok(match tx.first(sql, &[&call.actor.space_id]).await? {
        Some(owner) => owner.try_get(0)?,
        None => call.actor.user_id.clone(),
    })
}

/// Refuses one more computer than a person may have in use, in all their Spaces together. Holds
/// off anything else that would bring one into use until the transaction ends.
pub async fn assert_room(
    tx: &Transaction,
    person: &str,
    key: &str,
    most: i64,
) -> Result<(), Error> {
    // Another seed than the one Spaces are locked with.
    let lock = "SELECT pg_advisory_xact_lock(hashtextextended($1, 1))::text";
    tx.rows(lock, &[&person]).await?;
    let sql = r#"SELECT 1 FROM "computers" AS computer JOIN "bots" AS bot ON bot."computerId" = computer."id"
        WHERE computer."scopeKey" = $1 AND bot."archivedAt" IS NULL LIMIT 1"#;
    if tx.first(sql, &[&key]).await?.is_some() {
        return Ok(());
    }
    let system = tx
        .elevate("computer quota across the user's Spaces")
        .await?;
    let sql = r#"SELECT count(*) FROM "computers" AS computer WHERE computer."userId" = $1 AND (
            EXISTS (SELECT 1 FROM "bots" WHERE "computerId" = computer."id" AND "archivedAt" IS NULL)
            OR (computer."scope" = 'member' AND EXISTS (SELECT 1 FROM "bots" WHERE "id" = computer."memberBotId"
                AND "archivedAt" IS NULL AND "conversationMode" = 'private')))"#;
    let row = system.first(sql, &[&person]).await?;
    system.restore().await?;
    let used: i64 = row.map_or(Ok(0), |row| row.try_get(0))?;
    if used < most {
        return Ok(());
    }
    let message = format!("User computer limit ({most}) reached");
    Err(ClientError::new(Kind::BadRequest, message).into())
}
