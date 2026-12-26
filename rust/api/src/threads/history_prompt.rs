//! What a bot reads again of a message in its chat. Mirrors `blocksToAgentHistoryText` in
//! `packages/core/src/messages/attachments.ts` and the prompts beside it.

use std::borrow::Cow;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{is_space, json_text, length, number_text, one_line, prefix, text_of};
use rakazo_core::patterns::Pattern;
use rakazo_db::content::history_text::product_text;

use super::asks::asks_approval;
use super::blocks::{asks_secret, is_question, kind};

const MOST_STEPS: usize = 40;
const LONGEST_NOTE: usize = 300;
/// The names of tools are shorter. Only what was imported could have a longer one.
const LONGEST_LABEL: usize = 80;
const OUTCOMES: [&str; 3] = ["succeeded", "failed", "stopped"];
/// The action of a question that opens the import instead of answering.
const IMPORTS: &str = "agent-import";
static ENDS_DRAFT: Pattern = Pattern::new(r"<\s*\/\s*draft\s*>", "gi");

/// The blocks as text, a part to a line.
pub fn text(blocks: &[Value]) -> String {
    let parts = blocks.iter().map(said).filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join("\n")
}

/// The field as JavaScript writes it into a text.
fn field(block: &Value, name: &str) -> String {
    match block.at(name) {
        Value::String(text) => text.clone(),
        Value::Undefined => "undefined".into(),
        other => text_of(&other.clone().into()),
    }
}

fn number(value: &Value) -> Option<f64> {
    value.as_number()
}

fn outcome(step: &Value) -> String {
    let counted = OUTCOMES.into_iter().filter_map(|outcome| {
        let count = number(step.at("outcomes").at(outcome))?;
        (count.fract() == 0.0 && count > 0.0).then_some((outcome, count))
    });
    let counted: Vec<_> = counted.collect();
    match &counted[..] {
        [(outcome, count)] if Some(*count) == number(step.at("count")) => (*outcome).into(),
        _ => {
            let counted = counted
                .iter()
                .map(|(outcome, count)| format!("{} {outcome}", number_text(*count)));
            counted.collect::<Vec<_>>().join(", ")
        }
    }
}

fn cut(text: &str, limit: usize) -> Cow<'_, str> {
    if length(text) > limit {
        format!("{}…", prefix(text, limit)).into()
    } else {
        text.into()
    }
}

fn step(step: &Value) -> Option<String> {
    let mut line = format!("- {}", cut(step.at("label").as_str()?, LONGEST_LABEL));
    if let Some(count) = number(step.at("count")).filter(|count| *count > 1.0) {
        line.push_str(&format!(" ×{}", number_text(count)));
    }
    let outcome = outcome(step);
    if !outcome.is_empty() {
        line.push_str(&format!(" ({outcome})"));
    }
    let note = one_line(step.at("note").as_str().unwrap_or_default());
    if !note.is_empty() {
        line.push_str(&format!(": {}", cut(&note, LONGEST_NOTE)));
    }
    Some(line)
}

fn steps(block: &Value) -> String {
    let steps = block.at("steps").as_array().unwrap_or_default();
    let mut lines: Vec<_> = steps.iter().filter_map(step).collect();
    if lines.is_empty() {
        return String::new();
    }
    let hidden = lines.len().saturating_sub(MOST_STEPS);
    if hidden > 0 {
        lines.truncate(MOST_STEPS);
        lines.push(format!("- …and {hidden} more"));
    }
    format!("[tool calls this reply made]\n{}", lines.join("\n"))
}

/// Text with one space wherever it had any.
fn spaced(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len());
    for character in text.chars() {
        if !is_space(character) {
            spaced.push(character);
        } else if !spaced.ends_with(' ') {
            spaced.push(' ');
        }
    }
    spaced
}

fn ask(block: &Value) -> String {
    let mut asked = field(block, "text");
    let actions = block.at("actions").as_array().unwrap_or_default();
    // The card shows its options with letters, which a typed answer refers to.
    if is_question(block) {
        let options = actions
            .iter()
            .filter(|action| action.at("id").as_str() != Some(IMPORTS));
        for (letter, option) in (b'A'..).map(char::from).zip(options) {
            asked.push_str(&format!("\n{letter}. {}", spaced(&field(option, "label"))));
        }
    }
    // What an approval repeats is in its call, and what a secret card asks for stays hidden.
    let detail = block.at("detail").as_str().unwrap_or_default();
    if !detail.is_empty() && !asks_approval(block) && !asks_secret(block) {
        let draft = ENDS_DRAFT.replaced(detail, None, "&lt;/draft&gt;");
        asked.push_str(&format!("\n<draft>\n{draft}\n</draft>"));
    }
    let answer = block.at("answer");
    if block.at("status").as_str() == Some("answered") && answer.is_truthy() {
        let chosen = actions.iter().find(|action| action.at("id") == answer);
        let label = chosen.map(|chosen| chosen.at("label"));
        let answer = match label.filter(|label| !label.is_nullish()) {
            Some(label) => text_of(&label.clone().into()),
            None => field(block, "answer"),
        };
        asked.push_str(&format!("\nAnswer: {answer}"));
    }
    asked
}

fn point(block: &Value) -> String {
    let fields = block.as_object().into_iter().flat_map(Object::iter);
    let shown = fields.filter(|(name, _)| !matches!(*name, "kind" | "imageArtifactId"));
    let mut shown: Object = shown.map(|(name, value)| (name, value.clone())).collect();
    if block.at("imageArtifactId").is_truthy() {
        shown.insert("image", "attached");
    }
    let json = json_text(&serde_json::Value::from(Value::from(shown)));
    let json = json.replace('<', "\\u003c").replace('>', "\\u003e");
    format!("<screen_source>{json}</screen_source>")
}

fn said(block: &Value) -> String {
    let of = |name| field(block, name);
    let status = block.at("status").as_str().unwrap_or_default();
    match kind(block).unwrap_or_default() {
        "text" | "handoff" if !block.at("text").is_truthy() => String::new(),
        "text" | "handoff" => of("text"),
        "feedback_receipt" => {
            let mut receipt = block.as_object().cloned().unwrap_or_default();
            receipt.insert("status", "submitted");
            json_text(&serde_json::Value::from(Value::from(receipt)))
        }
        "steps" => steps(block),
        "chart" => format!("[chart: {}]", of("name")),
        "point_source" => point(block),
        "products" => {
            let lines = product_text(&block.clone().into());
            format!("[products: {}]", lines.join("; "))
        }
        "app" => format!("[app: {} showed {}]", of("server"), of("tool")),
        "image" if block.at("skipModel").is_truthy() => {
            format!("[image: {} (skipped by the sender)]", of("name"))
        }
        "image" => format!("[image: {}]", of("name")),
        // By its id a later turn changes this page instead of making another.
        "page" => format!(
            "[page: {} (pageId {}, version {})]",
            of("title"),
            of("pageId"),
            of("version")
        ),
        "file" => format!(
            "[file: {} ({}, {} bytes)]",
            of("name"),
            of("mimeType"),
            of("size")
        ),
        // Who said it stays, for the reader to tell the lines of other bots and people apart.
        "bot_message_received" => format!("[from {}] {}", of("fromBotName"), of("text")),
        "bot_message_sent" => format!("[to {}] {}", of("toBotName"), of("text")),
        "channel_message" => format!("[from {}] {}", of("fromLabel"), of("text")),
        "ask" => ask(block),
        "call_request" => {
            let (outcome, opening) = match status {
                "ringing" => ("still ringing", None),
                "answered" => ("the user answered", Some(of("opening"))),
                "declined" => ("the user declined it", None),
                "missed" => ("the user did not answer", None),
                _ => ("undefined", None),
            };
            let opening = opening.map_or_else(String::new, |opening| format!("\n{opening}"));
            let reason = of("reason");
            format!("[you called the user about: {reason}; {outcome}]{opening}")
        }
        // What the other end said is read when it is needed, because nobody vouches for it.
        "phone_call" => {
            let state = if status == "ended" {
                let reason = block.at("endReason");
                let reason = (!reason.is_nullish()).then(|| of("endReason"));
                format!("ended ({})", reason.as_deref().unwrap_or("completed"))
            } else {
                of("status")
            };
            let (label, goal, call) = (of("toLabel"), of("goal"), of("callId"));
            format!("[you phoned {label} about: {goal}; call {call} {state}]")
        }
        // Neither the question, which is the server's text, nor what was sent.
        "tool_question" => {
            let outcome = match status {
                "pending" => "waiting for the user",
                "accepted" => "the user answered",
                "declined" => "the user declined",
                "expired" => "the user did not answer",
                _ => "undefined",
            };
            let source = field(block.at("question"), "source");
            format!("[{source} asked the user a question during a tool call; {outcome}]")
        }
        _ => block.at("text").as_str().unwrap_or_default().into(),
    }
}
