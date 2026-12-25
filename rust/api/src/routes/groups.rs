//! Group chats. Mirrors part of `groups` in `apps/api/src/routes/bots.ts`; what reads messages or
//! stops work stays with the TypeScript API until runs and chats are answered here.

use rakazo_contract::value::Value;
use rakazo_core::js::{prefix, trim};
use rakazo_core::names::is_readable;
use rakazo_db::query::Queries;

use super::given;
use crate::roster::groups::{self, Which};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::messages::Reader;
use crate::threads::pages::{self, Asked};

pub const PROCEDURES: [(&str, Handler); 6] = procedures![
    "groups/create" => create,
    "groups/duplicate" => duplicate,
    "groups/exists" => exists,
    "groups/get" => get,
    "groups/list" => list,
    "groups/listArchived" => list_archived,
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
    let reader = Reader {
        services: &call.services,
        space: &call.actor.space_id,
        thread: given(&group, "threadId"),
        viewer: &call.actor.user_id,
    };
    let page = pages::load(&call.db, &reader, Asked::default(), pages::SIZE).await?;
    let messages = page.at("messages").clone();
    let Value::Object(mut group) = group else {
        return Err(Error::Missing);
    };
    group.insert("messages", messages);
    Ok(group.into())
}

/// Whether the group is in this Space, archived or not.
async fn exists(call: Call, input: Value) -> Result<Value, Error> {
    let sql = r#"SELECT 1 FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2"#;
    let params = [&given(&input, "groupId") as _, &call.actor.space_id as _];
    Ok(call.db.first(sql, &params).await?.is_some().into())
}

/// The texts of a list the contract says holds text.
fn texts<'a>(list: &'a Value, part: impl Fn(&'a Value) -> &'a Value) -> Vec<String> {
    let texts = list.as_array().unwrap_or_default().iter();
    let texts = texts.filter_map(|item| part(item).as_str());
    texts.map(str::to_owned).collect()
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
