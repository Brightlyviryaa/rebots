//! Bots as their Space's members reach them. Mirrors `getBot` in
//! `packages/db/src/bots/bot-repository.ts` and `packages/db/src/bots/member-threads.ts`.

use rakazo_contract::value::Value;
use rakazo_db::query::Queries;
use rakazo_db::row_id;

use crate::routes::space_owner;
use crate::rpc::Call;
use crate::rpc::error::Error;

pub struct Bot {
    pub id: String,
    /// Who made it.
    pub user_id: String,
    pub browser_egress: Value,
}

/// A bot of the actor's Space that they may use and that is not archived. A private bot gets its
/// chat with them here, as every read of it does.
pub async fn get(call: &Call, bot_id: &str) -> Result<Bot, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let sql = r#"SELECT bot."userId", bot."browserEgress", bot."conversationMode" = 'private',
            bot."access" <> 'selected' OR bot."userId" = $3 OR EXISTS (SELECT 1 FROM "bot_members" AS member
                WHERE member."botId" = bot."id" AND member."userId" = $3)
        FROM "bots" AS bot WHERE bot."id" = $1 AND bot."spaceId" = $2 AND bot."archivedAt" IS NULL"#;
    let row = call.db.first(sql, &[&bot_id, space, user]).await?;
    let row = row.ok_or(Error::Missing)?;
    let open: bool = row.try_get(3)?;
    if !open && !space_owner(call).await? {
        return Err(Error::Missing);
    }
    if row.try_get(2)? {
        member_thread(call, bot_id).await?;
    }
    let egress: Option<serde_json::Value> = row.try_get(1)?;
    Ok(Bot {
        id: bot_id.to_owned(),
        user_id: row.try_get(0)?,
        browser_egress: egress.into(),
    })
}

/// The member's own chat with a private bot, made when it is first needed.
pub async fn member_thread(call: &Call, bot_id: &str) -> Result<String, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let sql = r#"SELECT "id" FROM "threads" WHERE "memberBotId" = $1 AND "memberUserId" = $2"#;
    if let Some(row) = call.db.first(sql, &[&bot_id, user]).await? {
        return Ok(row.try_get(0)?);
    }
    let made = r#"INSERT INTO "threads" ("id", "spaceId", "memberBotId", "memberUserId", "userId")
        VALUES ($1, $2, $3, $4, $4) ON CONFLICT DO NOTHING"#;
    call.db
        .execute(made, &[&row_id::create()?, space, &bot_id, user])
        .await?;
    let row = call.db.first(sql, &[&bot_id, user]).await?;
    let missing = || rakazo_core::failure::Failure::new("Member chat was not created");
    Ok(row.ok_or_else(missing)?.try_get(0)?)
}
