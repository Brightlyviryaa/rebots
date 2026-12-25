//! Which apps an organization's members connected. Mirrors
//! `packages/db/src/spaces/integration-inventory.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::{Isolation, Options, Queries, Scoped};
use rakazo_db::value::Param;

use super::{GUEST, admin_required, managed};
use crate::auth::session::Actor;
use crate::rpc::error::Error;

/// The apps that may be named, by their key without anything but letters and digits. All others
/// share one unnamed row, because a client could have supplied their name.
const LABELS: &str = include_str!("../../generated/connector-labels.json");

/// How many members connected each app and how many of it the organization shares, for its
/// managers. This reads what was saved, and contacts no member's provider.
pub async fn integrations(db: &Scoped, actor: &Actor) -> Result<Value, Error> {
    let options = Options {
        // An admin who is demoted meanwhile never sees what was connected since.
        isolation: Isolation::RepeatableRead,
        ..Options::default()
    };
    let tx = db.begin(options).await?;
    let organization = managed(&tx, actor).await?;
    let organization = organization.ok_or_else(admin_required)?;
    let sql = r#"SELECT 1 FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
        WHERE placed."spaceId" = $1 AND placed."userId" = $2 AND placed."organizationId" = $3 AND space."pausedAt" IS NULL"#;
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &organization];
    if tx.first(sql, &params).await?.is_none() {
        return Err(admin_required().into());
    }
    // A member's own integrations count where they were made, never where they are shared to, so
    // none is counted from another organization.
    let sql = r#"WITH owners AS (
        SELECT placed."spaceId", placed."userId" FROM "space_members" AS placed
        JOIN "spaces" AS space ON space."id" = placed."spaceId" AND space."organizationId" = placed."organizationId"
        JOIN "member" ON member."userId" = placed."userId" AND member."organizationId" = placed."organizationId"
        WHERE placed."organizationId" = $1 AND space."deletingAt" IS NULL AND member."role" <> $2
    ), items AS (
        SELECT own."provider", own."userId" FROM "connections" AS own
        JOIN owners ON owners."spaceId" = own."spaceId" AND owners."userId" = own."userId"
        WHERE own."organizationId" IS NULL AND own."status" = 'connected'
        UNION ALL
        SELECT NULL, own."userId" FROM "mcp_servers" AS own
        JOIN "spaces" AS home ON home."id" = own."spaceId" AND home."deletingAt" IS NULL
        WHERE own."organizationId" IS NULL AND own."enabled" AND own."inventoryOrganizationId" = $1
            -- A plugin's connectors keep its home even when they are used in another Space.
            AND EXISTS (SELECT 1 FROM owners WHERE owners."userId" = own."userId"
                AND (own."installId" IS NOT NULL OR owners."spaceId" = own."spaceId"))
        UNION ALL
        SELECT NULL, own."userId" FROM "capability_installs" AS own
        JOIN owners ON owners."spaceId" = own."spaceId" AND owners."userId" = own."userId"
        WHERE own."kind" = 'mcp' AND own."organizationId" IS NULL AND own."inventoryOrganizationId" = $1
        UNION ALL
        SELECT "provider", NULL FROM "connections" WHERE "organizationId" = $1 AND "status" = 'connected'
        UNION ALL
        SELECT NULL, NULL FROM "mcp_servers" WHERE "organizationId" = $1 AND "enabled"
    ), labeled AS (
        SELECT CASE WHEN "provider" IS NULL THEN 'mcp' ELSE 'app' END AS kind, "userId",
            $3::jsonb ->> regexp_replace(lower("provider" COLLATE "C"), '[^a-z0-9]+', '', 'g') AS name
        FROM items
    )
    SELECT kind, name, count(DISTINCT "userId")::int4 AS members, (count(*) FILTER (WHERE "userId" IS NULL))::int4 AS shared
    FROM labeled GROUP BY kind, name ORDER BY members DESC, shared DESC, coalesce(name, kind)"#;
    let labels: serde_json::Value = serde_json::from_str(LABELS).unwrap_or_default();
    let params: [&dyn Param; 3] = [&organization, &GUEST, &labels];
    let rows = tx.rows(sql, &params).await?;
    tx.commit().await?;
    let mut shown = Vec::with_capacity(rows.len());
    for row in &rows {
        let item: Object = [
            ("kind", Value::from(row.try_get::<_, String>(0)?)),
            ("name", row.try_get::<_, Option<String>>(1)?.into()),
            ("connectedMembers", row.try_get::<_, i32>(2)?.into()),
            ("shared", row.try_get::<_, i32>(3)?.into()),
        ]
        .into_iter()
        .collect();
        shown.push(item);
    }
    Ok(shown.into())
}
