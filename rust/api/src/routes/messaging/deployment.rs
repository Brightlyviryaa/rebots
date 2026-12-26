//! `messaging/deployment/*`: chat apps that administrators, and those they let manage messaging,
//! connect for everyone.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;

use super::unavailable;
use crate::auth::admins::is_admin;
use crate::messaging::forms::{self, Config, described};
use crate::messaging::{Messaging, settings};
use crate::routes::{given, ok};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "messaging/deployment/list" => list,
    "messaging/deployment/remove" => remove,
    "messaging/deployment/save" => save,
    "messaging/deployment/setEnabled" => set_enabled,
];

pub async fn can_manage(call: &Call) -> Result<bool, Error> {
    let sql =
        r#"SELECT 1 FROM "user" WHERE "id" = $1 AND "emailVerified" AND "canManageMessaging""#;
    let is_let = call.db.first(sql, &[&call.actor.user_id]).await?.is_some();
    Ok(is_let || is_admin(call).await?)
}

async fn require_access(call: &Call) -> Result<(), Error> {
    if !can_manage(call).await? {
        return Err(Refused::new("FORBIDDEN", 403, "Forbidden").into());
    }
    Ok(())
}

/// The app that is asked about, unless members connect it for themselves.
async fn asked<'a>(call: &'a Call, input: &'a Value) -> Result<(&'a Messaging, &'a str), Error> {
    require_access(call).await?;
    let messaging = &call.services.messaging;
    if !messaging.has_settings {
        return Err(unavailable());
    }
    let provider = given(input, "provider");
    if Some(provider) == messaging.workspaces() {
        return Err(unknown());
    }
    Ok((messaging, provider))
}

fn unknown() -> Error {
    ClientError::new(Kind::BadRequest, "Unknown messaging provider").into()
}

fn shown(
    messaging: &Messaging,
    provider: &str,
    saved: Option<&Config>,
    is_of_env: bool,
) -> Result<Value, Error> {
    let source = match (saved, is_of_env) {
        (Some(_), _) => "database",
        (None, true) => "environment",
        (None, false) => "none",
    };
    let mut shown = Object::from_iter([("provider", Value::from(provider))]);
    for (name, value) in described(provider, saved).iter() {
        shown.insert(name, value.clone());
    }
    shown.insert("configured", saved.is_some() || is_of_env);
    shown.insert("enabled", saved.map_or(is_of_env, |saved| saved.enabled));
    shown.insert("source", source);
    if let Some(address) = saved.and_then(Config::address) {
        shown.insert("address", address);
    }
    shown.insert("webhookUrl", messaging.webhook(provider)?);
    Ok(shown.into())
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    require_access(&call).await?;
    let messaging = &call.services.messaging;
    let connected = messaging.connected(&call).await?;
    let mut apps = Vec::new();
    for (provider, saved) in &connected.saved {
        if Some(*provider) != messaging.workspaces() {
            let is_active = connected.providers.iter().any(|active| active == provider);
            let saved = saved.as_ref().map(|saved| &saved.config);
            apps.push(shown(messaging, provider, saved, is_active)?);
        }
    }
    Ok(Object::from_iter([
        ("available", Value::from(messaging.has_settings)),
        ("providers", apps.into()),
    ])
    .into())
}

async fn save(call: Call, input: Value) -> Result<Value, Error> {
    let (messaging, provider) = asked(&call, &input).await?;
    if forms::known(provider).is_none() {
        return Err(unknown());
    }
    let given = input.at("config").as_object().cloned().unwrap_or_default();
    let config = settings::save(&call, provider, &given).await?;
    shown(messaging, provider, Some(&config), false)
}

async fn set_enabled(call: Call, input: Value) -> Result<Value, Error> {
    let (messaging, provider) = asked(&call, &input).await?;
    let is_enabled = input.at("enabled").is_truthy();
    let config = settings::set_enabled(&call, provider, is_enabled).await?;
    shown(messaging, provider, Some(&config), false)
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    let (_, provider) = asked(&call, &input).await?;
    settings::remove(&call, provider).await?;
    Ok(ok())
}
