//! Skills a member keeps. Mirrors `agentSkills` in `apps/api/src/routes/memory.ts`.

use rakazo_contract::value::Value;

use super::{given, ok};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::skills;
use crate::skills::change::{self, Asked};

pub const PROCEDURES: [(&str, Handler); 5] = procedures![
    "agentSkills/list" => list,
    "agentSkills/get" => get,
    "agentSkills/create" => create,
    "agentSkills/update" => update,
    "agentSkills/remove" => remove,
];

fn asked(input: &Value) -> Asked<'_> {
    Asked {
        content: input.at("content").as_str(),
        name: input.at("name").as_str(),
        description: input.at("description").as_str(),
        body: input.at("body").as_str(),
    }
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    skills::list(&call).await
}

async fn get(call: Call, input: Value) -> Result<Value, Error> {
    skills::get(&call, input.at("skillId").as_str(), given(&input, "name")).await
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    change::create(&call, &asked(&input), input.at("organization").is_truthy()).await
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "skillId");
    let file = input.at("file");
    if file.is_undefined() {
        return change::update(&call, id, &asked(&input)).await;
    }
    change::update_file(&call, id, given(file, "path"), given(file, "content")).await
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    change::remove(&call, given(&input, "skillId")).await?;
    Ok(ok())
}
