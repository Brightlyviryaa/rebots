//! The models a member connects, and the one this server offers everyone. Mirrors the parts of
//! `apps/api/src/routes/models.ts` that ask no provider.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::{Name, Param, Timestamp};

use super::{given, ok};
use crate::auth::admins::require_admin;
use crate::models::deployment::Settings;
use crate::models::disconnect::{disconnect, preview};
use crate::models::{listing, role};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 6] = procedures![
    "models/backups" => backups,
    "models/credentials" => credentials,
    "models/deployment/get" => deployment,
    "models/disconnect" => end,
    "models/disconnectPreview" => preview_end,
    "models/rename" => rename,
];

async fn credentials(call: Call, _: Value) -> Result<Value, Error> {
    listing::list(&call).await
}

async fn backups(call: Call, _: Value) -> Result<Value, Error> {
    let role = role(&call.db, &call.actor, "main", None).await?;
    let backups = role.backups.into_iter().map(|choice| {
        let mut backup: Object = [("provider", choice.provider), ("modelId", choice.model)]
            .into_iter()
            .collect();
        if let Some(id) = choice.credential {
            backup.insert("credentialId", id);
        }
        if let Some(id) = choice.offering {
            backup.insert("creditOfferingId", id);
        }
        Value::from(backup)
    });
    Ok(Value::Array(backups.collect()))
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    let user_id = &call.actor.user_id;
    let sql = r#"UPDATE "user_model_credentials" SET "label" = $3, "updatedAt" = $4
        WHERE "id" = $1 AND "userId" = $2"#;
    let (id, label) = (given(&input, "credentialId"), Name(given(&input, "label")));
    let params: [&dyn Param; 4] = [&id, user_id, &label, &Timestamp::now()];
    if call.db.execute(sql, &params).await? == 0 {
        return Err(ClientError::new(Kind::NotFound, "Connection not found").into());
    }
    let topic = format!("preferences:{user_id}");
    call.services.signals.space_changed(&topic, "preferences");
    Ok(ok())
}

async fn preview_end(call: Call, input: Value) -> Result<Value, Error> {
    let (provider, id) = (given(&input, "provider"), given(&input, "credentialId"));
    preview(&call, provider, id).await
}

async fn end(call: Call, input: Value) -> Result<Value, Error> {
    let id = input
        .at("credentialId")
        .as_str()
        .filter(|id| !id.is_empty());
    disconnect(&call, given(&input, "provider"), id).await?;
    Ok(ok())
}

async fn deployment(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    let system = call
        .services
        .db
        .system("read the deployment's default model");
    let settings = Settings::load(&system).await?;
    settings.shown(&call.services).await
}
