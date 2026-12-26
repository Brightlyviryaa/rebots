//! Making Spaces and finding a person's own. Mirrors the creating half of
//! `packages/db/src/spaces/spaces.ts` and of `account/bootstrap-user.ts`.

pub mod departure;
pub mod enrollment;
pub mod invites;
pub mod members;
pub mod navigation;
pub mod overrides;
pub mod policy;

use std::sync::Arc;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, trim};
use rakazo_core::names::is_readable;
use rakazo_db::Database;
use rakazo_db::content::crypto::DataKey;
use rakazo_db::query::{Isolation, Options, Queries, Scoped, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use uuid::Uuid;

use crate::accounts;
use crate::auth::session::Actor;
use crate::memory;
use crate::organizations::{GUEST, Role, lock, owned_by, role};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What the memory of a Space starts with.
pub const NEW_MEMORY: &str = "# Space memory\n\n";

/// How many Spaces one person has in an organization.
pub const MAX_PER_MEMBER: usize = 32;

pub fn limit_reached() -> Error {
    ClientError::new(Kind::BadRequest, "Space limit reached").into()
}

pub fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Space not found").into()
}

pub fn paused() -> Error {
    let refused = ClientError::new(Kind::Forbidden, "This space is paused");
    refused.with_code("SPACE_PAUSED").into()
}

pub fn being_deleted() -> Error {
    ClientError::new(Kind::Conflict, "Space deletion is already in progress").into()
}

/// The name without the space around it, or nothing when no person could read it.
pub fn name(given: &str) -> Result<Option<&str>, Failure> {
    let name = trim(given);
    Ok((length(name) <= 60 && is_readable(name)?).then_some(name))
}

/// The organization whose Spaces a person sees around this one: its own, or for a guest the
/// oldest they own.
pub async fn home_organization(db: &impl Queries, actor: &Actor) -> Result<String, Error> {
    let sql = r#"SELECT placed."organizationId", member."role" FROM "space_members" AS placed
        JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
        WHERE placed."spaceId" = $1 AND placed."userId" = $2"#;
    let row = db.first(sql, &[&actor.space_id, &actor.user_id]).await?;
    let row = row.ok_or(Error::Missing)?;
    if row.try_get::<_, &str>(1)? == GUEST {
        return owned_by(db, &actor.user_id).await?.ok_or(Error::Missing);
    }
    Ok(row.try_get(0)?)
}

/// Room for a transaction that makes a Space's first key, which a remote key manager may wrap.
pub fn creating(db: &Database) -> Options {
    let mut options = Options::default();
    let ring = db.vault().ring();
    if ring.encrypts() {
        options.budget += ring.provider().wrap_timeout().unwrap_or_default();
    }
    options
}

/// Makes the first key of a Space with the Space itself, unless there is no encryption.
async fn first_key(
    db: &Database,
    tx: &Transaction,
    space_id: &str,
) -> Result<Option<Arc<DataKey>>, Error> {
    let ring = db.vault().ring();
    if !ring.encrypts() {
        return Ok(None);
    }
    let (record, key) = ring.initial(space_id).await?;
    let sql = r#"INSERT INTO "space_keys" ("id", "spaceId", "version", "masterKeyId", "wrappedKey", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6)"#;
    let params: [&dyn Param; 6] = [
        &record.id,
        &record.space_id,
        &record.version,
        &record.master_key_id,
        &record.wrapped_key,
        &Timestamp::now(),
    ];
    tx.execute(sql, &params).await?;
    Ok(Some(key))
}

/// Starts a new Space's memory.
async fn seed_memory(
    db: &Database,
    tx: &Transaction,
    space_id: &str,
    user_id: &str,
    content: &str,
) -> Result<(), Error> {
    let vault = match first_key(db, tx, space_id).await? {
        Some(key) => db.vault().with_initial(key),
        None => db.vault().clone(),
    };
    memory::store::start(&vault, tx, space_id, user_id, None, content).await
}

/// A Space to make, with the person it is made for as its owner.
pub struct New<'a> {
    pub id: &'a str,
    pub organization_id: &'a str,
    pub user_id: &'a str,
    pub name: &'a str,
    /// Whether it is the one its organization cannot be without.
    pub default: bool,
    /// What its memory starts with.
    pub memory: &'a str,
}

impl New<'_> {
    pub async fn create(&self, db: &Database, tx: &Transaction) -> Result<(), Error> {
        let Self {
            id,
            organization_id,
            user_id,
            ..
        } = self;
        let now = Timestamp::now();
        let sql = r#"INSERT INTO "spaces" ("id", "organizationId", "name", "isDefault", "createdByUserId", "createdAt")
            VALUES ($1, $2, $3, $4, $5, $6)"#;
        let params: [&dyn Param; 6] = [
            id,
            organization_id,
            &Name(self.name),
            &self.default,
            user_id,
            &now,
        ];
        tx.execute(sql, &params).await?;
        let sql = r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
            VALUES ($1, $2, $3, $4, 'owner', $5)"#;
        let member = Uuid::new_v4().to_string();
        let params: [&dyn Param; 5] = [&member, id, organization_id, user_id, &now];
        tx.execute(sql, &params).await?;
        seed_memory(db, tx, id, user_id, self.memory).await?;
        let sql = r#"INSERT INTO "notification_preferences" ("id", "spaceId", "userId") VALUES ($1, $2, $3)"#;
        tx.execute(sql, &[&row_id::create()?, id, user_id]).await?;
        Ok(())
    }
}

/// What the caller sees in another of their Spaces. Membership is checked first, so a Space id
/// from outside never opens its rows by itself.
pub async fn enter(call: &Call, space_id: &str) -> Result<Scoped, Error> {
    let user_id = &call.actor.user_id;
    let sql = r#"SELECT (SELECT "pausedAt" IS NOT NULL FROM "spaces" WHERE "id" = $1)
        FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let row = call.db.first(sql, &[&space_id, user_id]).await?;
    match row.ok_or_else(not_found)?.try_get(0)? {
        Some(true) => Err(paused()),
        _ => Ok(call.services.db.tenant(space_id, user_id)),
    }
}

/// Makes a Space for a member and answers its id. From one that somebody shared, the new Space
/// goes in the person's own organization.
pub async fn create(call: &Call, name: &str) -> Result<String, Error> {
    let db = &call.services.db;
    let user_id = &call.actor.user_id;
    let system = db.system("create a Space for its member");
    let id = Uuid::new_v4().to_string();
    retry_conflicts(|| async {
        let tx = system.begin(creating(db)).await?;
        let organization = home_organization(&tx, &call.actor).await?;
        lock(&tx, &format!("organization-spaces:{organization}")).await?;
        // Held by everything that adds the person to a Space, which then counts anew.
        let sql =
            r#"SELECT "role" FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 FOR UPDATE"#;
        let member = tx.first(sql, &[&organization, user_id]).await?;
        let stored: Option<String> = member.map(|row| row.try_get(0)).transpose()?;
        if stored.is_none_or(|stored| stored == GUEST) {
            let message = "Only full organization members can create a space";
            return Err(ClientError::new(Kind::Forbidden, message).into());
        }
        accounts::lock_setup(&tx, user_id).await?;
        let sql = r#"SELECT 1 FROM "spaces"
            WHERE "organizationId" = $1 AND "isDefault" AND "deletingAt" IS NOT NULL LIMIT 1"#;
        if tx.first(sql, &[&organization]).await?.is_some() {
            return Err(being_deleted());
        }
        if places(&tx, &organization, user_id).await? >= MAX_PER_MEMBER {
            return Err(limit_reached());
        }
        let space = New {
            id: &id,
            organization_id: &organization,
            user_id,
            name,
            default: false,
            memory: NEW_MEMORY,
        };
        space.create(db, &tx).await?;
        tx.commit().await?;
        Ok(())
    })
    .await?;
    Ok(id)
}

/// How many Spaces of an organization a person belongs to.
async fn places(tx: &Transaction, organization: &str, user_id: &str) -> Result<usize, Error> {
    let sql = r#"SELECT 1 FROM "space_members" WHERE "organizationId" = $1 AND "userId" = $2"#;
    Ok(tx.rows(sql, &[&organization, &user_id]).await?.len())
}

/// Waits for whoever changes the Space's list of content, and holds it until the transaction ends.
/// A Space that is going or paused takes nothing new.
pub async fn lock_for_content(tx: &Transaction, actor: &Actor) -> Result<(), Error> {
    lock(tx, &actor.space_id).await?;
    let sql = r#"SELECT space."deletingAt" IS NOT NULL, space."pausedAt" IS NOT NULL
        FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
        WHERE placed."spaceId" = $1 AND placed."userId" = $2"#;
    let row = tx.first(sql, &[&actor.space_id, &actor.user_id]).await?;
    let row = row.ok_or(Error::Missing)?;
    if row.try_get(0)? {
        return Err(being_deleted());
    }
    if row.try_get(1)? {
        return Err(paused());
    }
    Ok(())
}

/// Refuses work for a Space that is going or paused, and holds off both until the transaction ends.
pub async fn assert_works(tx: &Transaction, space: &str) -> Result<(), Error> {
    let sql = "SELECT pg_advisory_xact_lock_shared(hashtextextended($1, 0))::text";
    tx.rows(sql, &[&space]).await?;
    let sql = r#"SELECT 1 FROM "spaces"
        WHERE "id" = $1 AND ("deletingAt" IS NOT NULL OR "pausedAt" IS NOT NULL)"#;
    match tx.first(sql, &[&space]).await? {
        Some(_) => Err(being_deleted()),
        None => Ok(()),
    }
}

/// Names a Space anew, for its owner and from another Space of the same organization.
pub async fn rename(call: &Call, db: &Scoped, space_id: &str, name: &str) -> Result<(), Error> {
    let user_id = &call.actor.user_id;
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    retry_conflicts(|| async {
        let tx = db.begin(options).await?;
        lock(&tx, space_id).await?;
        let sql = r#"SELECT "organizationId" FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
        let here = tx.first(sql, &[&call.actor.space_id, user_id]).await?;
        let here: String = here.ok_or(Error::Missing)?.try_get(0)?;
        let sql = r#"SELECT placed."role", space."deletingAt" IS NOT NULL
            FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
            WHERE placed."spaceId" = $1 AND placed."userId" = $2 AND placed."organizationId" = $3"#;
        let row = tx.first(sql, &[&space_id, user_id, &here]).await?;
        let row = row.ok_or_else(not_found)?;
        if row.try_get::<_, &str>(0)? != "owner" {
            let message = "Only the space owner can rename it";
            return Err(ClientError::new(Kind::Forbidden, message).into());
        }
        if row.try_get(1)? {
            return Err(being_deleted());
        }
        let sql = r#"UPDATE "spaces" SET "name" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[&space_id, &Name(name)]).await?;
        tx.commit().await?;
        Ok(())
    })
    .await
}

pub async fn is_paused(db: &impl Queries, space: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "spaces" WHERE "id" = $1 AND "pausedAt" IS NOT NULL"#;
    Ok(db.first(sql, &[&space]).await?.is_some())
}

/// The Spaces the member belongs to that are not being deleted.
pub async fn own_spaces(db: &impl Queries, actor: &Actor) -> Result<Vec<String>, Error> {
    let sql = r#"SELECT member."spaceId" FROM "space_members" AS member
        JOIN "spaces" AS space ON space."id" = member."spaceId"
        WHERE member."userId" = $1 AND space."deletingAt" IS NULL"#;
    let rows = db.rows(sql, &[&actor.user_id]).await?;
    let spaces = rows.iter().map(|row| Ok(row.try_get(0)?));
    spaces.collect()
}

pub async fn is_in_all(db: &impl Queries, actor: &Actor, spaces: &[String]) -> Result<bool, Error> {
    let own = own_spaces(db, actor).await?;
    Ok(spaces.iter().all(|space| own.contains(space)))
}

pub async fn is_owner(db: &impl Queries, space_id: &str, user_id: &str) -> Result<bool, Error> {
    let sql = r#"SELECT "role" FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let row = db.first(sql, &[&space_id, &user_id]).await?;
    let stored: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
    Ok(stored.is_some_and(|stored| role(&stored) == Role::Owner))
}

/// Refuses anybody but an owner of the Space.
pub async fn require_owner(db: &impl Queries, space_id: &str, user_id: &str) -> Result<(), Error> {
    match is_owner(db, space_id, user_id).await? {
        true => Ok(()),
        false => Err(owner_required()),
    }
}

pub fn owner_required() -> Error {
    ClientError::new(Kind::Forbidden, "Only the space owner can do that").into()
}
