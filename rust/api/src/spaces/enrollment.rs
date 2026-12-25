//! Sharing a Space with everyone in its organization. Mirrors
//! `packages/db/src/spaces/space-enrollment.ts`.

use std::collections::HashMap;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Options, Queries, Scoped, Transaction, retry_conflicts};
use rakazo_db::value::Param;
use serde_json::json;

use super::members::place;
use super::{MAX_PER_MEMBER, limit_reached, not_found, require_owner};
use crate::auth::audit::{Change, Place};
use crate::organizations::{GUEST, Role, admin_required, lock, lock_members, role};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// A Space to share, or to stop sharing with whoever joins later.
pub struct Enrollment<'a> {
    pub space_id: &'a str,
    /// What the person who asks takes its name to be.
    pub space_name: &'a str,
    pub enabled: bool,
}

impl Enrollment<'_> {
    /// Answers who came to belong to the Space, or nothing when it was already so.
    pub async fn save(&self, call: &Call, db: &Scoped) -> Result<Option<Vec<String>>, Error> {
        retry_conflicts(|| async {
            let tx = db.begin(Options::default()).await?;
            let added = self.save_in(call, &tx).await?;
            tx.commit().await?;
            Ok(added)
        })
        .await
    }

    async fn save_in(&self, call: &Call, tx: &Transaction) -> Result<Option<Vec<String>>, Error> {
        let Self {
            space_id, enabled, ..
        } = self;
        let user_id = &call.actor.user_id;
        let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1"#;
        let space = tx.first(sql, &[space_id]).await?;
        let organization: String = space.ok_or_else(not_found)?.try_get(0)?;
        lock_members(tx, &organization).await?;
        lock(tx, space_id).await?;
        require_owner(tx, space_id, user_id).await?;
        let sql = r#"SELECT "name", "isDefault", "enrollOrganizationMembers" FROM "spaces"
            WHERE "id" = $1 AND "organizationId" = $2 AND "deletingAt" IS NULL AND "pausedAt" IS NULL FOR UPDATE"#;
        let space = tx.first(sql, &[space_id, &organization]).await?;
        let space = space.ok_or_else(not_found)?;
        let sql = r#"SELECT member."userId", member."role" FROM "member"
            JOIN "user" AS person ON person."id" = member."userId" AND person."deactivatedAt" IS NULL
            WHERE member."organizationId" = $1 AND member."role" <> $2 AND ($3 OR member."userId" = $4)
            ORDER BY member."userId" FOR UPDATE OF member FOR SHARE OF person"#;
        let params: [&dyn Param; 4] = [&organization, &GUEST, enabled, user_id];
        let rows = tx.rows(sql, &params).await?;
        let mut full = Vec::with_capacity(rows.len());
        let mut own = None;
        for row in &rows {
            let person: &str = row.try_get(0)?;
            if person == user_id {
                own = Some(role(row.try_get(1)?));
            }
            full.push(person);
        }
        if own.is_none_or(|own| *enabled && own == Role::Member) {
            return Err(admin_required().into());
        }
        let name: &str = space.try_get(0)?;
        if space.try_get(1)? || name != self.space_name {
            let message = "Choose a dedicated Space and check its name before sharing.";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        // Saving again must not bring back somebody who left or was removed.
        if space.try_get::<_, bool>(2)? == *enabled {
            return Ok(None);
        }
        if *enabled {
            // Whoever joins needs room for a Space of their own. A paused one can resume.
            let sql = r#"SELECT 1 FROM "spaces" WHERE "organizationId" = $1 AND "enrollOrganizationMembers""#;
            if tx.rows(sql, &[&organization]).await?.len() >= MAX_PER_MEMBER - 1 {
                return Err(limit_reached());
            }
        }
        let sql = r#"UPDATE "spaces" SET "enrollOrganizationMembers" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[space_id, enabled]).await?;
        let change = Change {
            action: if *enabled {
                "space.enrollment.enabled"
            } else {
                "space.enrollment.disabled"
            },
            place: Place::Space(space_id),
            target: Some(("space", space_id)),
            label: Some(name),
            metadata: json!({}),
        };
        let elevated = tx.elevate("append an audit event").await?;
        change.append(tx, user_id, &call.caller).await?;
        elevated.restore().await?;
        if !enabled {
            return Ok(Some(Vec::new()));
        }
        let missing = missing(tx, &organization, space_id, full).await?;
        place(tx, &organization, space_id, &missing).await?;
        Ok(Some(missing.into_iter().map(str::to_owned).collect()))
    }
}

/// Those who are not in the Space yet. It is a statement of its own, so it sees whoever was added
/// while the locks were waited for, and the locks keep the counts until the people are placed.
async fn missing<'a>(
    tx: &Transaction,
    organization: &str,
    space_id: &str,
    people: Vec<&'a str>,
) -> Result<Vec<&'a str>, Error> {
    let sql = r#"SELECT "userId", count(*), bool_or("spaceId" = $2)
        FROM "space_members" WHERE "organizationId" = $1 GROUP BY "userId""#;
    let mut counts: HashMap<String, (i64, bool)> = HashMap::new();
    for row in tx.rows(sql, &[&organization, &space_id]).await? {
        counts.insert(row.try_get(0)?, (row.try_get(1)?, row.try_get(2)?));
    }
    let mut missing = Vec::new();
    let most = i64::try_from(MAX_PER_MEMBER).unwrap_or(i64::MAX);
    for person in people {
        match counts.get(person) {
            Some((_, true)) => {}
            Some((count, false)) if *count >= most => return Err(limit_reached()),
            _ => missing.push(person),
        }
    }
    Ok(missing)
}
