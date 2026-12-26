//! What members installed. Mirrors parts of `apps/api/src/routes/capabilities.ts`.

use rakazo_contract::value::{Object, Value};

use crate::integrations::capabilities;
use crate::integrations::permits::{Own, assert_personal, assert_tool};
use crate::integrations::sources::device_flow::Outcome;
use crate::integrations::sources::{catalog, device_flow, install};
use crate::routes::{given, ok};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 7] = procedures![
    "capabilities/catalogSearch" => catalog_search,
    "capabilities/deviceFlow/begin" => begin_device_flow,
    "capabilities/deviceFlow/poll" => poll_device_flow,
    "capabilities/install" => add,
    "capabilities/list" => list,
    "capabilities/remove" => remove,
    "capabilities/sourcePresets" => source_presets,
];

async fn catalog_search(call: Call, input: Value) -> Result<Value, Error> {
    let in_public = input.at("usePublicCatalog").is_truthy();
    catalog::search(&call, given(&input, "query"), in_public).await
}

async fn assert_server(call: &Call) -> Result<(), Error> {
    assert_personal(&call.db, &call.actor.space_id, Own::Server).await?;
    assert_tool(&call.db, &call.actor, &[]).await
}

async fn begin_device_flow(call: Call, input: Value) -> Result<Value, Error> {
    assert_server(&call).await?;
    device_flow::begin(&call, given(&input, "presetId")).await
}

async fn poll_device_flow(call: Call, input: Value) -> Result<Value, Error> {
    assert_server(&call).await?;
    match device_flow::poll(&call, given(&input, "sessionToken")).await? {
        Outcome::Told(told) => Ok(told),
        Outcome::Allowed(preset, token) => {
            let install = install::install_preset(&call, preset, &token).await?;
            let connected = [("status", "connected".into()), ("install", install)];
            Ok(Object::from_iter(connected).into())
        }
    }
}

async fn add(call: Call, input: Value) -> Result<Value, Error> {
    install::install(&call, &input).await
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    capabilities::list(&call).await
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    capabilities::remove(&call, given(&input, "id")).await?;
    Ok(ok())
}

async fn source_presets(call: Call, _: Value) -> Result<Value, Error> {
    capabilities::presets(&call).await
}
