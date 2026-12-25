//! Links that let somebody into one Space. Mirrors `packages/db/src/spaces/space-invites.ts`
//! and what `organization-members.ts` lets a Space's invites do. Emailing one stays with the
//! TypeScript API.

use std::fmt::Write;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_db::query::{Options, Queries, Scoped, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    MAX_PER_MEMBER, limit_reached, not_found, owner_required, paused, places, require_owner,
};
use crate::organizations::invitations::unproven;
use crate::organizations::joining::{lock_person, undo_default_place};
use crate::organizations::{GUEST, domains, lock, lock_members};
use crate::rpc::Call;
use crate::rpc::error::Error;

const DAY: i64 = 24 * 60 * 60 * 1000;
/// How long a link works, in milliseconds.
pub const LASTS: i64 = 7 * DAY;
/// Open links of one Space, so a lost or leaked batch stays small.
const MAX_OPEN: usize = 20;

/// One answer for unknown, expired and used links, so none can be told apart.
fn invalid() -> Error {
    ClientError::new(Kind::NotFound, "This invite link is invalid or has expired").into()
}

fn no_guests() -> Error {
    let message = "Only organization members can join this Space";
    ClientError::new(Kind::Forbidden, message).into()
}

/// Only the hash of a token is stored.
fn hashed(token: &str) -> String {
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(token) {
        // Writing to a string does not fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub struct Link {
    pub token: String,
    pub expires_at: Timestamp,
}

/// Makes a link that lets one person in, for an owner. An address given with it is one it will be
/// sent to by hand, which must be able to join.
pub async fn create(
    db: &Scoped,
    space_id: &str,
    owner: &str,
    email: Option<&str>,
) -> Result<Link, Error> {
    let mut token = [0; 32];
    getrandom::fill(&mut token)
        .map_err(|error| Failure::new(format!("the system gives no random numbers: {error}")))?;
    let token = URL_SAFE_NO_PAD.encode(token);
    let now = Timestamp::now();
    let expires_at = Timestamp(now.0 + LASTS);
    let tx = db.begin(Options::default()).await?;
    // One link at a time, so the limit holds, under the lock a handover takes.
    lock(&tx, space_id).await?;
    require_owner(&tx, space_id, owner).await?;
    // An owner who is being removed from the organization is a guest already, and invites nobody.
    let sql = r#"SELECT member."role" FROM "space_members" AS placed
        JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
        WHERE placed."spaceId" = $1 AND placed."userId" = $2"#;
    if let Some(row) = tx.first(sql, &[&space_id, &owner]).await?
        && row.try_get::<_, &str>(0)? == GUEST
    {
        return Err(owner_required());
    }
    let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1 AND "deletingAt" IS NULL"#;
    let space = tx.first(sql, &[&space_id]).await?;
    let organization: String = space.ok_or_else(not_found)?.try_get(0)?;
    let sql = r#"SELECT 1 FROM "space_invites" WHERE "spaceId" = $1 AND "acceptedAt" IS NULL AND "expiresAt" > $2"#;
    if tx.rows(sql, &[&space_id, &now]).await?.len() >= MAX_OPEN {
        let message = "Too many open invite links; wait for some to be used or expire";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    if let Some(email) = email {
        require_invitable(&tx, &organization, &trim(email).to_lowercase()).await?;
    }
    let sql = r#"INSERT INTO "space_invites" ("id", "spaceId", "tokenHash", "createdByUserId", "expiresAt", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6)"#;
    let params: [&dyn Param; 6] = [
        &row_id::create()?,
        &space_id,
        &hashed(&token),
        &owner,
        &expires_at,
        &now,
    ];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    Ok(Link { token, expires_at })
}

/// Refuses an address that could not join. Someone in the organization can always be invited to
/// another of its Spaces. Accepting checks again.
async fn require_invitable(tx: &Transaction, organization: &str, email: &str) -> Result<(), Error> {
    let sql = r#"SELECT "allowedDomains", "allowGuests" FROM "organization" WHERE "id" = $1"#;
    let row = tx.first(sql, &[&organization]).await?;
    let row = row.ok_or(Error::Missing)?;
    let allowed: Vec<String> = row.try_get(0)?;
    let guests: bool = row.try_get(1)?;
    if guests && domains::allow(&allowed, email) {
        return Ok(());
    }
    let sql = r#"SELECT 1 FROM "member" JOIN "user" AS person ON person."id" = member."userId"
        WHERE member."organizationId" = $1 AND member."role" <> $2 AND lower(person."email") = lower($3) LIMIT 1"#;
    if tx
        .first(sql, &[&organization, &GUEST, &email])
        .await?
        .is_some()
    {
        return Ok(());
    }
    Err(if guests {
        domains::not_invitable()
    } else {
        no_guests()
    })
}

/// Stops every link that is not used yet, for an owner.
pub async fn cancel(db: &Scoped, space_id: &str, owner: &str) -> Result<(), Error> {
    let tx = db.begin(Options::default()).await?;
    lock(&tx, space_id).await?;
    require_owner(&tx, space_id, owner).await?;
    let sql = r#"DELETE FROM "space_invites" WHERE "spaceId" = $1 AND "acceptedAt" IS NULL"#;
    tx.execute(sql, &[&space_id]).await?;
    tx.commit().await?;
    Ok(())
}

/// A link that is open, or that its reader used.
struct Invite {
    id: String,
    space_id: String,
    space_name: String,
    default: bool,
    organization_id: String,
    inviter_name: String,
    policy: Policy,
    already_member: bool,
}

/// Who may come into an organization's Spaces from outside it.
struct Policy {
    allowed_domains: Vec<String>,
    guests: bool,
}

impl Policy {
    fn is_open(&self) -> bool {
        self.guests && self.allowed_domains.is_empty()
    }

    /// Refuses somebody from outside who may not come in. The organization's own members may join
    /// any of its Spaces.
    async fn enforce(
        &self,
        call: &Call,
        db: &impl Queries,
        organization: &str,
    ) -> Result<(), Error> {
        if self.is_open() {
            return Ok(());
        }
        let user_id = &call.actor.user_id;
        let sql = r#"SELECT 1 FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 AND "role" <> $3"#;
        let member = db.first(sql, &[&organization, user_id, &GUEST]).await?;
        if member.is_some() {
            return Ok(());
        }
        if !self.guests {
            return Err(no_guests());
        }
        let sql = r#"SELECT "email", "emailVerified" FROM "user" WHERE "id" = $1"#;
        let person = db.first(sql, &[user_id]).await?;
        let person = person.ok_or_else(domains::not_joinable)?;
        if !domains::allow(&self.allowed_domains, person.try_get(0)?) {
            return Err(domains::not_joinable());
        }
        if call.services.site.sends_email && !person.try_get::<_, bool>(1)? {
            return Err(unproven());
        }
        Ok(())
    }
}

async fn find(db: &impl Queries, token: &str, user_id: &str) -> Result<Invite, Error> {
    let sql = r#"SELECT sent."id", sent."spaceId", space."name", space."isDefault", space."organizationId", inviter."name",
            made."allowedDomains", made."allowGuests",
            EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = sent."spaceId" AND "userId" = $2),
            sent."acceptedAt" IS NULL AND sent."expiresAt" > $3, sent."acceptedByUserId" IS NOT DISTINCT FROM $2
        FROM "space_invites" AS sent JOIN "spaces" AS space ON space."id" = sent."spaceId" AND space."deletingAt" IS NULL
        JOIN "organization" AS made ON made."id" = space."organizationId"
        JOIN "user" AS inviter ON inviter."id" = sent."createdByUserId"
        WHERE sent."tokenHash" = $1"#;
    let params: [&dyn Param; 3] = [&hashed(token), &user_id, &Timestamp::now()];
    let row = db.first(sql, &params).await?.ok_or_else(invalid)?;
    let already_member: bool = row.try_get(8)?;
    // The person who used a link can open it again while they still belong to the Space.
    let usable = row.try_get(9)? || already_member && row.try_get(10)?;
    if !usable {
        return Err(invalid());
    }
    Ok(Invite {
        id: row.try_get(0)?,
        space_id: row.try_get(1)?,
        space_name: row.try_get(2)?,
        default: row.try_get(3)?,
        organization_id: row.try_get(4)?,
        inviter_name: row.try_get(5)?,
        policy: Policy {
            allowed_domains: row.try_get(6)?,
            guests: row.try_get(7)?,
        },
        already_member,
    })
}

/// What a link opens, for whoever holds it.
pub async fn preview(call: &Call, token: &str) -> Result<Value, Error> {
    let invite = find(&call.db, token, &call.actor.user_id).await?;
    if !invite.already_member {
        let organization = &invite.organization_id;
        invite.policy.enforce(call, &call.db, organization).await?;
    }
    let shown: Object = [
        ("spaceId", Value::from(invite.space_id)),
        ("spaceName", invite.space_name.into()),
        ("inviterName", invite.inviter_name.into()),
        ("alreadyMember", invite.already_member.into()),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}

pub struct Accepted {
    pub space_id: String,
    pub organization_id: String,
    /// False for somebody who belonged to the Space before, which leaves the link unused.
    pub joined: bool,
}

/// Joins the Space a link opens. The link is used up as the member is added, so it is used at
/// most once.
pub async fn accept(call: &Call, token: &str) -> Result<Accepted, Error> {
    retry_conflicts(|| async {
        let tx = call.db.begin(Options::default()).await?;
        let invite = find(&tx, token, &call.actor.user_id).await?;
        let joined = !invite.already_member && join(call, &tx, &invite, token).await?;
        tx.commit().await?;
        Ok(Accepted {
            space_id: invite.space_id,
            organization_id: invite.organization_id,
            joined,
        })
    })
    .await
}

async fn join(call: &Call, tx: &Transaction, invite: &Invite, token: &str) -> Result<bool, Error> {
    let user_id = &call.actor.user_id;
    let organization = &invite.organization_id;
    // An open organization's joins do not wait for each other. Its policy is read again below.
    if !invite.policy.is_open() {
        lock_members(tx, organization).await?;
    }
    lock(tx, &invite.space_id).await?;
    if !lock_person(tx, organization, user_id).await? {
        return Err(invalid());
    }
    // Joining the organization may have placed them here while this waited.
    let current = find(tx, token, user_id).await?;
    if current.already_member {
        return Ok(false);
    }
    current.policy.enforce(call, tx, organization).await?;
    if places(tx, organization, user_id).await? >= MAX_PER_MEMBER {
        return Err(limit_reached());
    }
    let now = Timestamp::now();
    let sql = r#"UPDATE "space_invites" SET "acceptedAt" = $2, "acceptedByUserId" = $3
        WHERE "id" = $1 AND "acceptedAt" IS NULL AND "expiresAt" > $2"#;
    if tx.execute(sql, &[&invite.id, &now, user_id]).await? != 1 {
        return Err(invalid());
    }
    let sql =
        r#"SELECT "pausedAt" IS NOT NULL FROM "spaces" WHERE "id" = $1 AND "deletingAt" IS NULL"#;
    let space = tx.first(sql, &[&invite.space_id]).await?;
    if space.ok_or_else(invalid)?.try_get(0)? {
        return Err(paused());
    }
    let sql = r#"SELECT 1 FROM "member" WHERE "organizationId" = $1 AND "userId" = $2"#;
    if tx.first(sql, &[organization, user_id]).await?.is_none() {
        let id = Uuid::new_v4().to_string();
        let sql = r#"INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt")
            VALUES ($1, $2, $3, $4, $5)"#;
        let params: [&dyn Param; 5] = [&id, organization, user_id, &GUEST, &now];
        tx.execute(sql, &params).await?;
        if !invite.default {
            undo_default_place(tx, &id, user_id).await?;
        }
    }
    let sql = r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
        VALUES ($1, $2, $3, $4, 'member', $5)
        ON CONFLICT ("spaceId", "userId") DO UPDATE SET "role" = 'member'"#;
    let id = Uuid::new_v4().to_string();
    let params: [&dyn Param; 5] = [&id, &invite.space_id, organization, user_id, &now];
    tx.execute(sql, &params).await?;
    Ok(true)
}
