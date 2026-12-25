//! Changes and deletes routines. A change to what a routine watches is still saved by the TypeScript
//! API, which can ask the bot's apps and its computer.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_core::routines::is_one_shot;
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries};
use rakazo_db::text::stored_name;
use rakazo_db::value::{Param, Timestamp};

use super::create::{FROM_CHAT, MIXED, ONLY_CREATOR, texts};
use super::events::{self, Events, of_space, stored_of_space};
use super::timing::{self, Ending, end_in, is_ending, is_mixed};
use super::{
    COLUMNS, Owner, Routine, assert_changeable, assert_mail, bad, forbidden, forget, has_computer,
    not_found, notice, views, wake,
};
use crate::bots;
use crate::models::catalog::canonical;
use crate::models::roles::assert_runs;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::say;

const NO_COMPUTER: &str = "This routine can't use your computer.";
/// How long a watch that is turned on waits for its first look.
const FIRST_LOOK_MS: i64 = 2_000;

/// Columns with what they are to hold.
#[derive(Default)]
struct Columns(Vec<(&'static str, Box<dyn Param>)>);

impl Columns {
    fn set(&mut self, column: &'static str, value: impl Param + 'static) {
        self.0.push((column, Box::new(value)));
    }

    fn set_given(&mut self, column: &'static str, value: Option<impl Param + 'static>) {
        if let Some(value) = value {
            self.set(column, value);
        }
    }
}

/// The model a change leaves, and how much it thinks.
#[derive(PartialEq)]
struct Runs {
    provider: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
}

fn is_given(text: Option<&String>) -> bool {
    text.is_some_and(|text| !text.is_empty())
}

/// Text a change may leave as it is, set or clear.
fn after(input: &Value, name: &str, before: Option<&String>) -> Option<String> {
    match input.at(name) {
        Value::Undefined => before.cloned(),
        value => value.as_str().map(str::to_owned),
    }
}

impl Runs {
    async fn after(call: &Call, input: &Value, routine: &Routine) -> Result<Self, Error> {
        let provider = after(input, "modelProvider", routine.provider.as_ref());
        let model = after(input, "modelId", routine.model.as_ref());
        let named = |provider: &Option<String>| {
            canonical(provider.as_deref().unwrap_or_default()).to_owned()
        };
        let is_other = named(&provider) != named(&routine.provider) || model != routine.model;
        if is_given(provider.as_ref()) != is_given(model.as_ref()) {
            let message = "Model provider and model id must both be set or both cleared";
            return Err(bad(message));
        }
        let has = is_given(model.as_ref());
        if input.at("thinkingLevel").is_truthy() && !has {
            return Err(bad("Pick a model for this routine first"));
        }
        // How much to think belongs to a model, so another one starts without.
        let before = routine.thinking.as_ref().filter(|_| !is_other);
        let thinking = after(input, "thinkingLevel", before).filter(|_| has);
        if let (true, Some(provider), Some(model)) = (is_other && has, &provider, &model) {
            assert_runs(call, provider, model).await?;
        }
        Ok(Self {
            provider,
            model,
            thinking,
        })
    }
}

/// The routine's next run once a change is made.
struct Timed {
    next_run: Option<Timestamp>,
    /// Whether the change concerns when it runs.
    moved: bool,
}

/// Whether the routine is one that runs once and has not yet.
fn waits_once(routine: &Routine) -> bool {
    routine.next_run.is_none() && routine.last_run.is_none()
}

/// What the change makes of the routine's triggers.
struct Triggers<'a> {
    active: bool,
    crons: &'a [String],
    zone: &'a str,
    /// Whether something is watched.
    watches: bool,
    /// Whether another condition narrows what is watched.
    narrows: bool,
    ends: Option<Timestamp>,
}

impl Triggers<'_> {
    fn timed(&self, input: &Value, routine: &Routine) -> Result<Timed, Error> {
        let Self {
            active,
            crons,
            zone,
            ..
        } = *self;
        if is_mixed(crons) {
            return Err(bad(MIXED));
        }
        let once = is_one_shot(crons);
        if active && once {
            if !is_one_shot(&routine.crons) {
                return Err(bad(FROM_CHAT));
            }
            if routine.next_run.is_none() && routine.last_run.is_some() {
                return Err(bad("This one-shot already ran."));
            }
        }
        let turns_on = active && !routine.active;
        let moved = turns_on || crons != routine.crons || zone != routine.timezone;
        let is_ending = is_ending(routine);
        let resumes = routine.next_run.is_none() && (!is_ending || self.ends != routine.ends);
        let mut next = None;
        if !crons.is_empty() && !once && (moved || active && resumes) {
            let is_over =
                |next: &Timestamp| is_ending && self.ends.is_some_and(|ends| *next > ends);
            next = Some(timing::next(crons, zone)?).filter(|next| !is_over(next));
        }
        let asked = input.at("runAt").as_str();
        let mut armed = None;
        if active && once && waits_once(routine) {
            let at = asked.ok_or_else(|| bad("Add a run time for this one-shot."))?;
            let at = instant(at).map(Timestamp);
            let at = at.filter(|at| *at > Timestamp::now());
            armed = Some(at.ok_or_else(|| bad("Run time must be in the future."))?);
        } else if asked.is_some() {
            let message = "A run time is only for one-shots that have not run yet.";
            return Err(bad(message));
        }
        let next_run = if !active {
            None
        } else if self.watches {
            if turns_on || self.narrows || resumes {
                // It looks right away, and otherwise keeps its rhythm.
                Some(Timestamp(Timestamp::now().0 + FIRST_LOOK_MS))
            } else {
                routine.next_run
            }
        } else if crons.is_empty() {
            None
        } else {
            armed.or(next).or(routine.next_run)
        };
        Ok(Timed { next_run, moved })
    }
}

/// The prompt that may use its owner's own computer, as a hash: the one their editor showed them,
/// which the same change saves.
async fn approved(
    call: &Call,
    input: &Value,
    routine: &Routine,
    bot: &Owner,
) -> Result<String, Error> {
    let prompt = input.at("prompt").as_str();
    let prompt = prompt.ok_or_else(|| bad(NO_COMPUTER))?;
    if !has_computer(call, &routine.user_id).await? {
        return Err(bad(NO_COMPUTER));
    }
    let sql = r#"SELECT 1 FROM "threads" WHERE "id" = $1 AND "groupId" IS NOT NULL"#;
    let group = call.db.first(sql, &[&routine.thread_id]).await?;
    if bot.user_id != routine.user_id || group.is_some() {
        return Err(bad(NO_COMPUTER));
    }
    if !bot.uses_computer {
        let message = "This bot doesn't have permission to use your computer.";
        return Err(bad(message));
    }
    Ok(digest(prompt))
}

/// Whether a save changed anything a person edits, or when it next runs.
fn is_edited(before: &Routine, after: &Routine) -> bool {
    let texts = |one: &Routine| {
        [
            Some(one.name.clone()),
            Some(one.prompt.clone()),
            Some(one.timezone.clone()),
            one.chat.clone(),
            one.senders.clone(),
            one.provider.clone(),
            one.model.clone(),
            one.thinking.clone(),
        ]
    };
    let flags = |one: &Routine| {
        [
            one.active,
            one.notify,
            one.to_messaging_app,
            one.in_chat,
            one.webhook,
            one.git,
        ]
    };
    texts(before) != texts(after)
        || flags(before) != flags(after)
        || before.crons != after.crons
        || before.filters != after.filters
        || before.watch != after.watch
        || before.next_run != after.next_run
        || before.ends != after.ends
}

pub async fn update(call: &Call, input: &Value) -> Result<Value, Error> {
    let actor = &call.actor;
    // An archived bot's routines stay off.
    let open = r#"AND EXISTS (SELECT 1 FROM "bots" WHERE "id" = routine."botId" AND "archivedAt" IS NULL)"#;
    let routine = Routine::find(call, given(input, "routineId"), open).await?;
    let routine = routine.ok_or_else(not_found)?;
    // It runs with its owner's accounts, so only they change what it does. Anyone in the Space may
    // turn it on or off.
    let mut asked = input.as_object().into_iter().flat_map(Object::iter);
    let changes =
        asked.any(|(name, value)| !matches!(name, "routineId" | "active") && !value.is_undefined());
    if routine.user_id != actor.user_id && changes {
        return Err(forbidden("Only the routine's owner can change it."));
    }
    let bot = Owner::get(call, &routine.bot_id).await?;
    assert_changeable(call, &bot.id).await?;

    let own_watch = events::watch(call, &routine);
    let drops = input.at("watch") == &Value::Null;
    let watch = own_watch.as_ref().filter(|_| !drops);
    let known_filters = events::filters(call, &routine).unwrap_or_default();
    let filters = input.at("eventFilters");
    let subscriptions = input.at("subscriptions");
    let is_listed = !subscriptions.is_undefined();
    let events = if is_listed {
        let narrowed = if !filters.is_undefined() {
            filters.at("watch")
        } else if drops {
            &Value::Undefined
        } else {
            known_filters.at("watch")
        };
        Events::of(subscriptions, narrowed)
    } else {
        let flag = |name, before| match input.at(name) {
            Value::Bool(flag) => *flag,
            _ => before,
        };
        Events {
            webhook: flag("webhookEnabled", routine.webhook),
            git: flag("githubEnabled", routine.git),
            chat: after(input, "messageProvider", routine.chat.as_ref()),
            senders: after(input, "emailSenders", routine.senders.as_ref()),
            filters: filters.clone(),
        }
    };
    let before = stored_of_space(call, &routine);
    let for_space = if is_listed {
        of_space(subscriptions)
    } else {
        before.clone()
    };
    let mails = events.senders.is_some() && events.senders != routine.senders;
    // What these deliver runs as the bot's creator, and starts only their routines.
    let inbound = events.webhook && !routine.webhook
        || events.git && !routine.git
        || mails
        || !for_space.is_empty() && for_space != before;
    if inbound && routine.user_id != bot.user_id {
        return Err(forbidden(ONLY_CREATOR));
    }
    if mails {
        assert_mail(call, &bot.id).await?;
    }
    if let Some(message) = events.refuses(&events.filters, watch) {
        return Err(bad(message));
    }
    let saved = events.filters_after(call, &routine, &events.filters, watch, drops)?;
    let is_said = |name: &&str| !input.at(name).is_undefined();
    let columns = [
        "webhookEnabled",
        "githubEnabled",
        "messageProvider",
        "emailSenders",
    ];
    let mut runs_on = ["modelProvider", "modelId", "thinkingLevel"].iter();
    let runs = Runs::after(call, input, &routine).await?;

    let active = match input.at("active") {
        Value::Bool(active) => *active,
        _ => routine.active,
    };
    // What cannot be read is still what the routine watches, until it is replaced.
    let watches = !drops && !routine.watch.is_nullish();
    if active && watches && routine.watch.at("routeKey").as_str() == Some("transferred") {
        let message = "The new owner must choose a different tool or replace the trigger before resuming this routine.";
        return Err(bad(message));
    }
    let crons = texts(input.at("crons")).unwrap_or_else(|| routine.crons.clone());
    let has_events = events.any() || !for_space.is_empty();
    if crons.is_empty() && !has_events && !watches {
        let message = "Add a schedule, webhook, GitHub, message, email, or change trigger";
        return Err(bad(message));
    }
    if watches && !crons.is_empty() {
        let message = "A change trigger checks on its own interval; remove the schedule";
        return Err(bad(message));
    }
    let zone = input.at("timezone").as_str().unwrap_or(&routine.timezone);
    let ends = match input.at("endsAt") {
        Value::Undefined => end_in(routine.ends, &routine.timezone, zone),
        ends => ends.as_str().and_then(instant).map(Timestamp),
    };
    let watch_filter = |filters: &Value| {
        Some(filters.at("watch"))
            .filter(|own| !own.is_nullish())
            .cloned()
    };
    let narrows = saved
        .as_ref()
        .is_some_and(|saved| watch_filter(saved) != watch_filter(&known_filters));
    let unwatches = drops && own_watch.is_some();
    let triggers = Triggers {
        active,
        crons: &crons,
        zone,
        watches,
        narrows,
        ends,
    };
    let Timed { next_run, moved } = triggers.timed(input, &routine)?;
    let other_end = ends != routine.ends;
    let reschedules = next_run != routine.next_run;
    let ending = Ending {
        ends,
        crons: &crons,
        watches,
        next_run,
        events: has_events,
    };
    let asks_end = !input.at("endsAt").is_undefined();
    ending.check(asks_end && other_end, other_end || reschedules)?;
    let computer = match input.at("useComputer") {
        Value::Undefined => None,
        Value::Bool(true) => Some(Some(approved(call, input, &routine, &bot).await?)),
        _ => Some(None),
    };

    let given = |name| input.at(name).as_str().map(str::to_owned);
    let flag = |name| match input.at(name) {
        Value::Bool(flag) => Some(*flag),
        _ => None,
    };
    let mut to = Columns::default();
    let mut from = Columns::default();
    let name = given("name").map(|name| stored_name(&name).into_owned());
    to.set_given(r#""name""#, name);
    to.set_given(r#""prompt""#, given("prompt"));
    to.set_given(r#""crons""#, texts(input.at("crons")));
    to.set_given(r#""timezone""#, given("timezone"));
    if let Some(active) = flag("active") {
        to.set(r#""active""#, active);
        // It is the member's own choice, so a restored bot does not undo it.
        to.set(r#""resumeOnRestore""#, false);
    }
    to.set_given(r#""notify""#, flag("notify"));
    // What a watch read is not its owner's words, so it never runs as a turn in the chat.
    let in_chat = if watch.is_some() {
        Some(false)
    } else {
        flag("inChat")
    };
    to.set_given(r#""inChat""#, in_chat);
    to.set_given(r#""sendToMessagingApp""#, flag("sendToMessagingApp"));
    to.set_given(r#""rememberItems""#, flag("rememberItems"));
    let approves = matches!(computer, Some(Some(_)));
    to.set_given(r#""computerPromptHash""#, computer);
    let json = serde_json::Value::from;
    if is_listed {
        to.set(r#""subscriptions""#, json(subscriptions.clone()));
    } else if columns.iter().any(is_said) || saved.is_some() {
        let own = saved.as_ref().unwrap_or(&known_filters);
        let own = Events {
            senders: events::senders(events.senders.as_deref()).map(str::to_owned),
            filters: own.clone(),
            ..events.clone()
        };
        to.set(r#""subscriptions""#, json(own.subscriptions(before)));
    }
    let [webhook, git, chat, senders] = columns.map(|name| is_listed || is_said(&name));
    to.set_given(r#""webhookEnabled""#, webhook.then_some(events.webhook));
    to.set_given(r#""githubEnabled""#, git.then_some(events.git));
    to.set_given(r#""messageProvider""#, chat.then_some(events.chat));
    to.set_given(r#""emailSenders""#, senders.then_some(events.senders));
    to.set_given(r#""eventFilters""#, saved.map(json));
    if runs_on.any(is_said) {
        to.set(r#""modelProvider""#, runs.provider);
        to.set(r#""modelId""#, runs.model);
        to.set(r#""thinkingLevel""#, runs.thinking);
        from.set(r#""modelProvider""#, routine.provider.clone());
        from.set(r#""modelId""#, routine.model.clone());
        from.set(r#""thinkingLevel""#, routine.thinking.clone());
    }
    if drops {
        to.set(r#""watch""#, None::<serde_json::Value>);
    }
    if unwatches {
        to.set(r#""watchState""#, None::<serde_json::Value>);
    }
    if reschedules {
        to.set(r#""nextRunAt""#, next_run);
        from.set(r#""nextRunAt""#, routine.next_run);
    }
    if other_end {
        to.set(r#""endsAt""#, ends);
    }
    if flag("active").is_some() || moved || unwatches || narrows {
        from.set(r#""active""#, routine.active);
    }
    let row = write(call, &routine, to, from, approves).await?;

    if let Some(thread) = &bot.thread
        && (routine.member_user_id.is_none() || bot.private)
    {
        let payload = [
            ("routineId", Value::from(row.id.as_str())),
            ("active", row.active.into()),
        ];
        let payload = payload.into_iter().collect();
        say(call, thread, &bot.id, "routine.updated", payload).await?;
    }
    if routine.active != row.active || moved || unwatches || routine.next_run != row.next_run {
        match row.next_run.filter(|_| row.active) {
            Some(at) => wake(&call.services, &row.id, at).await?,
            None => forget(&call.services, &row.id).await?,
        }
    }
    if is_edited(&routine, &row) {
        let change = match (routine.active, row.active) {
            (false, true) => "enabled",
            (true, false) => "disabled",
            _ => "updated",
        };
        notice::say(call, &row, change).await;
    }
    views::one(call, row, &bot.user_id).await
}

/// Saves the change where the routine is still as it was read, so that no edit, run or archived bot
/// in between is written over.
async fn write(
    call: &Call,
    routine: &Routine,
    mut to: Columns,
    from: Columns,
    approves: bool,
) -> Result<Routine, Error> {
    if !to.0.is_empty() {
        to.set(r#""updatedAt""#, Timestamp::now());
    }
    let mut params: Vec<&dyn Param> = vec![&routine.id, &routine.updated];
    let sets = to.0.iter().enumerate();
    let sets = sets.map(|(index, (column, _))| format!("{column} = ${}", index + 3));
    let sets: Vec<String> = sets.collect();
    params.extend(to.0.iter().map(|(_, value)| &**value as &dyn Param));
    let first = params.len() + 1;
    let same = from.0.iter().enumerate().map(|(index, (column, _))| {
        format!(
            " AND routine.{column} IS NOT DISTINCT FROM ${}",
            first + index
        )
    });
    let same: String = same.collect();
    params.extend(from.0.iter().map(|(_, value)| &**value as &dyn Param));
    let own = format!(
        r#"WHERE routine."id" = $1 AND routine."updatedAt" = $2{same}
            AND EXISTS (SELECT 1 FROM "bots" WHERE "id" = routine."botId" AND "archivedAt" IS NULL)"#
    );
    let sql = if sets.is_empty() {
        format!(r#"SELECT {COLUMNS} FROM "routines" AS routine {own}"#)
    } else {
        let sets = sets.join(", ");
        format!(r#"UPDATE "routines" AS routine SET {sets} {own} RETURNING {COLUMNS}"#)
    };
    let row = if approves {
        let tx = call.db.begin(Options::default()).await?;
        // A computer that is paired or removed takes the same lock before it clears approvals.
        let lock = "SELECT pg_advisory_xact_lock(hashtext('routine_computer'), hashtext($1))";
        tx.execute(lock, &[&routine.user_id]).await?;
        if !has_computer(call, &routine.user_id).await? {
            return Err(bad(NO_COMPUTER));
        }
        // The table clears an approval that a change leaves as it was, so this one starts from none.
        let clear = r#"UPDATE "routines" SET "computerPromptHash" = NULL WHERE "id" = $1"#;
        tx.execute(clear, &[&routine.id]).await?;
        let row = tx.first(&sql, &params).await?;
        if row.is_some() {
            tx.commit().await?;
        }
        row
    } else {
        call.db.first(&sql, &params).await?
    };
    if let Some(row) = row {
        return Routine::read(&row);
    }
    let sql = r#"SELECT 1 FROM "routines" AS routine JOIN "bots" AS bot ON bot."id" = routine."botId"
        WHERE routine."id" = $1 AND routine."spaceId" = $2 AND bot."archivedAt" IS NULL"#;
    let params: [&dyn Param; 2] = [&routine.id, &call.actor.space_id];
    if call.db.first(sql, &params).await?.is_some() {
        return Err(ClientError::new(Kind::Conflict, "Routine changed; retry.").into());
    }
    Err(ClientError::new(Kind::NotFound, "Not Found").into())
}

/// Deletes a routine, which any member may, as they may turn it off.
pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let routine = Routine::find(call, id, "").await?.ok_or(Error::Missing)?;
    // Its owner may whatever became of their place in the bot.
    if routine.user_id != call.actor.user_id {
        bots::get_any(call, &routine.bot_id).await?;
        assert_changeable(call, &routine.bot_id).await?;
    }
    let sql = r#"DELETE FROM "routines" WHERE "id" = $1"#;
    if call.db.execute(sql, &[&routine.id]).await? == 0 {
        return Err(Error::Missing);
    }
    forget(&call.services, &routine.id).await?;
    notice::say(call, &routine, "deleted").await;
    Ok(())
}
