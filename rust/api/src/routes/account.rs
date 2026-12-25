//! A person's own settings and devices. Mirrors parts of `apps/api/src/routes/account.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::sites::url_site;
use rakazo_db::query::Queries;
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::{given, ok, text};
use crate::auth::audit_log;
use crate::push::Device;
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 13] = procedures![
    "audit/events" => audit_events,
    "deployment/get" => for_nobody,
    "deployment/update" => for_nobody,
    "security/events" => for_nobody,
    "trustedLinkSites/list" => list_sites,
    "trustedLinkSites/trust" => trust_site,
    "trustedLinkSites/remove" => remove_site,
    "notifications/registerPush" => register_push,
    "notifications/registerCallPush" => register_call_push,
    "notifications/registerDesktopPush" => register_desktop_push,
    "notifications/unregisterPush" => unregister_push,
    "notifications/followWorkActivity" => follow_work,
    "notifications/registerWorkActivityStarts" => start_work_cards,
];

fn forbidden() -> Error {
    Refused::new("FORBIDDEN", 403, "Forbidden").into()
}

/// Kept so that older apps read a refusal: an app account has no say over the server.
async fn for_nobody(_: Call, _: Value) -> Result<Value, Error> {
    Err(forbidden())
}

async fn audit_events(call: Call, input: Value) -> Result<Value, Error> {
    let access = audit_log::access(&call.db, &call.actor).await?;
    let access = access.ok_or_else(forbidden)?;
    let db = call.services.db.system("read the organization's audit log");
    audit_log::page(&call.services, &db, &access, &input).await
}

/// The sites a person opens from chat links without being asked. They are no approval rules: a
/// site here never lets a bot fetch anything.
async fn list_sites(call: Call, _: Value) -> Result<Value, Error> {
    let sql = r#"SELECT "site" FROM "trusted_link_sites" WHERE "userId" = $1 ORDER BY "site""#;
    let rows = call.db.rows(sql, &[&call.actor.user_id]).await?;
    let sites = rows.iter().map(|row| text(row, 0));
    Ok(sites.collect::<Result<Vec<_>, _>>()?.into())
}

async fn trust_site(call: Call, input: Value) -> Result<Value, Error> {
    // Named here, so that the list only ever holds sites.
    let site = url_site(given(&input, "url"))
        .ok_or_else(|| Refused::new("BAD_REQUEST", 400, "Not a web link."))?;
    let sql = r#"INSERT INTO "trusted_link_sites" ("id", "userId", "site", "createdAt")
        VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING"#;
    let params: [&dyn Param; 4] = [
        &row_id::create()?,
        &call.actor.user_id,
        &site,
        &Timestamp::now(),
    ];
    call.db.execute(sql, &params).await?;
    Ok([("site", site)].into_iter().collect::<Object>().into())
}

async fn remove_site(call: Call, input: Value) -> Result<Value, Error> {
    let sql = r#"DELETE FROM "trusted_link_sites" WHERE "userId" = $1 AND "site" = $2"#;
    let params: [&dyn Param; 2] = [&call.actor.user_id, &given(&input, "site")];
    call.db.execute(sql, &params).await?;
    Ok(ok())
}

fn device(call: &Call) -> Device<'_> {
    Device {
        user_id: &call.actor.user_id,
        session_id: &call.session_id,
    }
}

async fn register_push(call: Call, input: Value) -> Result<Value, Error> {
    let (token, presentation) = (given(&input, "token"), input.at("presentation").as_str());
    let services = &call.services;
    device(&call)
        .save(&services.db, &services.sealer, token, presentation)
        .await?;
    Ok(ok())
}

async fn register_call_push(call: Call, input: Value) -> Result<Value, Error> {
    if let serde_json::Value::Object(registration) = input.into() {
        let services = &call.services;
        device(&call)
            .save_for_calls(&services.db, &services.sealer, &registration)
            .await?;
    }
    Ok(ok())
}

async fn unregister_push(call: Call, _: Value) -> Result<Value, Error> {
    device(&call).forget(&call.services.db).await?;
    Ok(ok())
}

// These answer only where the server reaches no Apple devices itself.

async fn register_desktop_push(_: Call, _: Value) -> Result<Value, Error> {
    let message = "Desktop notifications are unavailable.";
    Err(ClientError::new(Kind::NotFound, message).into())
}

async fn follow_work(_: Call, _: Value) -> Result<Value, Error> {
    let shown: Object = [("following", false)].into_iter().collect();
    Ok(shown.into())
}

async fn start_work_cards(_: Call, _: Value) -> Result<Value, Error> {
    Ok(ok())
}
