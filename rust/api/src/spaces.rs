//! Making Spaces and finding a person's own. Mirrors the creating half of
//! `packages/db/src/spaces/spaces.ts` and of `account/bootstrap-user.ts`.

use std::sync::Arc;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, trim};
use rakazo_core::names::is_readable;
use rakazo_db::Database;
use rakazo_db::content::crypto::DataKey;
use rakazo_db::content::models::MEMORY_DOCUMENT;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use uuid::Uuid;

use crate::auth::session::Actor;
use crate::memory::INDEX;
use crate::organizations::{GUEST, owned_by};
use crate::rpc::error::Error;

/// How many Spaces one person has in an organization.
pub const MAX_PER_MEMBER: usize = 32;

pub fn limit_reached() -> Error {
    ClientError::new(Kind::BadRequest, "Space limit reached").into()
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
    let id = row_id::create()?;
    let at = RowRef {
        id: &id,
        owner: user_id,
        space_id: Some(space_id),
    };
    let given = [("content", Content::Text(content.to_owned()))];
    let sealed = vault.seal(&MEMORY_DOCUMENT, &at, Write::Create, &given);
    let missing = || Failure::new("The memory was not sealed");
    let content = sealed
        .await?
        .values
        .into_iter()
        .next()
        .ok_or_else(missing)?;
    let sql = r#"INSERT INTO "memory_documents"
        ("id", "spaceId", "userId", "scope", "path", "content", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, 'user', $4, $5, $6, $6)"#;
    let params: [&dyn Param; 6] = [
        &id,
        &space_id,
        &user_id,
        &INDEX,
        &content,
        &Timestamp::now(),
    ];
    tx.execute(sql, &params).await?;
    Ok(())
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
