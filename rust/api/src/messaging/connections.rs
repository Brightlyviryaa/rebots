//! Bots of different people that write to each other through chat apps. Mirrors
//! `messaging.connections` in `apps/api/src/routes/messaging.ts`. Accepting one also writes to the
//! person who asked, so it stays with the TypeScript API.

use rakazo_contract::value::{Object, Value};
use rakazo_core::names::shown_name;
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries, Scoped};
use rakazo_db::value::{Param, Timestamp};

use super::identities::across;
use crate::routes::availability::not_found;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// The member's own bots to which they write from a chat app.
async fn own_bots(call: &Call, db: &Scoped) -> Result<Vec<String>, Error> {
    let sql = r#"SELECT bot."id" FROM "bots" AS bot WHERE bot."userId" = $1
        AND bot."id" IN (SELECT "botId" FROM "messaging_identities" WHERE "userId" = $1)"#;
    let rows = db.rows(sql, &[&call.actor.user_id]).await?;
    rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
}

/// A connection as the one of its bots in `$1` sees it. Who the other bot belongs to is known by
/// the owner's own chat with it, which a private bot has not.
const SEEN: &str = r#"SELECT link."id", CASE WHEN link."isIncoming" THEN link."targetBotId" ELSE link."requesterBotId" END,
        link."status", link."isIncoming", peer."name", owner."name"
    FROM (SELECT *, "targetBotId" = ANY($1) AS "isIncoming" FROM "agent_connections") AS link
    LEFT JOIN "bots" AS peer
        ON peer."id" = CASE WHEN link."isIncoming" THEN link."requesterBotId" ELSE link."targetBotId" END
    LEFT JOIN "user" AS owner ON owner."id" = peer."userId" AND peer."conversationMode" <> 'private'
        AND EXISTS (SELECT 1 FROM "messaging_identities" AS identity
            WHERE identity."botId" = peer."id" AND identity."userId" = peer."userId")"#;

fn shown(row: &Row) -> Result<Value, Error> {
    let status: String = row.try_get(2)?;
    let is_incoming: bool = row.try_get(3)?;
    let (name, owner) = if !is_incoming && status != "approved" {
        // They stay unknown until they accept.
        ("agent".to_owned(), "owner".to_owned())
    } else {
        let name: Option<String> = row.try_get(4)?;
        let owner: Option<String> = row.try_get(5)?;
        let owner = shown_name(owner.as_deref().unwrap_or_default(), "")?.to_owned();
        let first = owner.split(rakazo_core::js::is_space).next();
        (name.unwrap_or_default(), first.unwrap_or_default().into())
    };
    Ok(Object::from_iter([
        ("id", Value::from(row.try_get::<_, String>(0)?)),
        ("botId", row.try_get::<_, String>(1)?.into()),
        ("peerBotName", name.into()),
        ("peerOwnerLabel", owner.into()),
        ("status", status.into()),
        ("incoming", is_incoming.into()),
    ])
    .into())
}

pub async fn list(call: &Call) -> Result<Vec<Value>, Error> {
    let db = across(call);
    let bots = own_bots(call, &db).await?;
    let sql = format!(
        r#"{SEEN} WHERE link."requesterBotId" = ANY($1) OR link."targetBotId" = ANY($1) ORDER BY link."updatedAt" DESC"#
    );
    let rows = db.rows(&sql, &[&bots]).await?;
    rows.iter().map(shown).collect()
}

/// Turns down one that somebody asked for and that is still open.
pub async fn decline(call: &Call, id: &str) -> Result<Value, Error> {
    let db = across(call);
    let bots = own_bots(call, &db).await?;
    let sql = r#"UPDATE "agent_connections" SET "status" = 'declined', "updatedAt" = $3
        WHERE "id" = $2 AND "targetBotId" = ANY($1) AND "status" = 'pending'"#;
    let params: [&dyn Param; 3] = [&bots, &id, &Timestamp::now()];
    if db.execute(sql, &params).await? == 0 {
        return Err(not_found());
    }
    let sql = format!(r#"{SEEN} WHERE link."id" = $2"#);
    let row = db.first(&sql, &[&bots, &id]).await?;
    shown(&row.ok_or(Error::Missing)?)
}

/// The invitation goes with it unless it was delivered. Until the transaction ends nobody can ask
/// anew, so that a new invitation is never the one taken back.
pub async fn revoke(call: &Call, id: &str) -> Result<(), Error> {
    let db = across(call);
    let bots = own_bots(call, &db).await?;
    let tx = db.begin(Options::default()).await?;
    let sql = r#"UPDATE "agent_connections" SET "status" = 'revoked', "updatedAt" = $3
        WHERE "id" = $2 AND ("requesterBotId" = ANY($1) OR "targetBotId" = ANY($1))
        RETURNING "requesterBotId", "targetBotId""#;
    let params: [&dyn Param; 3] = [&bots, &id, &Timestamp::now()];
    let row = tx.first(sql, &params).await?.ok_or_else(not_found)?;
    let (from, to): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let sql = r#"DELETE FROM "messaging_outbound" WHERE "idempotencyKey" = $1
        AND ("status" IN ('pending', 'retry') OR ("status" = 'sent' AND "providerHandle" IS NULL))"#;
    let key = format!("connect:{from}:{to}");
    tx.execute(sql, &[&key]).await?;
    tx.commit().await?;
    Ok(())
}
