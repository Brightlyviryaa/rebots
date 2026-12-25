//! Making an organization and joining one. Mirrors `packages/db/src/spaces/organizations.ts` and
//! the joining half of `organization-members.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Database;
use rakazo_db::query::{Queries, Scoped, Transaction, retry_conflicts};
use rakazo_db::value::{Name, Param, Timestamp};
use uuid::Uuid;

use super::invitations::{self, find};
use super::{GUEST, Role, live, lock, lock_members};
use crate::accounts;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::{self, MAX_PER_MEMBER, NEW_MEMORY, being_deleted, limit_reached};

/// How many organizations one person owns.
const MAX_OWNED: i64 = 10;
/// The Space each person gets when they join, theirs alone until they share it.
const OWN_SPACE: &str = "Personal";

const FIRST_SPACE_MEMORY: &str =
    "# Space memory\n\nPreferences and context kept within this space live here.\n";

/// Makes an organization the person owns, with a default Space of the same id. Answers the id.
pub async fn create(call: &Call, name: &str) -> Result<String, Error> {
    let db = &call.services.db;
    let user_id = &call.actor.user_id;
    let system = db.system("create an organization for its owner");
    let id = Uuid::new_v4().to_string();
    retry_conflicts(|| async {
        let tx = system.begin(spaces::creating(db)).await?;
        // One at a time, so the limit holds.
        lock(&tx, &format!("organizations:{user_id}")).await?;
        accounts::lock_setup(&tx, user_id).await?;
        let sql = format!(
            r#"SELECT count(*) FROM "member" WHERE "userId" = $1 AND "role" LIKE '%owner%' AND {}"#,
            live(r#""member"."organizationId""#)
        );
        let owned = tx.first(&sql, &[user_id]).await?;
        let owned: i64 = owned.ok_or(Error::Missing)?.try_get(0)?;
        if owned >= MAX_OWNED {
            let message = format!("You can have up to {MAX_OWNED} organizations.");
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        let now = Timestamp::now();
        let sql = r#"INSERT INTO "organization" ("id", "name", "slug", "createdAt") VALUES ($1, $2, $3, $4)"#;
        let slug = format!("org-{}", Uuid::new_v4());
        let params: [&dyn Param; 4] = [&id, &Name(name), &slug, &now];
        tx.execute(sql, &params).await?;
        add_member(&tx, &id, user_id, Role::Owner).await?;
        let space = spaces::New {
            id: &id,
            organization_id: &id,
            user_id,
            name,
            default: true,
            memory: FIRST_SPACE_MEMORY,
        };
        space.create(db, &tx).await?;
        tx.commit().await?;
        Ok::<_, Error>(())
    })
    .await?;
    Ok(id)
}

async fn add_member(
    tx: &Transaction,
    organization: &str,
    user_id: &str,
    role: Role,
) -> Result<String, Error> {
    let id = Uuid::new_v4().to_string();
    let sql = r#"INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt")
        VALUES ($1, $2, $3, $4, $5)"#;
    let params: [&dyn Param; 5] = [
        &id,
        &organization,
        &user_id,
        &role.name(),
        &Timestamp::now(),
    ];
    tx.execute(sql, &params).await?;
    Ok(id)
}

pub struct Joined {
    pub organization_id: String,
    /// Where the person lands.
    pub space_id: String,
    /// The Spaces the organization shares with everyone who joins.
    pub enrolled: Vec<String>,
}

/// Joins the organization an invitation is for. The invitation is used up as the member is added,
/// so it is used at most once. Someone new lands in a Space of their own.
pub async fn accept(call: &Call, invitation: &str) -> Result<Joined, Error> {
    let db = &call.services.db;
    let user_id = &call.actor.user_id;
    let system = db.system("join an organization by invitation");
    retry_conflicts(|| async {
        let tx = system.begin(spaces::creating(db)).await?;
        // An invalid link is refused before it waits for anybody else's change.
        let organization = find(call, &tx, invitation).await?.organization_id;
        if !lock_join(&tx, &organization, user_id).await? {
            return Err(invitations::not_found());
        }
        // Checked again under the locks, where it can no longer change.
        let found = find(call, &tx, invitation).await?;
        let sql = r#"UPDATE "invitation" SET "status" = 'accepted'
            WHERE "id" = $1 AND "organizationId" = $2 AND "status" = 'pending' AND "expiresAt" > $3"#;
        let params: [&dyn Param; 3] = [&found.id, &organization, &Timestamp::now()];
        if tx.execute(sql, &params).await? != 1 {
            return Err(invitations::not_found());
        }
        let joined = join(db, &tx, organization, user_id, found.role).await?;
        tx.commit().await?;
        Ok(joined)
    })
    .await
}

/// Holds what a join depends on until the transaction ends: the organization's members and Spaces,
/// the person, and their membership. False when the organization or the person is going away.
async fn lock_join(tx: &Transaction, organization: &str, user_id: &str) -> Result<bool, Error> {
    lock_members(tx, organization).await?;
    // A Space made here waits for a deletion of the organization, or is refused by it.
    lock(tx, &format!("organization-spaces:{organization}")).await?;
    if !lock_person(tx, organization, user_id).await? {
        return Ok(false);
    }
    // The owner's account deletion claims this Space before it checks who else belongs, so it
    // either waits for this join and sees it, or this join sees the claim.
    let sql = r#"SELECT 1 FROM "spaces"
        WHERE "organizationId" = $1 AND "isDefault" AND "deletingAt" IS NULL FOR SHARE"#;
    if tx.first(sql, &[&organization]).await?.is_none() {
        return Ok(false);
    }
    accounts::lock_setup(tx, user_id).await?;
    Ok(true)
}

/// Holds the organization, the person and their membership, so that one join of theirs runs at a
/// time even before they are a member. False when either is gone.
pub async fn lock_person(
    tx: &Transaction,
    organization: &str,
    user_id: &str,
) -> Result<bool, Error> {
    lock(tx, &format!("organization-join:{organization}:{user_id}")).await?;
    let sql = r#"SELECT 1 FROM "organization" AS made
        JOIN "user" AS person ON person."id" = $2 AND person."deactivatedAt" IS NULL
        WHERE made."id" = $1 FOR SHARE OF made, person"#;
    if tx.first(sql, &[&organization, &user_id]).await?.is_none() {
        return Ok(false);
    }
    // Adding someone by hand, making a Space and sharing one take this row before they count.
    let sql = r#"SELECT 1 FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 FOR UPDATE"#;
    tx.rows(sql, &[&organization, &user_id]).await?;
    Ok(true)
}

/// The database adds every new member to the organization's default Space, which is its owner's
/// own. This takes them out again.
pub async fn undo_default_place(
    tx: &Transaction,
    member: &str,
    user_id: &str,
) -> Result<(), Error> {
    let sql = r#"DELETE FROM "space_members" WHERE "id" = $1 AND "userId" = $2"#;
    let added = format!("default-space-member:{member}");
    tx.execute(sql, &[&added, &user_id]).await?;
    Ok(())
}

/// Makes the person a full member, whether they are new or were a guest.
async fn become_member(
    tx: &Transaction,
    organization: &str,
    user_id: &str,
    role: Role,
) -> Result<(), Error> {
    let sql = r#"SELECT "role" FROM "member" WHERE "organizationId" = $1 AND "userId" = $2"#;
    let Some(row) = tx.first(sql, &[&organization, &user_id]).await? else {
        let member = add_member(tx, organization, user_id, role).await?;
        return undo_default_place(tx, &member, user_id).await;
    };
    if row.try_get::<_, &str>(0)? != GUEST {
        return Err(invitations::already_member());
    }
    // A Space whose deletion began would live on with its content gone.
    let sql = r#"SELECT 1 FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
        WHERE placed."organizationId" = $1 AND placed."userId" = $2 AND space."deletingAt" IS NOT NULL LIMIT 1"#;
    if tx.first(sql, &[&organization, &user_id]).await?.is_some() {
        return Err(being_deleted());
    }
    let sql = r#"UPDATE "member" SET "role" = $3 WHERE "organizationId" = $1 AND "userId" = $2"#;
    tx.execute(sql, &[&organization, &user_id, &role.name()])
        .await?;
    Ok(())
}

async fn join(
    db: &Database,
    tx: &Transaction,
    organization: String,
    user_id: &str,
    role: Role,
) -> Result<Joined, Error> {
    become_member(tx, &organization, user_id, role).await?;
    let ids = |rows: Vec<rakazo_db::Row>| {
        let ids = rows.iter().map(|row| Ok(row.try_get(0)?));
        ids.collect::<Result<Vec<String>, Error>>()
    };
    // Held, so that nobody leaves a Space counted here before the next read.
    let sql = r#"SELECT "id" FROM "space_members" WHERE "organizationId" = $1 AND "userId" = $2
        ORDER BY "id" FOR KEY SHARE"#;
    let already = tx.rows(sql, &[&organization, &user_id]).await?.len();
    // Held until the person is in them, so no pause or deletion overtakes the join.
    let sql = r#"SELECT space."id" FROM "spaces" AS space
        WHERE space."organizationId" = $1 AND NOT space."isDefault" AND space."deletingAt" IS NULL
            AND space."pausedAt" IS NULL AND space."enrollOrganizationMembers"
            AND NOT EXISTS (SELECT 1 FROM "space_members" AS placed
                WHERE placed."spaceId" = space."id" AND placed."userId" = $2)
        ORDER BY space."id" FOR SHARE OF space"#;
    let enrolled = ids(tx.rows(sql, &[&organization, &user_id]).await?)?;
    let total = already + enrolled.len();
    // Someone new always needs room for their own Space. A guest can land in one they have.
    if total > MAX_PER_MEMBER || total == MAX_PER_MEMBER && already == 0 {
        return Err(limit_reached());
    }
    let space_id = if total == MAX_PER_MEMBER {
        let sql = r#"SELECT space."id" FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
            WHERE placed."organizationId" = $1 AND placed."userId" = $2 AND space."pausedAt" IS NULL AND space."deletingAt" IS NULL
            ORDER BY placed."createdAt", placed."id" LIMIT 1 FOR SHARE OF space, placed"#;
        let open = ids(tx.rows(sql, &[&organization, &user_id]).await?)?;
        let landing = open.first().or(enrolled.first());
        landing.ok_or_else(limit_reached)?.clone()
    } else {
        let id = Uuid::new_v4().to_string();
        let space = spaces::New {
            id: &id,
            organization_id: &organization,
            user_id,
            name: OWN_SPACE,
            default: false,
            memory: NEW_MEMORY,
        };
        space.create(db, tx).await?;
        id
    };
    let sql = r#"INSERT INTO "space_members" ("id", "organizationId", "spaceId", "userId", "role", "createdAt")
        SELECT gen_random_uuid()::text, $1, space, $2, 'member', $3 FROM unnest($4::text[]) AS space"#;
    let params: [&dyn Param; 4] = [&organization, &user_id, &Timestamp::now(), &enrolled];
    tx.execute(sql, &params).await?;
    Ok(Joined {
        organization_id: organization,
        space_id,
        enrolled,
    })
}

/// Names an organization anew. False unless the person owns it.
pub async fn rename(
    db: &Scoped,
    organization: &str,
    user_id: &str,
    name: &str,
) -> Result<bool, Error> {
    let sql = format!(
        r#"UPDATE "organization" SET "name" = $3 WHERE "id" = $1 AND {}
            AND EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 AND "role" LIKE '%owner%')"#,
        live("$1")
    );
    let params: [&dyn Param; 3] = [&organization, &user_id, &Name(name)];
    Ok(db.execute(&sql, &params).await? > 0)
}
