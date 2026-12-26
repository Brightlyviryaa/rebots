//! What members installed. Mirrors parts of `apps/api/src/routes/capabilities.ts`.

use rakazo_contract::value::Value;

use crate::integrations::capabilities;
use crate::routes::{given, ok};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "capabilities/list" => list,
    "capabilities/remove" => remove,
    "capabilities/sourcePresets" => source_presets,
];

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
