//! The email address of a bot. Mirrors `botEmailRoutes` in `apps/api/src/email/bot-email-address.ts`.

use rakazo_contract::value::Value;

use super::super::given;
use crate::bots::{self, Bot};
use crate::mail::addresses;
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "bots/claimEmailAddress" => claim,
    "bots/emailAddress" => address,
    "bots/emailAddresses" => addresses,
    "bots/setEmailRecipient" => set_recipient,
];

async fn own(call: &Call, input: &Value) -> Result<Bot, Error> {
    let bot = bots::get(call, given(input, "botId")).await?;
    if bot.user_id != call.actor.user_id {
        return Err(Refused::new("FORBIDDEN", 403, "Forbidden").into());
    }
    Ok(bot)
}

async fn address(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, given(&input, "botId")).await?;
    addresses::of(&call, &bot).await
}

async fn addresses(call: Call, _: Value) -> Result<Value, Error> {
    addresses::all(&call).await
}

async fn claim(call: Call, input: Value) -> Result<Value, Error> {
    let bot = own(&call, &input).await?;
    addresses::claim(&call, &bot, given(&input, "name")).await
}

async fn set_recipient(call: Call, input: Value) -> Result<Value, Error> {
    let bot = own(&call, &input).await?;
    let allow = input.at("allow").is_truthy();
    let allowed = addresses::allow(&call, &bot, given(&input, "address"), allow).await?;
    call.services
        .signals
        .space_changed(&call.actor.space_id, "mail");
    let allowed: Vec<Value> = allowed.into_iter().map(Value::from).collect();
    Ok(allowed.into())
}
