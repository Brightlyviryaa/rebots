//! Changes bots. Mirrors the first half of `apps/api/src/routes/bots.ts`.

use rakazo_contract::value::Value;
use serde_json::json;

use super::super::{given, ok};
use super::shown;
use crate::auth::audit::{Change, Place};
use crate::bots::create::{self, New};
use crate::bots::{access, intro, order, update};
use crate::models::bot::Saved;
use crate::models::secret::texts;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 8] = procedures![
    "bots/create" => create,
    "bots/distribute" => distribute,
    "bots/duplicate" => duplicate,
    "bots/getAccess" => get_access,
    "bots/reorder" => reorder,
    "bots/restoreInstructions" => restore_instructions,
    "bots/setAccess" => set_access,
    "bots/update" => save,
];

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let text = |name: &str| input.at(name).as_str();
    let flag = |name: &str| match input.at(name) {
        Value::Bool(flag) => Some(*flag),
        _ => None,
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let family = input.at("avatarFamily").as_number();
    let new = New {
        id: text("id"),
        key: text("spawnKey"),
        name: given(&input, "name"),
        description: given(&input, "description"),
        instructions: given(&input, "instructions"),
        heard: input.at("notifyOnFinish").is_truthy(),
        checks_in: flag("dailyCheckIns"),
        manages_fleet: flag("fleetManagement"),
        reply_mode: None,
        private: text("conversationMode") == Some("private"),
        avatar: text("color"),
        family: family.map(|family| family as u32),
        // Older apps send the original style each time, which would keep every new bot to it.
        style: None,
        dedicated: text("computerMode").map(|mode| mode == "dedicated"),
        model: Saved::default(),
        disabled: &[],
    };
    let bot = create::create(&call, &new).await?;
    let greeting = async { intro::begin(&call, &bot).await.map_err(Error::into_failure) };
    call.services
        .log
        .best_effort("bot intro run enqueue", greeting)
        .await;
    Ok(bot)
}

async fn duplicate(call: Call, input: Value) -> Result<Value, Error> {
    create::duplicate(&call, given(&input, "botId")).await
}

async fn get_access(call: Call, input: Value) -> Result<Value, Error> {
    access::read(&call, given(&input, "botId")).await
}

/// Adds someone of the organization to the Space, so that they have the bot too.
async fn distribute(call: Call, input: Value) -> Result<Value, Error> {
    let access = access::distribute(&call, &input).await?;
    let added = Change {
        action: "space.member.added",
        place: Place::Space(&call.actor.space_id),
        target: Some(("user", given(&input, "userId"))),
        label: None,
        metadata: json!({}),
    };
    call.record(added).await;
    Ok(access)
}

/// `Rpc::is_ported` leaves servers that send bots to meetings to the TypeScript API, as those
/// also take the bot out of the calendars of whoever loses it.
async fn set_access(call: Call, input: Value) -> Result<Value, Error> {
    access::set(&call, &input).await
}

async fn reorder(call: Call, input: Value) -> Result<Value, Error> {
    let ids = texts(input.at("botIds")).unwrap_or_default();
    let expected = texts(input.at("expectedBotIds"));
    order::save(&call, &ids, expected.as_deref()).await?;
    Ok(ok())
}

async fn restore_instructions(call: Call, input: Value) -> Result<Value, Error> {
    update::restore_instructions(&call, &input).await?;
    one(&call, &input).await
}

async fn save(call: Call, input: Value) -> Result<Value, Error> {
    update::update(&call, &input).await?;
    one(&call, &input).await
}

async fn one(call: &Call, input: &Value) -> Result<Value, Error> {
    Ok(shown(call, given(input, "botId")).await?.into())
}
