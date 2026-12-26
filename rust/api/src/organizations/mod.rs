//! Organizations and what their admins share. Mirrors `packages/db/src/spaces/organization-items.ts`
//! and the parts of `organization-members.ts` and `organizations.ts` others build on.

pub mod domains;
pub mod inventory;
pub mod invitations;
pub mod joining;
pub mod listing;
pub mod members;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::error::Error as DatabaseError;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;

use crate::auth::session::Actor;
use crate::rpc::error::Error;

/// Someone who belongs to an organization only through Spaces they were invited to.
pub const GUEST: &str = "guest";

/// Holds for a row of "organization" named `$` while its default Space is not being deleted.
const LIVE: &str = r#"EXISTS (SELECT 1 FROM "spaces" AS live WHERE live."organizationId" = $
    AND live."isDefault" AND live."deletingAt" IS NULL)"#;

/// The condition that the organization `id` names is not being deleted.
pub fn live(id: &str) -> String {
    LIVE.replace('$', id)
}

/// Holds for a row of `item` that an organization shares with every member of its Spaces. Guests
/// never reach it. The parameters hold the Space and the member.
pub fn item_in(item: &str, space: &str, user: &str) -> String {
    let live = live(r#"home."organizationId""#);
    // The organization is the same for every row, so that Postgres looks for it once.
    format!(
        r#"({item}."organizationId" = (SELECT home."organizationId" FROM "spaces" AS home WHERE home."id" = {space}
        AND EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = home."organizationId"
            AND "userId" = {user} AND "role" <> 'guest') AND {live}))"#
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Admin,
    Member,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }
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

/// A person's role in an organization that is not being deleted, or nothing for a guest.
pub async fn member_role(
    db: &impl Queries,
    organization: &str,
    user_id: &str,
) -> Result<Option<Role>, Error> {
    let sql = format!(
        r#"SELECT "role" FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 AND "role" <> $3 AND {}"#,
        live("$1")
    );
    let row = db.first(&sql, &[&organization, &user_id, &GUEST]).await?;
    let stored: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
    Ok(stored.map(|stored| role(&stored)))
}

/// Holds an organization's members as they are until the transaction ends, for its owner or an
/// admin. Someone who does not belong to it does not learn that it exists.
pub async fn manage(tx: &Transaction, organization: &str, user_id: &str) -> Result<Role, Error> {
    lock_members(tx, organization).await?;
    match member_role(tx, organization, user_id).await? {
        None => Err(Error::Missing),
        Some(Role::Member) => Err(admin_required().into()),
        Some(role) => Ok(role),
    }
}

pub async fn lock_members(tx: &Transaction, organization: &str) -> Result<(), Error> {
    lock(tx, &format!("organization-members:{organization}")).await
}

/// The oldest organization a person owns that is not being deleted.
pub async fn owned_by(db: &impl Queries, user_id: &str) -> Result<Option<String>, DatabaseError> {
    let sql = format!(
        r#"SELECT "organizationId", "role" FROM "member" WHERE "userId" = $1 AND {} ORDER BY "createdAt""#,
        live(r#""member"."organizationId""#)
    );
    for row in db.rows(&sql, &[&user_id]).await? {
        if role(row.try_get(1)?) == Role::Owner {
            return Ok(Some(row.try_get(0)?));
        }
    }
    Ok(None)
}

/// What members of a Space use besides their own things.
pub struct Sharing {
    /// The organization whose things the member can use here. Guests use none.
    pub organization: Option<String>,
    /// Whether the plugins that members add themselves can be used. This binds guests as well.
    pub personal_plugins: bool,
}

pub async fn sharing(db: &impl Queries, actor: &Actor) -> Result<Sharing, Error> {
    let sql = format!(
        r#"SELECT space."organizationId", organization."allowPersonalPlugins",
            EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = space."organizationId"
                AND "userId" = $2 AND "role" <> $3)
        FROM "spaces" AS space
        JOIN "organization" AS organization ON organization."id" = space."organizationId"
        WHERE space."id" = $1 AND {}"#,
        live(r#"space."organizationId""#)
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &GUEST];
    let Some(row) = db.first(&sql, &params).await? else {
        return Ok(Sharing {
            organization: None,
            personal_plugins: false,
        });
    };
    let organization: String = row.try_get(0)?;
    Ok(Sharing {
        organization: row.try_get::<_, bool>(2)?.then_some(organization),
        personal_plugins: row.try_get(1)?,
    })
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

/// The same, for who wants to share something.
pub async fn require_managed(db: &impl Queries, actor: &Actor) -> Result<String, Error> {
    let message = "Only organization admins can share items.";
    let managed = managed(db, actor).await?;
    managed.ok_or_else(|| ClientError::new(Kind::Forbidden, message).into())
}

/// The same as `managed`, held until the transaction ends.
pub async fn lock_managed(tx: &Transaction, actor: &Actor) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1"#;
    let Some(row) = tx.first(sql, &[&actor.space_id]).await? else {
        return Ok(None);
    };
    let organization: String = row.try_get(0)?;
    lock_members(tx, &organization).await?;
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
