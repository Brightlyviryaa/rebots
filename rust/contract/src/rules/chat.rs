//! Messages and answers in a chat.

use std::collections::HashSet;

use rakazo_core::js;

use super::{Found, Scope, items, trimmed, truthy};
use crate::value::Value;

pub(super) fn answers_question(value: &Value, _: &Scope) -> bool {
    let answer = value.at("answer");
    let blank = answer.as_str() == Some("");
    if truthy(value, "dismiss") {
        return blank
            && !truthy(value, "username")
            && !truthy(value, "fields")
            && !truthy(value, "clientNonce");
    }
    if truthy(value, "fields") {
        return blank && !truthy(value, "username");
    }
    match answer {
        Value::String(_) => !blank,
        answer => !items(answer.at("selectedIds")).is_empty() || truthy(answer, "otherAnswer"),
    }
}

pub(super) fn side_thread_has_bot(value: &Value, _: &Scope, found: &mut Found) {
    if truthy(value, "sideThreadId") && !truthy(value, "botId") {
        found.silent(vec!["sideThreadId".into()]);
    }
}

pub(super) fn point_sources(value: &Value, _: &Scope, found: &mut Found) {
    if !truthy(value, "pointSources") {
        return;
    }
    if !truthy(value, "botId") || truthy(value, "groupId") {
        found.silent(vec!["pointSources".into()]);
    }
    let attached: HashSet<_> = items(value.at("artifactIds"))
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut crops = HashSet::new();
    for (index, source) in items(value.at("pointSources")).iter().enumerate() {
        let id = source.at("imageArtifactId").as_str().unwrap_or_default();
        let wrong = if id.is_empty() {
            source.at("role").as_str() == Some("region")
        } else {
            !attached.contains(id) || !crops.insert(id)
        };
        if wrong {
            found.silent(vec![
                "pointSources".into(),
                index.into(),
                "imageArtifactId".into(),
            ]);
        }
    }
}

fn has_content(value: &Value) -> bool {
    let any = |key| !items(value.at(key)).is_empty();
    !trimmed(value.at("text")).is_empty()
        || any("artifactIds")
        || any("replyQuotes")
        || any("pointSources")
}

pub(super) fn message(value: &Value, scope: &Scope, found: &mut Found) {
    #[allow(clippy::cast_precision_loss)]
    let fits = |units: usize| units as f64 <= scope.number("THREAD_MESSAGE_TEXT_MAX_LENGTH");
    let speech = value.at("meetingTranscript").as_str().unwrap_or_default();
    if !speech.is_empty() {
        let escaped = speech
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let frame = js::length(scope.text("start")) + js::length(scope.text("end"));
        if fits(js::length(speech)) && !fits(frame + js::length(&escaped)) {
            let message = "The transcript is too long for one message.";
            found.at("meetingTranscript", message);
        }
        if !truthy(value, "botId")
            || !truthy(value, "expectedThreadId")
            || has_content(value)
            || !items(value.at("mentions")).is_empty()
            || ["replyToMessageId", "replyQuote", "fromPage"]
                .iter()
                .any(|key| truthy(value, key))
        {
            let message = "Send a meeting transcript on its own to the original bot chat.";
            found.at("meetingTranscript", message);
        }
        return;
    }
    if !has_content(value) {
        found.at("text", "Provide text, at least one attachment, or a quote");
    }
    if truthy(value, "replyQuotes") {
        if ["replyToMessageId", "replyQuote", "fromPage"]
            .iter()
            .any(|key| truthy(value, key))
        {
            let message = "replyQuotes replaces replyToMessageId and replyQuote";
            found.at("replyQuotes", message);
        }
        // Comments are saved ahead of the text, so together they keep to the message limit.
        let comments = items(value.at("replyQuotes")).iter();
        let parts = comments
            .filter_map(|quote| quote.at("comment").as_str())
            .chain([trimmed(value.at("text"))])
            .filter(|part| !part.is_empty());
        let (count, units) = parts.fold((0, 0), |(count, units), part| {
            (count + 1, units + js::length(part))
        });
        if !fits(units + 2 * usize::saturating_sub(count, 1)) {
            found.at("text", "The message and its quote comments are too long");
        }
    }
    if truthy(value, "replyQuote") && !truthy(value, "replyToMessageId") {
        found.at("replyQuote", "replyQuote requires replyToMessageId");
    }
}

/// A run that says it is thinking names itself, so its mark can be taken away again.
pub(super) fn thinking_activity(value: &Value, scope: &Scope, found: &mut Found) {
    let payload = value.at("payload");
    let activity = payload.at("activity").as_object();
    let marked = activity.is_some_and(|activity| activity.contains("thinking"));
    if value.at("type").as_str() != Some("thread.meta") || !marked {
        return;
    }
    let refusals = scope.refusals("ThreadActivityPayloadSchema", payload);
    if !truthy(value, "runId") || !refusals.is_empty() {
        found.at("payload", "Invalid run activity");
    }
}
