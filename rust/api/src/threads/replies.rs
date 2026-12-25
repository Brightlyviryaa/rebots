//! The line over a reply that says what it answers. Mirrors `messageReplyPreview` in
//! `packages/core/src/messages/message-quote.ts`.

use std::collections::HashMap;
use std::sync::Arc;

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::js::{prefix, trim};
use rakazo_core::visible_text::visible_text;

use super::blocks::{Blocks, is_delivery, is_question, kind, present, without_frame};
use super::messages::Message;
use crate::rpc::Services;
use crate::rpc::error::Error;

/// How much of a text is looked at, and how much of it is shown.
const SOURCE: usize = 100_000;
const EXCERPT: usize = 280;

/// A message something replies to.
pub struct Parent {
    pub role: String,
    pub bot: Option<String>,
    pub author: Option<String>,
    pub blocks: Blocks,
}

impl Parent {
    pub fn of(message: &Message) -> Self {
        Self {
            role: message.role.clone(),
            bot: message.bot.clone(),
            author: message.author.clone(),
            blocks: message.blocks.clone(),
        }
    }

    /// The preview, unless this release does not know what the message holds.
    fn preview(&self, services: &Services, author: Option<Value>) -> Option<Value> {
        let blocks = self
            .blocks
            .intact
            .then(|| self.blocks.checked(services))??;
        let bot = self.bot.clone().map_or(Value::Undefined, Value::from);
        Some(preview(&blocks, &self.role, bot, author))
    }
}

pub fn preview(blocks: &[Value], role: &str, bot: Value, author: Option<Value>) -> Value {
    // A delivery's prompt and files stay hidden, even from a reply to it.
    let hidden = is_delivery(blocks);
    let attached = |wanted| blocks.iter().find(|block| kind(block) == Some(wanted));
    let attachment = attached("image").or_else(|| attached("file"));
    let attachment = attachment.filter(|_| !hidden);
    let mut text = match hidden {
        true => String::new(),
        false => excerpt(blocks, role),
    };
    if let Some(file) = attachment.filter(|file| text.is_empty() && kind(file) == Some("file")) {
        text = file.at("name").as_str().unwrap_or_default().to_owned();
    }
    let page = !blocks.is_empty() && blocks.iter().all(|block| kind(block) == Some("page"));
    let attachment = attachment.map(|block| {
        let part = |name| (name, block.at(name).clone());
        present(["kind", "artifactId", "mimeType", "name"].map(part))
    });
    let preview = present([
        ("role", role.into()),
        ("botId", bot),
        ("author", author.unwrap_or_default()),
        ("text", text.into()),
        (
            "attachment",
            attachment.map_or(Value::Undefined, Value::from),
        ),
        ("page", if page { page.into() } else { Value::Undefined }),
    ]);
    preview.into()
}

/// The first line that says something. What the person or the bot wrote goes before cards.
fn excerpt(blocks: &[Value], role: &str) -> String {
    let rank = |block: &&Value| match kind(block) {
        Some("text") => 0,
        Some("channel_message") => 1,
        _ if is_question(block) => 2,
        _ => 3,
    };
    let shown = blocks
        .iter()
        .filter(|block| !matches!(kind(block), Some("image" | "file")));
    let mut shown: Vec<_> = shown.collect();
    shown.sort_by_key(rank);
    let excerpts = shown.into_iter().map(|block| {
        let said = said(&without_frame(block.clone()));
        let source = prefix(&said, SOURCE);
        // What a person writes is no Markdown.
        match kind(block) == Some("text") && role != "user" {
            true => first_line(&visible_text(source)),
            false => first_line(source),
        }
    });
    let mut excerpts = excerpts.filter(|excerpt| !excerpt.is_empty());
    excerpts.next().unwrap_or_default()
}

fn first_line(text: &str) -> String {
    let mut lines = text.split(['\r', '\n']).map(trim);
    let line = lines.find(|line| !line.is_empty()).unwrap_or_default();
    prefix(line, EXCERPT).to_owned()
}

/// What a block says in words.
fn said(block: &Value) -> String {
    let text = |name| block.at(name).as_str().unwrap_or_default();
    let each = |name, say: fn(&Value) -> String| {
        let all = block.at(name).as_array().unwrap_or_default().iter();
        all.map(say).collect::<Vec<_>>().join(", ")
    };
    let part = |of: &Value, name| of.at(name).as_str().unwrap_or_default().to_owned();
    match kind(block).unwrap_or_default() {
        "text"
        | "ask"
        | "channel_message"
        | "computer"
        | "meta"
        | "progress"
        | "handoff"
        | "bot_message_sent"
        | "bot_message_received" => text("text").to_owned(),
        "choice" => text("question").to_owned(),
        "card" => each("lines", |line| {
            let part = |name| line.at(name).as_str().unwrap_or_default();
            format!("{}: {}", part("k"), part("v"))
        }),
        "steps" => each("steps", |step| {
            step.at("label").as_str().unwrap_or_default().to_owned()
        }),
        "voice_call" | "cloud_agent" | "page" => text("title").to_owned(),
        "call_request" => text("reason").to_owned(),
        "phone_call" => format!("Call to {}", text("toLabel")),
        "subagent" => match text("name") {
            "" => text("task").to_owned(),
            name => name.to_owned(),
        },
        "child_bot" | "skill_draft" | "connect" | "app_connect" | "mcp_approval" | "chart"
        | "routine_event" => text("name").to_owned(),
        "products" => each("items", |item| {
            item.at("title").as_str().unwrap_or_default().to_owned()
        }),
        "app" => text("server").to_owned(),
        "point_source" => format!("{}: {}", text("app"), text("label")),
        "tool_question" => part(block.at("question"), "source"),
        "feedback_receipt" => text("description").to_owned(),
        "import_setup" if !block.at("undone").is_truthy() => each("items", |item| {
            let name = match item.at("name") {
                Value::Undefined => item.at("title"),
                name => name,
            };
            name.as_str().unwrap_or_default().to_owned()
        }),
        _ => String::new(),
    }
}

/// Each parent's preview, where it is there and can be read. Laying out Markdown can take a while,
/// so it keeps no other call waiting.
pub async fn previews(
    services: &Arc<Services>,
    parents: HashMap<String, Option<Parent>>,
    authors: &HashMap<String, Value>,
) -> Result<HashMap<String, Value>, Error> {
    let parents = parents.into_iter().filter_map(|(id, parent)| {
        let parent = parent?;
        let author = parent.author.as_ref();
        let author = author.and_then(|id| authors.get(id).cloned());
        Some((id, parent, author))
    });
    let parents: Vec<_> = parents.collect();
    if parents.is_empty() {
        return Ok(HashMap::new());
    }
    let services = Arc::clone(services);
    let read = tokio::task::spawn_blocking(move || {
        let previews = parents
            .into_iter()
            .filter_map(|(id, parent, author)| Some((id, parent.preview(&services, author)?)));
        previews.collect()
    });
    let failed = |_| Failure::new("A reply preview could not be read");
    Ok(read.await.map_err(failed)?)
}
