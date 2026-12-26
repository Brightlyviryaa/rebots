//! Makes a routine. One that watches something is still made by the TypeScript API, which can ask
//! the bot's apps and its computer.

use rakazo_contract::value::Value;
use rakazo_core::dates::instant;
use rakazo_core::routines::is_one_shot;
use rakazo_db::query::Queries;
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};

use super::events::{Events, of_space};
use super::timing::{self, Ending, is_mixed};
use super::{
    COLUMNS, Owner, Routine, assert_changeable, assert_mail, bad, forbidden, notice, views, wake,
};
use crate::auth::session::Actor;
use crate::models::roles::assert_runs;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::say;

pub const ONLY_CREATOR: &str = "Only the bot's creator can add a webhook, GitHub, email, or Space event trigger to its routines.";
pub const MIXED: &str = "A one-time schedule can't be combined with other schedules.";
pub const FROM_CHAT: &str = "One-shot schedules must be created from chat.";

pub fn texts(value: &Value) -> Option<Vec<String>> {
    let texts = value.as_array()?.iter().filter_map(Value::as_str);
    Some(texts.map(str::to_owned).collect())
}

/// What starts the routine besides its timing, as the columns and as the subscriptions hold it.
fn starts(input: &Value) -> (Events, Value) {
    let asked = input.at("subscriptions");
    if asked.is_undefined() {
        let events = Events::asked(input);
        let subscriptions = events.subscriptions(Vec::new());
        return (events, subscriptions);
    }
    let events = Events::of(asked, input.at("eventFilters").at("watch"));
    (events, asked.clone())
}

/// Refuses a schedule that no routine can have, also of one that is off.
pub fn assert_schedule(input: &Value) -> Result<(), Error> {
    let crons = texts(input.at("crons")).unwrap_or_default();
    if is_mixed(&crons) {
        return Err(bad(MIXED));
    }
    if !crons.is_empty() && !is_one_shot(&crons) {
        timing::next(&crons, given(input, "timezone"))?;
    }
    Ok(())
}

pub async fn create(call: &Call, input: &Value) -> Result<Value, Error> {
    let crons = texts(input.at("crons")).unwrap_or_default();
    let active = input.at("active").is_truthy();
    if is_mixed(&crons) {
        return Err(bad(MIXED));
    }
    if active && is_one_shot(&crons) {
        return Err(bad(FROM_CHAT));
    }
    let actor = &call.actor;
    let bot = Owner::get(call, given(input, "botId")).await?;
    assert_changeable(call, &bot.id).await?;
    let (events, subscriptions) = starts(input);
    let of_space = !of_space(&subscriptions).is_empty();
    // What these deliver runs as the bot's creator, and starts only their routines.
    let inbound = events.webhook || events.git || events.senders.is_some() || of_space;
    if inbound && actor.user_id != bot.user_id {
        return Err(forbidden(ONLY_CREATOR));
    }
    if events.senders.is_some() {
        assert_mail(call, &bot.id).await?;
    }
    let text = |name| input.at(name).as_str();
    let (provider, model) = (text("modelProvider"), text("modelId"));
    if let (Some(provider), Some(model)) = (provider, model) {
        assert_runs(call, provider, model).await?;
    }
    let zone = given(input, "timezone");
    // A schedule is checked even while the routine is off.
    let next_run = if crons.is_empty() || is_one_shot(&crons) {
        None
    } else {
        let next = timing::next(&crons, zone)?;
        active.then_some(next)
    };
    let ending = Ending {
        ends: ends(input),
        crons: &crons,
        watches: false,
        next_run,
        events: events.any() || of_space,
    };
    ending.check(true, true)?;
    let new = New {
        bot: &bot.id,
        is_private: bot.private,
        input,
        next_run,
    };
    let routine = new.insert(&call.db, actor).await?;
    if let Some(thread) = &bot.thread {
        let payload = [("name", routine.name.as_str())].into_iter().collect();
        say(call, thread, &bot.id, "routine.created", payload).await?;
    }
    if let Some(at) = routine.next_run.filter(|_| routine.active) {
        wake(&call.services, &routine.id, at).await?;
    }
    notice::say(call, &routine, "created").await;
    views::one(call, routine, &bot.user_id).await
}

fn ends(input: &Value) -> Option<Timestamp> {
    let ends = input.at("endsAt").as_str();
    ends.and_then(instant).map(Timestamp)
}

/// A routine that was checked.
pub struct New<'a> {
    pub bot: &'a str,
    /// Whether only who makes it sees it, as the bot has a chat with each member.
    pub is_private: bool,
    pub input: &'a Value,
    pub next_run: Option<Timestamp>,
}

impl New<'_> {
    pub async fn insert(&self, db: &impl Queries, actor: &Actor) -> Result<Routine, Error> {
        let input = self.input;
        let (events, subscriptions) = starts(input);
        let text = |name| input.at(name).as_str();
        let flag = |name| input.at(name).is_truthy();
        let to_messaging_app = !matches!(input.at("sendToMessagingApp"), Value::Bool(false));
        let member = self.is_private.then_some(&actor.user_id);
        let (filters, subscriptions) = (events.filters.into(), subscriptions.into());
        let (filters, subscriptions): (serde_json::Value, serde_json::Value) =
            (filters, subscriptions);
        let (id, now) = (row_id::create()?, Timestamp::now());
        let params: [&dyn Param; 26] = [
            &id,
            &actor.space_id,
            &self.bot,
            &actor.user_id,
            &member,
            &Name(given(input, "name")),
            &given(input, "prompt"),
            &texts(input.at("crons")).unwrap_or_default(),
            &given(input, "timezone"),
            &flag("notify"),
            &flag("inChat"),
            &to_messaging_app,
            &flag("rememberItems"),
            &flag("active"),
            &subscriptions,
            &events.webhook,
            &events.git,
            &events.chat,
            &events.senders,
            &filters,
            &text("modelProvider"),
            &text("modelId"),
            &text("thinkingLevel"),
            &self.next_run,
            &ends(input),
            &now,
        ];
        let sql = format!(
            r#"INSERT INTO "routines" AS routine ("id", "spaceId", "botId", "userId", "memberUserId", "name", "prompt",
            "crons", "timezone", "notify", "inChat", "sendToMessagingApp", "rememberItems", "active", "subscriptions",
            "webhookEnabled", "githubEnabled", "messageProvider", "emailSenders", "eventFilters", "modelProvider",
            "modelId", "thinkingLevel", "nextRunAt", "endsAt", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22,
            $23, $24, $25, $26, $26) RETURNING {COLUMNS}"#
        );
        let row = db.first(&sql, &params).await?.ok_or(Error::Missing)?;
        Routine::read(&row)
    }
}
