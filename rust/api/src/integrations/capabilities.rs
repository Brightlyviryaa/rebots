//! Tools and plugins that members and their organizations installed. Mirrors `capabilities.list`,
//! `capabilities.sourcePresets` and `removeInstall` in `apps/api/src/routes/capabilities.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::{Queries, Transaction, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::install_in;
use super::presets::offered;
use super::servers::cards::{Told, tell};
use super::servers::remove::Doomed;
use crate::auth::session::Actor;
use crate::availability::Availability;
use crate::organizations::{admin_required, lock, managed};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::Column;
use crate::threads::blocks::present;
use crate::threads::locking;

pub const CONFIG: Column = Column {
    table: "capability_installs",
    name: "config",
    procedure: "capabilities/list",
    path: &["config"],
};

/// What `shown` reads, of installs named `item`.
pub const COLUMNS: &str = r#"item."id", item."kind", item."name", item."source", item."version", item."digest",
    COALESCE(item."secretId" <> '', false), item."config", item."organizationId", item."spaceId", item."allSpaces",
    ARRAY(SELECT placed."spaceId" FROM "capability_install_spaces" AS placed
        WHERE placed."installId" = item."id" ORDER BY placed."spaceId"), item."createdAt""#;

pub fn shown(call: &Call, row: &Row, organization: Option<&str>) -> Result<Value, Error> {
    let text = |index| Ok::<_, Error>(row.try_get::<_, Option<String>>(index)?);
    let id: &str = row.try_get(0)?;
    let config: serde_json::Value = row.try_get(7)?;
    let config = CONFIG.read(&call.services, id, &config.into());
    let owner = text(8)?;
    let mut shown = present([
        ("id", id.into()),
        ("kind", text(1)?.into()),
        ("name", text(2)?.into()),
        ("source", text(3)?.into()),
        ("version", text(4)?.into()),
        ("digest", text(5)?.into()),
        ("secretConfigured", row.try_get::<_, bool>(6)?.into()),
        ("config", config.unwrap_or_else(|| Object::new().into())),
    ]);
    if owner.is_some() {
        shown.insert("organization", true);
        shown.insert("manageable", owner.as_deref() == organization);
    } else {
        let home: Option<&str> = row.try_get(9)?;
        let placed = Availability::new(home, row.try_get(10)?, row.try_get(11)?);
        shown.insert("availability", placed.shown());
    }
    shown.insert("createdAt", row.try_get::<_, Timestamp>(12)?.iso());
    Ok(shown.into())
}

/// What the member installed for this Space, and what their organization did.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let organization = managed(&call.db, &call.actor).await?;
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "capability_installs" AS item WHERE {}"#,
        install_in("item")
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let rows = call.db.rows(&sql, &[space, user]).await?;
    let installs = rows
        .iter()
        .map(|row| shown(call, row, organization.as_deref()));
    Ok(installs.collect::<Result<Vec<_>, _>>()?.into())
}

/// The tool servers offered by name that this deployment can connect.
pub async fn presets(call: &Call) -> Result<Value, Error> {
    let presets = offered(call).await?.into_iter();
    let presets: Vec<Value> = presets.map(|(_, shown)| shown.clone()).collect();
    Ok(presets.into())
}

/// Removes the servers that a plugin added.
pub async fn remove_servers(call: &Call, tx: &Transaction, id: &str) -> Result<Vec<Told>, Error> {
    let sql =
        r#"SELECT "id", "secretId", "organizationId" FROM "mcp_servers" WHERE "installId" = $1"#;
    let mut doomed = Doomed::default();
    for (index, row) in tx.rows(sql, &[&id]).await?.iter().enumerate() {
        let owner: Option<String> = row.try_get(2)?;
        if index > 0 && owner != doomed.organization {
            return Err(Error::Missing);
        }
        doomed.organization = owner;
        doomed.servers.push(row.try_get(0)?);
        doomed.secrets.extend(row.try_get::<_, Option<String>>(1)?);
    }
    doomed.remove(call, tx).await
}

/// Removes an install with its secret and, for a plugin, the servers and skills it added. One that
/// is gone already is no mistake.
pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let Actor { user_id, space_id } = &call.actor;
    let removed = retry_conflicts(async || {
        let tx = call.db.begin(locking()).await?;
        // Whoever changes what a plugin holds has these locks too, so nothing it adds meanwhile
        // stays behind.
        let organization = managed(&tx, &call.actor).await?;
        lock(&tx, &format!("plugin:{user_id}")).await?;
        if let Some(organization) = &organization {
            lock(&tx, &format!("plugin:{organization}")).await?;
        }
        let sql = format!(
            r#"SELECT item."kind", item."secretId", item."organizationId" FROM "capability_installs" AS item
            WHERE item."id" = $3 AND {}"#,
            install_in("item")
        );
        let Some(row) = tx.first(&sql, &[space_id, user_id, &id]).await? else {
            return Ok(None);
        };
        let owner: Option<String> = row.try_get(2)?;
        if owner.is_some() && owner != organization {
            return Err(Error::from(admin_required()));
        }
        let mut told = Vec::new();
        if row.try_get::<_, &str>(0)? == "plugin" {
            told = remove_servers(call, &tx, id).await?;
            let sql = r#"DELETE FROM "agent_skills" WHERE "installId" = $1"#;
            tx.execute(sql, &[&id]).await?;
        }
        let sql = r#"DELETE FROM "capability_installs" WHERE "id" = $1"#;
        tx.execute(sql, &[&id]).await?;
        let secret: Option<String> = row.try_get(1)?;
        if let Some(secret) = secret.filter(|secret| !secret.is_empty()) {
            let sql = r#"DELETE FROM "secrets" WHERE "id" = $1 AND "userId" = $2
                AND ("spaceId" = $3 OR "spaceId" IS NULL)
                AND NOT EXISTS (SELECT 1 FROM "capability_installs" WHERE "secretId" = $1)"#;
            let params: [&dyn Param; 3] = [&secret, user_id, space_id];
            tx.execute(sql, &params).await?;
        }
        tx.commit().await?;
        Ok(Some((owner, told)))
    });
    let Some((owner, told)) = removed.await? else {
        return Ok(());
    };
    let signals = &call.services.signals;
    match owner {
        Some(organization) => signals.organization_capabilities_changed(&organization),
        None => signals.space_changed(space_id, "capabilities"),
    }
    tell(call, &told);
    Ok(())
}
