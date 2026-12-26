//! Group chats. Mirrors `groups` in `apps/api/src/routes/bots.ts`.

use rakazo_contract::value::Value;
use rakazo_core::js::{prefix, trim};
use rakazo_core::names::is_readable;
use rakazo_db::query::Queries;

use super::{given, ok, texts};
use crate::memory::providers;
use crate::roster::group_changes as changes;
use crate::roster::groups::{self, Which};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::messages::Reader;
use crate::threads::pages::{self, Asked};

pub const PROCEDURES: [(&str, Handler); 10] = procedures![
    "groups/archive" => archive,
    "groups/create" => create,
    "groups/duplicate" => duplicate,
    "groups/exists" => exists,
    "groups/get" => get,
    "groups/list" => list,
    "groups/listArchived" => list_archived,
    "groups/remove" => remove,
    "groups/restore" => restore,
    "groups/update" => update,
];

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    Ok(Value::Array(groups::list(&call, Which::Active).await?))
}

async fn list_archived(call: Call, _: Value) -> Result<Value, Error> {
    Ok(Value::Array(groups::list(&call, Which::Closed).await?))
}

/// The group with the newest page of its chat.
async fn get(call: Call, input: Value) -> Result<Value, Error> {
    let group = groups::get(&call, given(&input, "groupId")).await?;
    let reader = Reader::of(&call, given(&group, "threadId"));
    let page = pages::load(&call.db, &reader, Asked::default(), pages::SIZE).await?;
    let Value::Object(mut group) = group else {
        return Err(Error::Missing);
    };
    group.insert("messages", page.messages);
    Ok(group.into())
}

/// Whether the group is in this Space, archived or not.
async fn exists(call: Call, input: Value) -> Result<Value, Error> {
    let sql = r#"SELECT 1 FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2"#;
    let params = [&given(&input, "groupId") as _, &call.actor.space_id as _];
    Ok(call.db.first(sql, &params).await?.is_some().into())
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let bots = texts(input.at("botIds"), |bot| bot);
    groups::create(&call, given(&input, "name"), &bots).await
}

/// Makes another group of the same bots. Those archived since are left out.
async fn duplicate(call: Call, input: Value) -> Result<Value, Error> {
    let group = groups::get(&call, given(&input, "groupId")).await?;
    let bots = texts(group.at("members"), |member| member.at("botId"));
    let name = trim(given(&group, "name"));
    let name = match is_readable(name)? {
        true => format!("{} copy", prefix(name, 75)),
        false => String::new(),
    };
    groups::create(&call, &name, &bots).await
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    Box::pin(changes::update(&call, &input)).await
}

async fn archive(call: Call, input: Value) -> Result<Value, Error> {
    changes::archive(&call, given(&input, "groupId")).await?;
    Ok(ok())
}

async fn restore(call: Call, input: Value) -> Result<Value, Error> {
    changes::restore(&call, given(&input, "groupId")).await?;
    Ok(ok())
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    if providers::serves(&call).await? {
        return Err(Error::Elsewhere);
    }
    Box::pin(changes::remove(&call, given(&input, "groupId"))).await?;
    Ok(ok())
}
