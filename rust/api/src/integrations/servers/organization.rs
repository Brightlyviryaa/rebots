//! What an organization's admins decide about the servers it shares. Mirrors `mcp.servers.spaceAccess`
//! in `apps/api/src/routes/mcp.ts` and `saveOrganizationTools` in
//! `apps/api/src/integrations/mcp-servers.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use crate::organizations::{admin_required, lock_managed, managed};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// The Spaces that each of the organization's servers reaches, for who manages them.
pub async fn access(call: &Call) -> Result<Value, Error> {
    let (mut servers, mut spaces) = (Vec::new(), Vec::new());
    if let Some(organization) = managed(&call.db, &call.actor).await? {
        let db = &call.services.db;
        let system = db.system("list the Spaces an organization's servers reach");
        let sql = r#"SELECT item."id", item."name", item."organizationWide", ARRAY(
                SELECT placed."spaceId" FROM "organization_mcp_server_spaces" AS placed
                WHERE placed."serverId" = item."id" ORDER BY placed."spaceId")
            FROM "mcp_servers" AS item WHERE item."organizationId" = $1 ORDER BY item."name""#;
        for row in system.rows(sql, &[&organization]).await? {
            let availability: Object = [
                ("allSpaces", Value::from(row.try_get::<_, bool>(2)?)),
                ("spaceIds", row.try_get::<_, Vec<String>>(3)?.into()),
            ]
            .into_iter()
            .collect();
            let server: Object = [
                ("id", Value::from(row.try_get::<_, &str>(0)?)),
                ("name", row.try_get::<_, &str>(1)?.into()),
                ("availability", availability.into()),
            ]
            .into_iter()
            .collect();
            servers.push(Value::from(server));
        }
        if !servers.is_empty() {
            let sql = r#"SELECT "id", "name" FROM "spaces" WHERE "organizationId" = $1 AND "deletingAt" IS NULL
                ORDER BY "name""#;
            for row in system.rows(sql, &[&organization]).await? {
                let space: [(_, &str); 2] = [("id", row.try_get(0)?), ("name", row.try_get(1)?)];
                spaces.push(Value::from(Object::from_iter(space)));
            }
        }
    }
    let access = [("spaces", Value::from(spaces)), ("servers", servers.into())];
    Ok(access.into_iter().collect::<Object>().into())
}

/// Lets members' bots use only these tools of a shared server, or all of them.
pub async fn save_tools(call: &Call, input: &Value) -> Result<(), Error> {
    let mut tools: Vec<Value> = Vec::new();
    for tool in input.at("tools").as_array().unwrap_or_default() {
        if !tools.contains(tool) {
            tools.push(tool.clone());
        }
    }
    let given_tools = !input.at("tools").is_nullish();
    let tools = given_tools.then(|| serde_json::Value::from(Value::from(tools)));
    let tx = call.db.begin(Default::default()).await?;
    let organization = lock_managed(&tx, &call.actor).await?;
    let organization = organization.ok_or_else(admin_required)?;
    // An install under way can no longer say how it ended, as it is of the revision before.
    let sql = r#"UPDATE "mcp_servers" SET "organizationTools" = $4, "revision" = "revision" + 1, "updatedAt" = $5,
            "healthStatus" = CASE "healthStatus" WHEN 'installing' THEN 'unknown' ELSE "healthStatus" END,
            "healthMessage" = CASE "healthStatus" WHEN 'installing' THEN NULL ELSE "healthMessage" END,
            "healthToolCount" = CASE "healthStatus" WHEN 'installing' THEN NULL ELSE "healthToolCount" END,
            "healthCheckedAt" = CASE "healthStatus" WHEN 'installing' THEN $5 ELSE "healthCheckedAt" END
        WHERE "id" = $1 AND "organizationId" = $2 AND "revision" = $3"#;
    let revision = input.at("expectedRevision").as_number().unwrap_or_default();
    let revision = revision as i32;
    let (id, now) = (given(input, "id"), Timestamp::now());
    let params: [&dyn Param; 5] = [&id, &organization, &revision, &tools, &now];
    if tx.execute(sql, &params).await? == 0 {
        let message = "This server changed. Reopen it to edit tool access.";
        return Err(ClientError::new(Kind::Conflict, message).into());
    }
    tx.commit().await?;
    let signals = &call.services.signals;
    signals.organization_capabilities_changed(&organization);
    Ok(())
}
