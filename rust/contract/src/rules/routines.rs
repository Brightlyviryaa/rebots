//! Routines and what starts them.

use std::collections::HashSet;

use url::Url;

use super::{Found, Scope, is_null, items, truthy};
use crate::value::Value;

/// The words a field may have, as a list for an error.
fn field_list(names: &[&str]) -> String {
    names.join(", ")
}

pub(super) fn known_event_fields(value: &Value, scope: &Scope, found: &mut Found) {
    let Some(fields) = value.as_object() else {
        return;
    };
    let named: Vec<_> = scope.list("named").collect();
    let kind = scope.text("kind");
    for field in fields.keys().filter(|field| !named.contains(field)) {
        let message = format!("A {kind} event's fields are {}", field_list(&named));
        found.at(field, message);
    }
}

pub(super) fn known_filter_fields(value: &Value, scope: &Scope, found: &mut Found) {
    let triggers = scope.given.get("ROUTINE_EVENT_FIELDS");
    for trigger in scope.list("ROUTINE_EVENT_TRIGGERS") {
        let Some(named) = triggers.and_then(|triggers| triggers.at(trigger).as_array()) else {
            continue;
        };
        let named: Vec<_> = named.iter().filter_map(Value::as_str).collect();
        let Some(fields) = value.at(trigger).at("where").as_object() else {
            continue;
        };
        for field in fields.keys().filter(|field| !named.contains(field)) {
            let message = format!("A {trigger} event's fields are {}", field_list(&named));
            found.say(message, vec![trigger.into(), "where".into(), field.into()]);
        }
    }
}

pub(super) fn distinct_subscriptions(value: &Value, _: &Scope, found: &mut Found) {
    let mut kinds = HashSet::new();
    let mut topics = HashSet::new();
    for (index, subscription) in items(value).iter().enumerate() {
        let text = |key| subscription.at(key).as_str().unwrap_or_default();
        if text("kind") == "event" {
            let topic = text("topic");
            if !topics.insert(topic) {
                let message = format!("Duplicate event subscription for topic \"{topic}\"");
                found.say(message, vec![index.into(), "topic".into()]);
            }
        } else if !kinds.insert(text("kind")) {
            let kind = text("kind");
            let message = format!("A routine can have at most one {kind} subscription");
            found.say(message, vec![index.into(), "kind".into()]);
        }
    }
}

pub(super) fn keeps_a_trigger(value: &Value, scope: &Scope, found: &mut Found) {
    let off = |key| *value.at(key) == Value::Bool(false);
    let clears_events = off("webhookEnabled")
        && off("githubEnabled")
        && is_null(value, "messageProvider")
        && is_null(value, "emailSenders");
    let subscriptions = value.at("subscriptions");
    let clears_subscriptions = subscriptions.as_array().is_some_and(<[_]>::is_empty);
    if value.at("crons").as_array().is_some_and(<[_]>::is_empty)
        && is_null(value, "watch")
        && (clears_subscriptions || (subscriptions.is_undefined() && clears_events))
    {
        found.at("crons", scope.text("ROUTINE_TRIGGER_REQUIRED"));
    }
}

fn is_watchable_url(value: &str) -> bool {
    // An empty fragment is no fragment, as `url.hash` is empty for it.
    Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none_or(str::is_empty)
            && url.fragment().is_none_or(str::is_empty)
            && url.port().is_none()
    })
}

pub(super) fn watch(value: &Value, _: &Scope, found: &mut Found) {
    let kind = value.at("kind").as_str().unwrap_or_default();
    if kind == "mcp" && !truthy(value, "mcpEvent") {
        found.at("mcpEvent", "Pick an MCP event");
    }
    if kind == "files" && items(value.at("paths")).is_empty() {
        found.at("paths", "Add a file or folder to watch");
    }
    if kind == "command" && !truthy(value, "command") {
        found.at("command", "Add a command to run");
    }
    if matches!(kind, "files" | "restock") && truthy(value, "track") {
        let message = "Tracked fields apply to a command, tool, or HTTP endpoint";
        found.at("track", message);
    }
    if kind == "tool" && !truthy(value, "tool") {
        found.at("tool", "Pick a tool to check");
    }
    if kind != "restock" && truthy(value, "variant") {
        found.at("variant", "A variant applies to a product restock");
    }
    if matches!(kind, "http" | "restock")
        && !is_watchable_url(value.at("url").as_str().unwrap_or_default())
    {
        found.at("url", "Enter an HTTPS URL");
    }
}

const BOTH: &str = "Model provider and model id must both be set or both cleared";

/// A change of a routine's model.
pub(super) fn model_change(value: &Value, _: &Scope, found: &mut Found) {
    let provider = value.at("modelProvider");
    let model = value.at("modelId");
    if truthy(value, "modelCredentialId") && !provider.is_truthy() {
        found.at("modelCredentialId", "A model connection needs its model");
        return;
    }
    if provider.is_undefined() && model.is_undefined() {
        return;
    }
    let cleared = *provider == Value::Null && *model == Value::Null;
    if !cleared && !(provider.is_truthy() && model.is_truthy()) {
        found.at("modelId", BOTH);
    }
}

fn model(value: &Value, found: &mut Found) {
    let provider = !value.at("modelProvider").is_nullish();
    if provider == value.at("modelId").is_nullish() {
        found.at("modelId", BOTH);
    } else if truthy(value, "thinkingLevel") && !provider {
        found.at("thinkingLevel", "Pick a model for this routine first");
    }
}

/// Whether a change trigger says which item changed, so a filter can pick some.
fn is_narrowable(watch: &Value) -> bool {
    match watch.at("kind").as_str() {
        Some("mcp") => true,
        Some("tool" | "command") => !items(watch.at("track")).is_empty(),
        _ => false,
    }
}

pub(super) fn routine(value: &Value, scope: &Scope, found: &mut Found) {
    model(value, found);
    let subscriptions = value.at("subscriptions");
    let legacy = subscriptions.is_undefined();
    let events = if legacy {
        [
            "webhookEnabled",
            "githubEnabled",
            "messageProvider",
            "emailSenders",
        ]
        .iter()
        .any(|key| truthy(value, key))
    } else {
        !items(subscriptions).is_empty()
    };
    let watch = value.at("watch");
    let scheduled = !items(value.at("crons")).is_empty();
    if !scheduled && !events && watch.is_nullish() {
        found.at("crons", scope.text("ROUTINE_TRIGGER_REQUIRED"));
    }
    if watch.is_truthy() && scheduled {
        let message = "A change trigger checks on its own interval; remove the schedule";
        found.at("watch", message);
    }
    let filters = value.at("eventFilters");
    for trigger in scope.list("ROUTINE_EVENT_TRIGGERS") {
        // With subscriptions, only the change trigger is still set here.
        let filtered = truthy(filters, trigger) && (legacy || trigger == "watch");
        let present = match trigger {
            "webhook" => truthy(value, "webhookEnabled"),
            "git" => truthy(value, "githubEnabled"),
            "email" => truthy(value, "emailSenders"),
            "chat" => truthy(value, "messageProvider"),
            _ => is_narrowable(watch),
        };
        if filtered && !present {
            let message = if trigger == "watch" && watch.is_truthy() {
                "ROUTINE_EVENT_FILTER_NEEDS_TRACK"
            } else {
                "ROUTINE_EVENT_FILTER_NEEDS_TRIGGER"
            };
            let path = vec!["eventFilters".into(), trigger.into()];
            found.say(scope.text(message), path);
            return;
        }
    }
}
