//! Bots made of the agents of other assistants and of exports. Mirrors the importing procedures of
//! `apps/api/src/routes/bots.ts`. What is made starts inert: nothing runs, and no server is
//! allowed yet.

use rakazo_contract::value::Value;

use crate::bots::import::{self, groups, setup};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 5] = procedures![
    "bots/importCreate" => create,
    "bots/importGroups" => restore_groups,
    "bots/importMany" => create_many,
    "bots/importPreview" => preview,
    "bots/importSetupState" => setup_state,
];

async fn preview(call: Call, input: Value) -> Result<Value, Error> {
    Box::pin(import::preview(&call, &input)).await
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    Box::pin(import::create(&call, &input)).await
}

async fn create_many(call: Call, input: Value) -> Result<Value, Error> {
    Box::pin(import::create_many(&call, &input)).await
}

async fn restore_groups(call: Call, input: Value) -> Result<Value, Error> {
    groups::restore(&call, &input).await
}

async fn setup_state(call: Call, input: Value) -> Result<Value, Error> {
    setup::state(&call, &input).await
}
