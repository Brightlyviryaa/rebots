//! Apps connected through a provider. Mirrors `apps/api/src/routes/connections.ts`.

use rakazo_contract::value::Value;

use crate::integrations::connections::{self, Asked};
use crate::routes::given;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 9] = procedures![
    "connections/begin" => begin,
    "connections/beginForOrganization" => begin_for_organization,
    "connections/catalog" => catalog,
    "connections/complete" => complete,
    "connections/list" => list,
    "connections/reconnectOrganization" => reconnect_organization,
    "connections/rename" => rename,
    "connections/revoke" => revoke,
    "connections/tools" => tools,
];

fn asked(input: &Value) -> Asked<'_> {
    Asked {
        connector: input.at("connectorId").as_str(),
        app: given(input, "provider"),
        name: given(input, "displayName"),
    }
}

async fn begin(call: Call, input: Value) -> Result<Value, Error> {
    connections::begin(&call, asked(&input), None, None).await
}

async fn begin_for_organization(call: Call, input: Value) -> Result<Value, Error> {
    connections::begin_shared(&call, asked(&input)).await
}

async fn catalog(call: Call, input: Value) -> Result<Value, Error> {
    connections::catalog(&call, &input).await
}

async fn complete(call: Call, input: Value) -> Result<Value, Error> {
    connections::complete(&call, given(&input, "connectionId")).await
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    connections::list(&call).await
}

async fn reconnect_organization(call: Call, input: Value) -> Result<Value, Error> {
    connections::reconnect(&call, given(&input, "connectionId")).await
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    connections::rename(&call, &input).await
}

async fn revoke(call: Call, input: Value) -> Result<Value, Error> {
    connections::revoke(&call, given(&input, "connectionId")).await
}

async fn tools(call: Call, input: Value) -> Result<Value, Error> {
    connections::tools(&call, &input).await
}
