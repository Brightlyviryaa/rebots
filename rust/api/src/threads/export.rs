//! A whole chat as a Markdown file. Mirrors `apps/api/src/threads/chat-export.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::compact;
use rakazo_core::failure::Failure;
use rakazo_core::js::{is_space, json_text, prefix, trim, trim_end};
use rakazo_db::content::history_text::{message_text, product_text};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use regress::Regex;
use unicode_normalization::UnicodeNormalization;

use super::blocks::{
    asks_secret, checked, is_delivery, is_peer_receipt, is_question, kind, may_read, without_frame,
};
use super::messages::{COLUMNS, Message, Reader, authors, visible};
use super::target::{Chat, Target};
use crate::rpc::Services;
use crate::rpc::error::Error;

const PAGE: i64 = 500;
/// What a longer chat would hold in memory. It is refused before it is read.
const MESSAGES_MAX: i64 = 20_000;
/// How much stored text is opened at once.
const BATCH_BYTES: i64 = 1024 * 1024;
/// The largest answer. Mirrors `MAX_RPC_RESPONSE_BYTES`.
const BYTES_MAX: usize = 16 * 1024 * 1024;

fn too_long() -> Error {
    ClientError::new(
        Kind::UnprocessableContent,
        "This chat is too long to export",
    )
    .with_code("chat_too_long")
    .into()
}

pub async fn export(
    db: &impl Queries,
    reader: &Reader<'_>,
    target: &Target,
) -> Result<Value, Error> {
    let sql = r#"SELECT count(*) FROM "messages" WHERE "threadId" = $1"#;
    let count = db.first(sql, &[&reader.thread]).await?;
    if count.map_or(Ok(0), |row| row.try_get::<_, i64>(0))? > MESSAGES_MAX {
        return Err(too_long());
    }
    let title = target.name();
    let own = matches!(target.chat, Chat::Bot(_)).then(|| title.to_owned());
    let mut names: HashMap<String, Option<String>> = HashMap::new();
    let mut batches: Vec<Vec<String>> = Vec::new();
    let mut left = BYTES_MAX;
    let mut before = i32::MAX;
    loop {
        let sql = r#"SELECT "seq", octet_length("blocks"::text)::int8 FROM "messages"
            WHERE "threadId" = $1 AND "seq" < $2 ORDER BY "seq" DESC LIMIT $3"#;
        let rows = db.rows(sql, &[&reader.thread, &before, &PAGE]).await?;
        let page = rows
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
        let page: Vec<(i32, i64)> = page.collect::<Result<_, Error>>()?;
        for places in portions(&page) {
            let messages = read(db, reader, &places).await?;
            let unknown = messages.iter().filter_map(|message| message.bot.as_ref());
            let unknown = unknown.filter(|bot| !bot.is_empty() && !names.contains_key(*bot));
            let unknown: HashSet<&String> = unknown.collect();
            let unknown: Vec<String> = unknown.into_iter().cloned().collect();
            if !unknown.is_empty() {
                let sql =
                    r#"SELECT "id", "name" FROM "bots" WHERE "spaceId" = $1 AND "id" = ANY($2)"#;
                let known = db.rows(sql, &[&reader.space, &unknown]).await?;
                names.extend(unknown.into_iter().map(|id| (id, None)));
                for row in &known {
                    names.insert(row.try_get(0)?, row.try_get(1)?);
                }
            }
            let people = messages.iter().filter_map(|one| one.author.as_deref());
            let people = authors(db, people).await?;
            let named = messages.into_iter().map(|message| {
                let name = match message.role.as_str() {
                    "user" => {
                        let person = message.author.as_ref().and_then(|id| people.get(id));
                        person.and_then(|person| Some(person.at("name").as_str()?.to_owned()))
                    }
                    _ => {
                        let bot = message.bot.as_ref().and_then(|id| names.get(id).cloned());
                        bot.flatten().or_else(|| own.clone())
                    }
                };
                (name, message)
            });
            let named: Vec<_> = named.collect();
            let services = Arc::clone(reader.services);
            let written = tokio::task::spawn_blocking(move || {
                let sections = named.iter();
                let sections =
                    sections.filter_map(|(name, message)| section(&services, name, message));
                let sections: Vec<String> = sections.collect();
                let bytes = sections
                    .iter()
                    .map(|section| json_text(section).len())
                    .sum();
                (sections, bytes)
            });
            let failed = |_| Failure::new("A chat could not be written as Markdown");
            let (sections, bytes): (_, usize) = written.await.map_err(failed)?;
            left = left.checked_sub(bytes).ok_or_else(too_long)?;
            batches.push(sections);
        }
        match page.last() {
            Some((last, _)) if page.len() as i64 >= PAGE => before = *last,
            _ => break,
        }
    }
    let mut markdown = format!("# {}", one_line(title));
    for section in batches.into_iter().rev().flatten() {
        markdown.push_str("\n\n");
        markdown.push_str(&section);
    }
    markdown.push('\n');
    let name = file_name(title);
    // As the answer carries it: escapes make the text longer.
    let framed = r#"{"json":{"fileName":,"markdown":}}"#.len();
    if framed + json_text(&name).len() + json_text(&markdown).len() > BYTES_MAX {
        return Err(too_long());
    }
    let file: Object = [("fileName", name), ("markdown", markdown)]
        .into_iter()
        .collect();
    Ok(file.into())
}

/// The places of a page, in parts that are opened together. A large message is a part of its own.
fn portions(page: &[(i32, i64)]) -> Vec<Vec<i32>> {
    let mut portions: Vec<Vec<i32>> = Vec::new();
    let mut bytes = 0;
    for (place, size) in page {
        bytes += size;
        match portions.last_mut().filter(|_| bytes <= BATCH_BYTES) {
            Some(portion) => portion.push(*place),
            None => {
                portions.push(vec![*place]);
                bytes = *size;
            }
        }
    }
    portions
}

async fn read(
    db: &impl Queries,
    reader: &Reader<'_>,
    places: &[i32],
) -> Result<Vec<Message>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m WHERE m."threadId" = $1 AND m."seq" = ANY($2)
        ORDER BY m."seq""#
    );
    let params: [&dyn Param; 2] = [&reader.thread, &places];
    let messages = Message::all(db, reader, &sql, &params).await?;
    let mut messages = visible(db, messages).await?;
    messages.retain(|message| may_read(&message.blocks.all, reader.viewer));
    Ok(messages)
}

/// `ada-chat.md`: the chat's name in any script, or `chat.md` when it has no letters or digits.
fn file_name(name: &str) -> String {
    static WORDS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::with_flags(r"[\p{L}\p{M}\p{N}]+", "u").ok());
    let name = name.nfkc().collect::<String>().to_lowercase();
    let words = WORDS.iter().flat_map(|words| words.find_iter(&name));
    let words = words.filter_map(|word| name.get(word.range()));
    let words = words.collect::<Vec<_>>().join("-");
    match prefix(&words, 80).trim_end_matches('-') {
        "" => "chat.md".to_owned(),
        words => format!("{words}-chat.md"),
    }
}

fn one_line(text: &str) -> String {
    let words = text.split(is_space).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

/// A message's sender, its time and what its blocks show, then its files.
fn section(services: &Services, name: &Option<String>, message: &Message) -> Option<String> {
    let blocks = &message.blocks.all;
    if is_delivery(blocks) || is_peer_receipt(blocks) {
        return None;
    }
    let written = blocks.iter().map(|block| written(services, block));
    let written: Vec<_> = written.filter(|text| !text.is_empty()).collect();
    let files = blocks
        .iter()
        .filter(|block| matches!(kind(block), Some("file" | "image")));
    let files = files.map(|file| match file.at("name").as_str() {
        Some(name) => format!("- {name}"),
        None => "- undefined".to_owned(),
    });
    let files: Vec<_> = files.collect();
    if written.is_empty() && files.is_empty() {
        return None;
    }
    let time = message.created.iso();
    let time = prefix(&time, 16).replacen('T', " ", 1);
    let head = format!(
        "**{}** · {time} UTC",
        one_line(name.as_deref().unwrap_or("—"))
    );
    let parts = [head, written.join("\n\n"), files.join("\n")];
    let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    Some(parts.join("\n\n"))
}

/// What a block adds. One of an older shape or a kind this release does not know keeps only its
/// text.
fn written(services: &Services, stored: &Value) -> String {
    let stored = without_frame(stored.clone());
    let known = checked(services, std::slice::from_ref(&stored)).and_then(|mut all| all.pop());
    let parts = match known {
        Some(block) => parts(&block),
        None => vec![said(&stored)],
    };
    let parts = parts.iter().map(|part| {
        // The first line keeps its indentation, which can be Markdown.
        let text = part.trim_start_matches(is_space);
        let space = part.len() - text.len();
        let start = part.get(..space).and_then(|space| space.rfind('\n'));
        trim_end(
            part.get(start.map_or(0, |line| line + 1)..)
                .unwrap_or_default(),
        )
    });
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    parts.join("\n\n")
}

fn said(block: &Value) -> String {
    message_text(&serde_json::Value::Array(vec![block.clone().into()]))
}

fn mark(status: &str) -> &'static str {
    match status {
        "connected" | "saved" | "finished" | "accepted" => "✓",
        "declined" | "dismissed" | "missed" | "failed" | "cancelled" | "expired" | "archived"
        | "deleted" => "✕",
        _ => "",
    }
}

fn titled(glyph: &str, title: &str, status: &str) -> String {
    let titled = format!("{glyph} **{}** {}", one_line(title), mark(status));
    trim_end(&titled).to_owned()
}

/// An option as a task, ticked when it is the one that was chosen.
fn option(letter: &str, label: &str, chosen: bool) -> String {
    let tick = if chosen { "x" } else { " " };
    format!("- [{tick}] {letter}. {}", one_line(label))
}

/// The block as the chat shows it: words the chat itself holds, with marks for how things went.
/// Tools, progress and live views stay out.
fn parts(block: &Value) -> Vec<String> {
    let text = |name: &str| block.at(name).as_str().unwrap_or_default();
    let flat = |name: &str| one_line(text(name));
    let status = mark(text("status"));
    match kind(block).unwrap_or_default() {
        "text"
        | "channel_message"
        | "bot_message_sent"
        | "bot_message_received"
        | "handoff"
        | "subagent" => vec![said(block)],
        "ask" => ask(block),
        // A choice that was put away leaves the chat.
        "choice" if text("answerId") != "_dismissed" => {
            let options = block.at("options").as_array().unwrap_or_default().iter();
            let options = options.map(|choice| {
                let part = |name| choice.at(name).as_str().unwrap_or_default();
                let chosen = block.at("answerId").as_str() == Some(part("id"));
                option(part("letter"), part("label"), chosen)
            });
            let options = options.collect::<Vec<_>>().join("\n");
            vec![
                text("question").to_owned(),
                text("subtitle").to_owned(),
                options,
            ]
        }
        "tool_question" => {
            let part = |name| one_line(block.at("question").at(name).as_str().unwrap_or_default());
            vec![format!(
                "**{}** {} {status}",
                part("source"),
                part("message")
            )]
        }
        "card" => {
            let lines = block.at("lines").as_array().unwrap_or_default().iter();
            let lines = lines.map(|line| {
                let part = |name| one_line(line.at(name).as_str().unwrap_or_default());
                format!("✓ **{}** → {}", part("k"), part("v"))
            });
            vec![lines.collect::<Vec<_>>().join("\n")]
        }
        "products" => {
            let lines = product_text(&block.clone().into()).into_iter();
            let lines = lines.map(|line| format!("- {line}"));
            vec![lines.collect::<Vec<_>>().join("\n")]
        }
        "point_source" => {
            let title = format!("{}: {}", text("app"), text("label"));
            vec![titled("↖", &title, "")]
        }
        "page" => vec![titled("📄", text("title"), "")],
        "chart" => vec![titled("📊", text("name"), "")],
        "skill_draft" => {
            let title = titled("📋", text("name"), text("status"));
            vec![title, text("goal").to_owned()]
        }
        "routine_event" => {
            let change = match text("change") {
                "created" => "+",
                "updated" => "✎",
                "enabled" => "▶",
                "disabled" => "⏸",
                "deleted" => "✕",
                _ => "■",
            };
            vec![format!("{} {change}", titled("↻", text("name"), ""))]
        }
        "call_request" => {
            let answered = text("status") == "answered";
            let opening = if answered { text("opening") } else { "" };
            vec![
                format!("📞 {} {status}", flat("reason")),
                opening.to_owned(),
            ]
        }
        "voice_call" => {
            let seconds = block.at("durationSeconds").as_number();
            let call = seconds.map(|seconds| format!("📞 {}", compact(seconds * 1000.0)));
            call.into_iter().collect()
        }
        "phone_call" => {
            let call = format!("📞 {}: {}", flat("toLabel"), flat("goal"));
            vec![call, text("outcome").to_owned()]
        }
        "mcp_approval" | "app_connect" | "connect" => {
            vec![titled("🔌", text("name"), text("status"))]
        }
        "child_bot" => vec![format!("@{} {status}", flat("name"))],
        "cloud_agent" => {
            let link = block.at("prUrl").as_str().unwrap_or(text("url"));
            vec![titled("💻", text("title"), text("status")), link.to_owned()]
        }
        "feedback_receipt" => vec![format!("✓ {}", text("description"))],
        "meta" => vec![format!("_{}_", flat("text"))],
        _ => Vec::new(),
    }
}

/// The option an answer names, by its id or its label.
fn chosen<'a>(answer: &str, actions: &[&'a Value]) -> Option<&'a Value> {
    let answer = trim(answer);
    let part = |action: &'a Value, name| action.at(name).as_str().unwrap_or_default();
    if answer.is_empty() {
        return None;
    }
    let mut named = actions.iter().copied();
    let by_id = named.find(|action| part(action, "id") == answer);
    by_id.or_else(|| {
        let answer = answer.to_lowercase();
        let mut labelled = actions.iter().copied();
        labelled.find(|action| trim(part(action, "label")).to_lowercase() == answer)
    })
}

fn ask(block: &Value) -> Vec<String> {
    let text = block.at("text").as_str().unwrap_or_default();
    let closed = block.at("dismissed").is_truthy() || block.at("expired").is_truthy();
    let answered = block.at("status").as_str() == Some("answered");
    // The card shows only what it asks for. What was given never gets here.
    if asks_secret(block) {
        let mark = match (closed, answered) {
            (true, _) => " ✕",
            (_, true) => " ✓",
            _ => "",
        };
        return vec![format!("🔒 {}{mark}", one_line(text))];
    }
    let answer = block.at("answer").as_str().unwrap_or_default();
    let answer = if answered && !closed { answer } else { "" };
    let actions = block.at("actions").as_array().unwrap_or_default().iter();
    let id = |action: &Value| action.at("id").as_str().map(str::to_owned);
    // Bringing over another assistant's memory is no answer.
    let actions = actions.filter(|action| id(action).as_deref() != Some("agent-import"));
    let actions: Vec<&Value> = actions.collect();
    let chosen = chosen(answer, &actions);
    let text = match closed {
        true => format!("~~{}~~", one_line(text)),
        false => text.to_owned(),
    };
    let label = |action: &Value| action.at("label").as_str().unwrap_or_default().to_owned();
    if is_question(block) {
        let selected = block.at("selectedIds").as_array();
        // What was typed as a message of its own is in the file already.
        let apart = block.at("answerMessageId").is_truthy();
        let reply = match selected {
            Some(_) => block.at("otherAnswer").as_str().unwrap_or_default(),
            None if chosen.is_none() && !apart => answer,
            None => "",
        };
        let typed = !answer.is_empty() && !reply.is_empty();
        let typed = typed.then(|| format!("> {}", one_line(reply)));
        let options = actions
            .iter()
            .zip(u32::from('A')..)
            .map(|(action, letter)| {
                let own = action.at("id").as_str();
                let ticked = match selected {
                    Some(selected) => selected.iter().any(|id| id.as_str() == own),
                    None => chosen.is_some_and(|chosen| chosen.at("id").as_str() == own),
                };
                let letter = char::from_u32(letter).unwrap_or_default().to_string();
                option(&letter, &label(action), ticked)
            });
        let options = options.collect::<Vec<_>>().join("\n");
        return vec![text, options, typed.unwrap_or_default()];
    }
    let decision = chosen.map(|action| {
        let denied = id(action).as_deref() == Some("deny");
        let mark = if denied { "✕" } else { "✓" };
        format!("{mark} {}", one_line(&label(action)))
    });
    vec![text, decision.unwrap_or_default()]
}
