//! What besides its timing starts a routine. It is stored twice for now: as a list of subscriptions
//! and in the columns of the release before. Mirrors
//! `packages/contracts/src/routines/routine-subscriptions.ts` and the conditions of `routine.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;

use super::Routine;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::Column;

pub const FILTERS: Column = column("eventFilters", &["eventFilters"]);
const SUBSCRIPTIONS: Column = column("subscriptions", &["subscriptions"]);
const WATCH: Column = column("watch", &["watch"]);
const WATCHED: Column = column("watchState", &["watchState"]);

/// What can start a routine under a condition.
const TRIGGERS: [&str; 5] = ["webhook", "git", "email", "chat", "watch"];

const fn column(name: &'static str, path: &'static [&'static str]) -> Column {
    Column {
        table: "routines",
        name,
        procedure: "routines/list",
        path,
    }
}

/// A stored value where it still has its shape.
fn read(call: &Call, column: &Column, value: &Value) -> Option<Value> {
    let procedure = call.services.contract.procedure(column.procedure)?;
    let read = procedure.part(column.path, value)?;
    (!read.is_nullish()).then_some(read)
}

pub fn watch(call: &Call, routine: &Routine) -> Option<Value> {
    read(call, &WATCH, &routine.watch)
}

pub fn watched(call: &Call, routine: &Routine) -> Option<Value> {
    read(call, &WATCHED, &routine.watched)
}

pub fn filters(call: &Call, routine: &Routine) -> Option<Value> {
    read(call, &FILTERS, &routine.filters)
}

/// A value that has to be read for the work to go on.
fn required(read: Option<Value>, routine: &Routine, column: &str) -> Result<Value, Error> {
    let message = || {
        let id = &routine.id;
        let message = format!("Stored routines.{column} of row {id} does not match its schema");
        Failure::named("JsonColumnMismatchError", message)
    };
    Ok(read.ok_or_else(message)?)
}

/// The senders whose mail starts it, unless they are none this release knows.
pub fn senders(stored: Option<&str>) -> Option<&str> {
    stored.filter(|senders| matches!(*senders, "owner" | "domain"))
}

fn is_of_space(subscription: &&Value) -> bool {
    subscription.at("kind").as_str() == Some("event")
}

/// The Space's own events in a list of subscriptions, which the columns do not hold.
pub fn of_space(subscriptions: &Value) -> Vec<Value> {
    let all = subscriptions.as_array().unwrap_or_default().iter();
    all.filter(is_of_space).cloned().collect()
}

pub fn stored_of_space(call: &Call, routine: &Routine) -> Vec<Value> {
    read(call, &SUBSCRIPTIONS, &routine.subscriptions)
        .map(|stored| of_space(&stored))
        .unwrap_or_default()
}

/// What a condition asks for, without the parts that ask nothing.
fn parts(filter: &Value) -> impl Iterator<Item = (&'static str, Value)> {
    let contains = filter.at("contains");
    let contains = contains.as_array().filter(|words| !words.is_empty());
    let fields = filter.at("where").as_object();
    let fields = fields.filter(|fields| !fields.is_empty());
    let contains = contains.map(|words| ("contains", Value::from(words.to_vec())));
    let fields = fields.map(|fields| ("where", fields.clone().into()));
    contains.into_iter().chain(fields)
}

/// The columns that name what starts a routine.
#[derive(Clone, Default)]
pub struct Events {
    pub webhook: bool,
    pub git: bool,
    pub chat: Option<String>,
    pub senders: Option<String>,
    /// Which events of each start it.
    pub filters: Value,
}

fn name(value: Option<&String>) -> Option<&str> {
    value.map(String::as_str).filter(|value| !value.is_empty())
}

impl Events {
    pub fn asked(input: &Value) -> Self {
        let text = |name| input.at(name).as_str().map(str::to_owned);
        Self {
            webhook: input.at("webhookEnabled").is_truthy(),
            git: input.at("githubEnabled").is_truthy(),
            chat: text("messageProvider"),
            senders: text("emailSenders"),
            filters: input.at("eventFilters").clone(),
        }
    }

    /// The columns for these subscriptions. The condition of what a routine watches is none of
    /// theirs, so it is given.
    pub fn of(subscriptions: &Value, watch: &Value) -> Self {
        let mut events = Self::default();
        let mut filters = Object::new();
        for one in subscriptions.as_array().unwrap_or_default() {
            let kind = one.at("kind").as_str().unwrap_or_default();
            let text = |name| one.at(name).as_str().map(str::to_owned);
            match kind {
                "webhook" => events.webhook = true,
                "git" => events.git = true,
                "email" => events.senders = text("senders"),
                "chat" => events.chat = text("provider"),
                _ => continue,
            }
            let filter: Object = parts(one).collect();
            if !filter.is_empty() {
                filters.insert(kind, filter);
            }
        }
        if parts(watch).next().is_some() {
            filters.insert("watch", watch.clone());
        }
        events.filters = filters.into();
        events
    }

    /// The columns as subscriptions, with the Space's own events after them.
    pub fn subscriptions(&self, of_space: Vec<Value>) -> Value {
        let one = |kind: &'static str, named: Option<(&'static str, &str)>| {
            let named = named.map(|(name, value)| (name, Value::from(value)));
            let own = [("kind", Value::from(kind))].into_iter().chain(named);
            let one: Object = own.chain(parts(self.filters.at(kind))).collect();
            Value::from(one)
        };
        let senders = name(self.senders.as_ref()).map(|senders| ("senders", senders));
        let provider = name(self.chat.as_ref()).map(|provider| ("provider", provider));
        let own = [
            self.webhook.then(|| one("webhook", None)),
            self.git.then(|| one("git", None)),
            senders.map(|senders| one("email", Some(senders))),
            provider.map(|provider| one("chat", Some(provider))),
        ];
        let all: Vec<Value> = own.into_iter().flatten().chain(of_space).collect();
        all.into()
    }

    pub fn any(&self) -> bool {
        self.webhook
            || self.git
            || name(self.chat.as_ref())
                .or(name(self.senders.as_ref()))
                .is_some()
    }

    /// Whether the routine has a trigger that a condition can narrow.
    fn has(&self, trigger: &str, watch: Option<&Value>) -> bool {
        match trigger {
            "webhook" => self.webhook,
            "git" => self.git,
            "email" => name(self.senders.as_ref()).is_some(),
            "chat" => name(self.chat.as_ref()).is_some(),
            _ => watch.is_some_and(is_narrowable),
        }
    }

    /// Why a routine that these start cannot have one of the conditions.
    pub fn refuses(&self, filters: &Value, watch: Option<&Value>) -> Option<&'static str> {
        let lacks = |trigger: &&&str| filters.at(trigger).is_truthy() && !self.has(trigger, watch);
        let trigger = TRIGGERS.iter().find(lacks)?;
        Some(if *trigger == "watch" && watch.is_some() {
            "Track the fields of the watched items before limiting which changes start the routine"
        } else {
            "Add this trigger before limiting which of its events start the routine"
        })
    }

    fn stored(routine: &Routine) -> Self {
        Self {
            webhook: routine.webhook,
            git: routine.git,
            chat: routine.chat.clone(),
            senders: routine.senders.clone(),
            filters: Value::Undefined,
        }
    }

    /// The conditions a change saves, or nothing where they stay: those it asks for, or else the
    /// stored ones, without that of a trigger the routine no longer has, so that it narrows
    /// nothing once the trigger is added again. One about a chat names people of one app, so
    /// another app drops it too. `drops` says that the change ends what the routine watched.
    pub fn filters_after(
        &self,
        call: &Call,
        routine: &Routine,
        asked: &Value,
        watch: Option<&Value>,
        drops: bool,
    ) -> Result<Option<Value>, Error> {
        let before = Self::stored(routine);
        let is_lost = |trigger: &&str| before.has(trigger, None) && !self.has(trigger, watch);
        let loses = TRIGGERS.iter().any(is_lost);
        let chats = name(before.chat.as_ref()).zip(name(self.chat.as_ref()));
        let moves = chats.is_some_and(|(before, after)| before != after);
        let is_asked = asked.is_truthy();
        if !is_asked && !loses && !drops && !moves {
            return Ok(None);
        }
        // A watch that cannot be read may have had a condition, and is no reason to refuse its end.
        let watched = if drops {
            let stored = self::watch(call, routine);
            !routine.watch.is_nullish() && stored.as_ref().is_none_or(is_narrowable)
        } else if routine.watch.is_nullish() {
            false
        } else {
            is_narrowable(&required(self::watch(call, routine), routine, "watch")?)
        };
        let loses = loses || watched && !self.has("watch", watch);
        if !is_asked && !loses && !moves {
            return Ok(None);
        }
        let filters = if is_asked {
            asked.clone()
        } else {
            let known = routine.senders.is_none() || senders(routine.senders.as_deref()).is_some();
            required(known.then_some(Value::Null), routine, "emailSenders")?;
            required(self::filters(call, routine), routine, "eventFilters")?
        };
        let keeps = |trigger: &&str| {
            let chat = *trigger != "chat" || !moves || is_asked && asked.at("chat").is_truthy();
            chat && self.has(trigger, watch) && filters.at(trigger).is_truthy()
        };
        let kept = TRIGGERS.into_iter().filter(keeps);
        let kept: Object = kept.map(|name| (name, filters.at(name).clone())).collect();
        Ok(Some(kept.into()))
    }
}

/// Whether what a routine watches says which of its items changed: an event of a connected app, or
/// a tool or a command whose items are compared one by one.
fn is_narrowable(watch: &Value) -> bool {
    match watch.at("kind").as_str() {
        Some("mcp") => true,
        Some("tool" | "command") => {
            let tracked = watch.at("track").as_array();
            tracked.is_some_and(|tracked| !tracked.is_empty())
        }
        _ => false,
    }
}
