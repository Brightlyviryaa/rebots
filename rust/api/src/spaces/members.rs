//! Who belongs to a Space. Mirrors the reading and adding half of
//! `packages/db/src/spaces/space-members.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::value::{Param, Timestamp};
use uuid::Uuid;

use super::{MAX_PER_MEMBER, limit_reached, not_found, owner_required, places, require_owner};
use crate::organizations::{GUEST, Role, admin_required, lock, role};
use crate::rpc::error::Error;

/// The person in the columns from `first` on: their id, name, address and picture.
pub fn person(row: &Row, first: usize) -> Result<Object, Error> {
    let shown = [
        ("userId", Value::from(row.try_get::<_, String>(first)?)),
        ("name", row.try_get::<_, String>(first + 1)?.into()),
        ("email", row.try_get::<_, String>(first + 2)?.into()),
        ("image", row.try_get::<_, Option<String>>(first + 3)?.into()),
    ];
    Ok(shown.into_iter().collect())
}

/// The Space's people with its owner first. An owner also sees whom they can add.
pub async fn listed(db: &Scoped, space_id: &str, viewer: &str) -> Result<Value, Error> {
    let sql = r#"SELECT placed."userId", person."name", person."email", person."image", placed."role", member."role"
        FROM "space_members" AS placed
        JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
        JOIN "user" AS person ON person."id" = placed."userId"
        WHERE placed."spaceId" = $1 ORDER BY placed."createdAt", placed."id""#;
    let rows = db.rows(sql, &[&space_id]).await?;
    let mut own = None;
    let mut members = Vec::with_capacity(rows.len());
    for row in &rows {
        let owner = role(row.try_get(4)?) == Role::Owner;
        let stored: &str = row.try_get(5)?;
        if row.try_get::<_, &str>(0)? == viewer {
            own = Some((owner, stored));
        }
        let mut shown = person(row, 0)?;
        shown.insert("role", if owner { "owner" } else { "member" });
        shown.insert("guest", stored == GUEST);
        members.push((owner, shown));
    }
    let (can_manage, in_organization) = own.ok_or_else(not_found)?;
    members.sort_by_key(|(owner, _)| !owner);
    let members: Vec<_> = members.into_iter().map(|(_, shown)| shown).collect();
    let sql = r#"SELECT space."name", space."organizationId", space."isDefault", space."enrollOrganizationMembers", made."name"
        FROM "spaces" AS space JOIN "organization" AS made ON made."id" = space."organizationId"
        WHERE space."id" = $1"#;
    let space = db.first(sql, &[&space_id]).await?;
    let space = space.ok_or_else(not_found)?;
    let mut shown: Object = [
        ("spaceName", Value::from(space.try_get::<_, String>(0)?)),
        ("members", members.into()),
        ("canManage", can_manage.into()),
        ("openInvites", 0.into()),
    ]
    .into_iter()
    .collect();
    if !can_manage {
        return Ok(shown.into());
    }
    let sql = r#"SELECT count(*)::int4 FROM "space_invites"
        WHERE "spaceId" = $1 AND "acceptedAt" IS NULL AND "expiresAt" > $2"#;
    let open = db.first(sql, &[&space_id, &Timestamp::now()]).await?;
    let open: i32 = open.ok_or(Error::Missing)?.try_get(0)?;
    shown.insert("openInvites", open);
    // Only a full member of the organization sees who else is in it: an owner whose removal is
    // still finishing is a guest already.
    let full = in_organization != GUEST;
    let organization: String = space.try_get(1)?;
    let addable = if full {
        addable(db, &organization, space_id).await?
    } else {
        Vec::new()
    };
    shown.insert("addable", addable);
    shown.insert("organizationName", space.try_get::<_, String>(4)?);
    let enrolls: bool = space.try_get(3)?;
    let may_enroll = enrolls || role(in_organization) != Role::Member;
    if !space.try_get::<_, bool>(2)? && full && may_enroll {
        shown.insert("enrollOrganizationMembers", enrolls);
    }
    Ok(shown.into())
}

/// The organization's full members outside this Space who have room for another one.
pub async fn addable(
    db: &impl Queries,
    organization: &str,
    space_id: &str,
) -> Result<Vec<Object>, Error> {
    let sql = r#"SELECT member."userId", person."name", person."email", person."image"
        FROM "member" JOIN "user" AS person ON person."id" = member."userId"
        WHERE member."organizationId" = $1 AND member."role" <> $2
            AND NOT EXISTS (SELECT 1 FROM "space_members" AS placed WHERE placed."spaceId" = $3
                AND placed."organizationId" = member."organizationId" AND placed."userId" = member."userId")
            AND (SELECT count(*) FROM "space_members" AS placed
                WHERE placed."organizationId" = member."organizationId" AND placed."userId" = member."userId") < $4
        ORDER BY member."createdAt", member."id""#;
    let most = i64::try_from(MAX_PER_MEMBER).unwrap_or(i64::MAX);
    let params: [&dyn Param; 4] = [&organization, &GUEST, &space_id, &most];
    let rows = db.rows(sql, &params).await?;
    rows.iter().map(|row| person(row, 0)).collect()
}

/// Adds somebody who is already a full member of the Space's organization, for an owner. False
/// when they belonged to the Space before.
pub async fn add(db: &Scoped, space_id: &str, owner: &str, user_id: &str) -> Result<bool, Error> {
    let tx = db.begin(Options::default()).await?;
    let added = add_in(&tx, space_id, owner, user_id, false).await?;
    tx.commit().await?;
    Ok(added)
}

/// The same as part of a change that only an owner who also runs the organization may make.
pub async fn add_for_admin(
    tx: &Transaction,
    space_id: &str,
    owner: &str,
    user_id: &str,
) -> Result<bool, Error> {
    add_in(tx, space_id, owner, user_id, true).await
}

async fn add_in(
    tx: &Transaction,
    space_id: &str,
    owner: &str,
    user_id: &str,
    admin: bool,
) -> Result<bool, Error> {
    // Under the lock that a deletion and a handover take, so the owner and the Space are current.
    lock(tx, space_id).await?;
    require_owner(tx, space_id, owner).await?;
    let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1 AND "deletingAt" IS NULL"#;
    let space = tx.first(sql, &[&space_id]).await?;
    let organization: String = space.ok_or_else(not_found)?.try_get(0)?;
    // Held, so a removal from the organization either finished before or waits for this.
    let sql = r#"SELECT "userId", "role" FROM "member" WHERE "organizationId" = $1 AND "userId" IN ($2, $3)
        ORDER BY "userId" FOR UPDATE"#;
    let rows = tx.rows(sql, &[&organization, &user_id, &owner]).await?;
    let mut full = HashMap::with_capacity(2);
    for row in &rows {
        if row.try_get::<_, &str>(1)? != GUEST {
            full.insert(row.try_get::<_, &str>(0)?, role(row.try_get(1)?));
        }
    }
    let own = full.get(owner).ok_or_else(owner_required)?;
    if admin && *own == Role::Member {
        return Err(admin_required().into());
    }
    if !full.contains_key(user_id) {
        return Err(ClientError::new(Kind::NotFound, "Member not found").into());
    }
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    if tx.first(sql, &[&space_id, &user_id]).await?.is_some() {
        return Ok(false);
    }
    if places(tx, &organization, user_id).await? >= MAX_PER_MEMBER {
        return Err(limit_reached());
    }
    place(tx, &organization, space_id, &[user_id]).await?;
    Ok(true)
}

/// Makes people members of a Space, whoever is not one yet.
pub async fn place(
    tx: &Transaction,
    organization: &str,
    space_id: &str,
    users: &[&str],
) -> Result<(), Error> {
    let ids: Vec<String> = users.iter().map(|_| Uuid::new_v4().to_string()).collect();
    let users: Vec<String> = users.iter().map(|user| (*user).to_owned()).collect();
    let sql = r#"INSERT INTO "space_members" ("id", "organizationId", "spaceId", "userId", "role", "createdAt")
        SELECT given.id, $1, $2, given.person, 'member', $3 FROM unnest($4::text[], $5::text[]) AS given(id, person)
        ON CONFLICT DO NOTHING"#;
    let params: [&dyn Param; 5] = [&organization, &space_id, &Timestamp::now(), &ids, &users];
    tx.execute(sql, &params).await?;
    Ok(())
}
