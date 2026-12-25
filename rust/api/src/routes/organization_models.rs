//! The model connections an organization shares with its members. Mirrors the parts of
//! `apps/api/src/routes/organization-model-connections.ts` that connect nothing.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::{Isolation, Options, Queries, retry_conflicts};
use rakazo_db::value::Param;

use super::{given, ok};
use crate::models::roles::signal;
use crate::organizations::{GUEST, admin_required, live, lock_members, managed};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "models/organizationConnections/available" => available,
    "models/organizationConnections/list" => list,
    "models/organizationConnections/remove" => remove,
    "models/organizationConnections/select" => select,
];

const SUMMARY: &str = r#"connection."id", connection."provider", connection."modelId", connection."label", connection."supportsImages""#;

fn not_found() -> Error {
    let message = "Organization model connection not found";
    ClientError::new(Kind::NotFound, message).into()
}

fn summary(row: &Row) -> Result<Object, Error> {
    let mut summary = Object::new();
    for (at, name) in ["id", "provider", "modelId", "label"].iter().enumerate() {
        summary.insert(*name, row.try_get::<_, &str>(at)?);
    }
    Ok(summary)
}

/// The connections that the member `$2` may use in the Space `$1`. `$3` is what guests are.
fn usable() -> String {
    let live = live(r#"connection."organizationId""#);
    format!(
        r#"FROM "organization_model_connections" AS connection WHERE {live}
            AND EXISTS (SELECT 1 FROM "spaces" AS space
                JOIN "space_members" AS membership ON membership."spaceId" = space."id"
                JOIN "member" ON "member"."organizationId" = membership."organizationId"
                    AND "member"."userId" = membership."userId"
                WHERE space."id" = $1 AND space."organizationId" = connection."organizationId"
                    AND space."deletingAt" IS NULL AND membership."userId" = $2 AND "member"."role" <> $3)"#
    )
}

async fn available(call: Call, _: Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let system = call
        .services
        .db
        .system("read organization model choices for a Space member");
    let sql = r#"SELECT "organizationModelConnectionId" FROM "space_members"
        WHERE "spaceId" = $1 AND "userId" = $2"#;
    let params: [&dyn Param; 2] = [&actor.space_id, &actor.user_id];
    let mut connections: Vec<Value> = Vec::new();
    let (mut selected, mut manages) = (None, false);
    if let Some(row) = system.first(sql, &params).await? {
        selected = row.try_get::<_, Option<String>>(0)?;
        let sql = format!(
            r#"SELECT {SUMMARY} {} ORDER BY connection."createdAt", connection."id""#,
            usable()
        );
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &GUEST];
        for row in system.rows(&sql, &params).await? {
            let mut connection = summary(&row)?;
            connection.insert("supportsImages", row.try_get::<_, bool>(4)?);
            connections.push(connection.into());
        }
        manages = managed(&system, actor).await?.is_some();
    }
    let answer = Object::from_iter([
        ("connections", Value::Array(connections)),
        ("selectedId", selected.into()),
        ("canManage", manages.into()),
    ]);
    Ok(answer.into())
}

async fn select(call: Call, input: Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let named = |name: &str| {
        let id = input.at(name).as_str().filter(|id| !id.is_empty());
        id.map(str::to_owned)
    };
    let (id, expected) = (named("id"), named("expectedId"));
    let system = call
        .services
        .db
        .system("select an organization model for a Space member");
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    retry_conflicts(|| async {
        let tx = system.begin(options).await?;
        let mut chosen: [Option<String>; 3] = [None, None, None];
        if let Some(id) = &id {
            let sql = format!(r#"SELECT {SUMMARY} {} AND connection."id" = $4"#, usable());
            let params: [&dyn Param; 4] = [&actor.space_id, &actor.user_id, &GUEST, id];
            let row = tx.first(&sql, &params).await?.ok_or_else(not_found)?;
            chosen = [row.try_get(0)?, row.try_get(1)?, row.try_get(2)?];
        }
        let sql = r#"UPDATE "space_members" SET "organizationModelConnectionId" = $3,
                "organizationModelProvider" = $4, "organizationModelId" = $5
            WHERE "spaceId" = $1 AND "userId" = $2
                AND ($6::text IS NULL OR "organizationModelConnectionId" = $6)"#;
        let [id, provider, model] = &chosen;
        let params: [&dyn Param; 6] = [
            &actor.space_id,
            &actor.user_id,
            id,
            provider,
            model,
            &expected,
        ];
        if tx.execute(sql, &params).await? == 0 {
            if expected.is_none() {
                return Err(not_found());
            }
            let message = "The selected organization model changed.";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        tx.commit().await?;
        Ok::<_, Error>(())
    })
    .await?;
    signal(&call);
    Ok(ok())
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    let system = call
        .services
        .db
        .system("list model connections for an organization admin");
    let organization = managed(&system, &call.actor).await?;
    let organization = organization.ok_or_else(admin_required)?;
    let sql = format!(
        r#"SELECT {SUMMARY} FROM "organization_model_connections" AS connection
            WHERE "organizationId" = $1 ORDER BY "createdAt", "id""#
    );
    let rows = system.rows(&sql, &[&organization]).await?;
    let connections = rows.iter().map(|row| Ok(summary(row)?.into()));
    Ok(Value::Array(connections.collect::<Result<_, Error>>()?))
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let system = call
        .services
        .db
        .system("remove a model connection for an organization admin");
    let tx = system.begin(Options::default()).await?;
    let sql = r#"SELECT "organizationId" FROM "spaces" WHERE "id" = $1"#;
    let row = tx.first(sql, &[&actor.space_id]).await?;
    let organization: String = row.ok_or_else(admin_required)?.try_get(0)?;
    lock_members(&tx, &organization).await?;
    if managed(&tx, actor).await?.as_ref() != Some(&organization) {
        return Err(admin_required().into());
    }
    let sql =
        r#"DELETE FROM "organization_model_connections" WHERE "organizationId" = $1 AND "id" = $2"#;
    let params: [&dyn Param; 2] = [&organization, &given(&input, "id")];
    if tx.execute(sql, &params).await? == 0 {
        return Err(not_found());
    }
    tx.commit().await?;
    call.services.signals.organization_changed(&organization);
    Ok(ok())
}
