//! This server itself: its version, its updates and what the apps report about their use. Mirrors
//! parts of `apps/api/src/routes/account.ts`, `updater/updater-routes.ts` and
//! `analytics/analytics-routes.ts`.

use rakazo_contract::value::{Object, Value};

use crate::auth::admins::require_admin;
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};
use crate::updater;

pub const PROCEDURES: [(&str, Handler); 14] = procedures![
    "analytics/changelog" => untracked,
    "analytics/desktopCheckout" => untracked,
    "analytics/modelSignInStep" => untracked,
    "analytics/onboardingChecklist" => untracked,
    "analytics/screen" => untracked,
    "analytics/starterCreditRecovery" => no_attempt,
    "analytics/voiceTiming" => untracked,
    "deployment/get" => closed,
    "deployment/update" => closed,
    "releaseFreshness" => release_freshness,
    "security/events" => closed,
    "updater/apply" => apply,
    "updater/check" => check,
    "updater/status" => status,
];

/// Where no provider is chosen. `Rpc::is_ported` leaves the others to the TypeScript API.
async fn untracked(_: Call, _: Value) -> Result<Value, Error> {
    Ok(super::ok())
}

async fn no_attempt(_: Call, _: Value) -> Result<Value, Error> {
    let attempt: Object = [("attempt", Value::Null)].into_iter().collect();
    Ok(attempt.into())
}

/// Older apps still ask, but no account has authority over the server.
async fn closed(_: Call, _: Value) -> Result<Value, Error> {
    Err(Refused::new("FORBIDDEN", 403, "Forbidden").into())
}

async fn release_freshness(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    let services = &call.services;
    let behind = services.releases.behind(services).await;
    Ok(behind.map_or(Value::Null, Value::from))
}

async fn status(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    updater::status(&call.services).await
}

async fn check(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    updater::check(&call.services).await
}

async fn apply(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    updater::apply(&call.services).await
}
