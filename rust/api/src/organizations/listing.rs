//! The organizations a person belongs to. Mirrors `listMemberOrganizations` in
//! `packages/db/src/spaces/organizations.ts` and `personal-organization.ts`.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::prefix;
use rakazo_db::query::{Queries, Scoped};
use rakazo_db::value::Param;

use super::{GUEST, Role, live, role};
use crate::auth::session::Actor;
use crate::inbox;
use crate::rpc::error::Error;
use crate::spaces::home_organization;

/// What an organization's managers allow its members, by the columns that hold it.
pub const POLICIES: [&str; 7] = [
    "allowGuests",
    "allowPersonalMcp",
    "allowCustomApis",
    "allowPersonalPlugins",
    "allowPersonalModels",
    "allowNeverAsk",
    "allowPermanentApprovals",
];

/// The organization made for a person when they signed up, while they did nothing in it and belong
/// to another one. It stays out of their list, and they never land in it.
pub async fn hidden(db: &impl Queries, user_id: &str) -> Result<Option<String>, Error> {
    let unused = |table: &str| {
        format!(
            r#"NOT EXISTS (SELECT 1 FROM "{table}" AS own WHERE own."organizationId" = made."id")"#
        )
    };
    let unused = [
        "invitation",
        "connections",
        "organization_model_connections",
        "mcp_servers",
        "secrets",
        "agent_skills",
        "capability_installs",
    ]
    .map(unused)
    .join(" AND ");
    let sql = format!(
        r#"SELECT made."id" FROM "organization" AS made WHERE made."slug" = $2 AND {} AND {unused}
            AND EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = made."id" AND "userId" = $1)
            AND NOT EXISTS (SELECT 1 FROM "member" WHERE "organizationId" = made."id" AND "userId" <> $1)
            AND NOT EXISTS (SELECT 1 FROM "billing_accounts" WHERE "organizationId" = made."id"
                AND ("subscriptionId" IS NOT NULL OR "paidAt" IS NOT NULL))
            AND NOT EXISTS (SELECT 1 FROM "spaces" AS space WHERE space."organizationId" = made."id" AND (
                NOT space."isDefault"
                OR EXISTS (SELECT 1 FROM "threads" WHERE "spaceId" = space."id" AND "nextMessageSeq" > 0)
                OR EXISTS (SELECT 1 FROM "bots" WHERE "spaceId" = space."id")
                OR EXISTS (SELECT 1 FROM "chat_groups" WHERE "spaceId" = space."id")
                OR EXISTS (SELECT 1 FROM "connections" WHERE "spaceId" = space."id")
                OR EXISTS (SELECT 1 FROM "space_invites" WHERE "spaceId" = space."id")))
            AND EXISTS (SELECT 1 FROM "member" AS other WHERE other."userId" = $1 AND other."role" <> $3
                AND other."organizationId" <> made."id" AND {})"#,
        live(r#"made."id""#),
        live(r#"other."organizationId""#),
    );
    let slug = format!("user-{}", prefix(user_id, 12));
    let row = db.first(&sql, &[&user_id, &slug, &GUEST]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// A Space the person belongs to.
struct Placed {
    space_id: String,
    organization_id: String,
    paused: bool,
    owner: bool,
    guest: bool,
}

/// Every organization the person is a full member of, oldest first. The Spaces of others that they
/// are a guest in show with those of the organization they are in now.
pub async fn listed(db: &Scoped, actor: &Actor) -> Result<Value, Error> {
    let user_id = &actor.user_id;
    let active = home_organization(db, actor).await?;
    let hidden = hidden(db, user_id).await?;
    let hidden = hidden.filter(|hidden| *hidden != active);
    let policies = POLICIES.map(|name| format!(r#"made."{name}""#)).join(", ");
    let sql = format!(
        r#"SELECT made."id", made."name", own."role",
                (SELECT "id" FROM "spaces" WHERE "organizationId" = made."id" AND "isDefault" LIMIT 1),
                (SELECT count(*)::int4 FROM "member" WHERE "organizationId" = made."id" AND "role" <> $2), {policies}
            FROM "organization" AS made JOIN "member" AS own ON own."organizationId" = made."id" AND own."userId" = $1
            WHERE own."role" <> $2 AND made."id" IS DISTINCT FROM $3 AND {}
            ORDER BY made."createdAt", made."id""#,
        live(r#"made."id""#)
    );
    let params: [&dyn Param; 3] = [user_id, &GUEST, &hidden];
    let rows = db.rows(&sql, &params).await?;
    let sql = r#"SELECT placed."spaceId", placed."organizationId", space."pausedAt" IS NOT NULL, placed."role", member."role" = $2
        FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
        JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
        WHERE placed."userId" = $1 AND space."deletingAt" IS NULL ORDER BY placed."createdAt", placed."id""#;
    let mut placed = Vec::new();
    for row in db.rows(sql, &[user_id, &GUEST]).await? {
        placed.push(Placed {
            space_id: row.try_get(0)?,
            organization_id: row.try_get(1)?,
            paused: row.try_get(2)?,
            owner: role(row.try_get(3)?) == Role::Owner,
            guest: row.try_get(4)?,
        });
    }
    let unread: HashSet<String> = inbox::unread_organizations(db, user_id).await?;
    let mut organizations = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: String = row.try_get(0)?;
        let role = role(row.try_get(2)?);
        let default: String = row.try_get(3)?;
        let own = || placed.iter().filter(|space| space.organization_id == id);
        let open = own().any(|space| !space.paused);
        let landing = || own().filter(|space| !space.paused || !open);
        // Another member's default Space is not theirs: they land in their own.
        let lands = landing()
            .find(|space| space.space_id == default)
            .or_else(|| landing().find(|space| space.owner))
            .or_else(|| landing().next())
            .map_or(&default, |space| &space.space_id);
        let visible = || {
            placed.iter().filter(|space| {
                if space.guest {
                    id == active
                } else {
                    space.organization_id == id
                }
            })
        };
        let ids = |space: &Placed| space.space_id.clone();
        let paused = visible().filter(|space| space.paused);
        let mut shown: Object = [
            ("name", Value::from(row.try_get::<_, String>(1)?)),
            ("defaultSpaceId", lands.as_str().into()),
            ("canManage", (role == Role::Owner).into()),
            ("role", role.name().into()),
            ("memberCount", row.try_get::<_, i32>(4)?.into()),
            ("hasUnread", unread.contains(&id).into()),
            ("spaceIds", visible().map(ids).collect::<Vec<_>>().into()),
            ("pausedSpaceIds", paused.map(ids).collect::<Vec<_>>().into()),
        ]
        .into_iter()
        .collect();
        if role != Role::Member {
            let mut policy = Object::new();
            for (index, name) in (5..).zip(POLICIES) {
                policy.insert(name, row.try_get::<_, bool>(index)?);
            }
            shown.insert("policy", policy);
        }
        shown.insert("id", id);
        organizations.push(shown);
    }
    let shown: Object = [
        ("activeOrganizationId", Value::from(active)),
        ("organizations", organizations.into()),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}
