//! Organizations and what their admins share. Mirrors `packages/db/src/spaces/organization-items.ts`
//! and the reading half of `organization-members.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;

use crate::auth::session::Actor;
use crate::rpc::error::Error;

/// Someone who belongs to an organization only through Spaces they were invited to.
pub const GUEST: &str = "guest";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Admin,
    Member,
}

/// The role shown and checked for a stored one, which can list several.
pub fn role(stored: &str) -> Role {
    let has = |wanted| stored.split(',').any(|role| role.trim() == wanted);
    if has("owner") {
        Role::Owner
    } else if has("admin") {
        Role::Admin
    } else {
        Role::Member
    }
}

pub fn admin_required() -> ClientError {
    let message = "Only the organization's owner and admins can do that";
    ClientError::new(Kind::Forbidden, message)
}

/// The organization of this Space when the member is its owner or an admin, who manage what it
/// shares. One whose default Space is being deleted shares nothing any more.
pub async fn managed(db: &impl Queries, actor: &Actor) -> Result<Option<String>, Error> {
    let sql = r#"SELECT space."organizationId", member."role" FROM "spaces" AS space
        JOIN "member" ON "member"."organizationId" = space."organizationId"
        WHERE space."id" = $1 AND space."deletingAt" IS NULL
            AND "member"."userId" = $2 AND "member"."role" <> $3
            AND EXISTS (SELECT 1 FROM "spaces" AS live WHERE live."organizationId" = space."organizationId"
                AND live."isDefault" AND live."deletingAt" IS NULL)
        LIMIT 1"#;
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &GUEST];
    let Some(row) = db.first(sql, &params).await? else {
        return Ok(None);
    };
    let stored: String = row.try_get(1)?;
    Ok(match role(&stored) {
        Role::Member => None,
        Role::Owner | Role::Admin => Some(row.try_get(0)?),
    })
}

/// The same, held until the transaction ends.
pub async fn lock_managed(tx: &Transaction, actor: &Actor) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1"#;
    let Some(row) = tx.first(sql, &[&actor.space_id]).await? else {
        return Ok(None);
    };
    let organization: String = row.try_get(0)?;
    lock(tx, &format!("organization-members:{organization}")).await?;
    let sql = r#"SELECT "id" FROM "spaces"
        WHERE "organizationId" = $1 AND "isDefault" AND "deletingAt" IS NULL FOR SHARE"#;
    match tx.first(sql, &[&organization]).await? {
        Some(_) => managed(tx, actor).await,
        None => Ok(None),
    }
}

/// Waits for whoever holds this name, and holds it until the transaction ends.
pub async fn lock(tx: &Transaction, name: &str) -> Result<(), Error> {
    let sql = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))::text";
    tx.rows(sql, &[&name]).await?;
    Ok(())
}

/// Whether an organization shares this server with the member in this Space.
pub async fn shares_server(tx: &Transaction, actor: &Actor, server: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "mcp_servers" AS server WHERE server."id" = $1
        AND EXISTS (SELECT 1 FROM "spaces" AS live WHERE live."organizationId" = server."organizationId"
            AND live."isDefault" AND live."deletingAt" IS NULL)
        AND EXISTS (SELECT 1 FROM "spaces" WHERE "id" = $2 AND "organizationId" = server."organizationId")
        AND EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = server."organizationId"
            AND "userId" = $3 AND "role" <> $4)
        AND (server."organizationWide" OR EXISTS (SELECT 1 FROM "organization_mcp_server_spaces"
            WHERE "serverId" = server."id" AND "spaceId" = $2))"#;
    let params: [&dyn Param; 4] = [&server, &actor.space_id, &actor.user_id, &GUEST];
    Ok(tx.first(sql, &params).await?.is_some())
}
