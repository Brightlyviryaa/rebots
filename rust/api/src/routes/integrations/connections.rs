//! Apps connected through a provider. Mirrors parts of `apps/api/src/routes/connections.ts`.

use rakazo_contract::value::Value;

use crate::integrations::connections;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "connections/catalog" => none_offered,
    "connections/list" => list,
    "connections/rename" => rename,
    "connections/tools" => none_offered,
];

async fn none_offered(call: Call, _: Value) -> Result<Value, Error> {
    connections::none_offered(&call).await
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    connections::list(&call).await
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    connections::rename(&call, &input).await
}
