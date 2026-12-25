//! The line under a chat's name: the text of the newest message its reader would see.

use std::collections::{HashMap, HashSet};

use rakazo_core::markdown::plain_text;
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::MESSAGE;
use rakazo_db::query::{Queries, Scoped};
use rakazo_db::value::Timestamp;
use serde_json::Value;

use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::StoredShape;

/// Messages read at once: enough to pass a short exchange between bots.
const WINDOW: i32 = 16;
const PAGES: usize = 5;
const BLOCKS: StoredShape<'static> = StoredShape {
    table: "messages",
    name: "blocks",
    shape: "",
};

fn kind(block: &Value) -> Option<&str> {
    block.get("kind")?.as_str()
}

/// The stored blocks, opened.
pub async fn open(
    services: &Services,
    id: &str,
    thread: &str,
    space: Option<&str>,
    blocks: Value,
) -> Result<Value, Error> {
    let at = RowRef {
        id,
        owner: thread,
        space_id: space,
    };
    let vault = services.db.vault();
    Ok(vault.open_json(&MESSAGE, &at, "blocks", blocks).await?)
}

/// The entries that name their kind. The rest are dropped, with one warning a row.
fn entries(services: &Services, id: &str, blocks: Value) -> Vec<Value> {
    let (kept, dropped) = match blocks {
        Value::Array(blocks) => {
            let all = blocks.len();
            let kept = blocks.into_iter().filter(|block| kind(block).is_some());
            let kept: Vec<_> = kept.collect();
            let dropped = all - kept.len();
            (kept, (dropped > 0).then(|| dropped.into()))
        }
        _ => (Vec::new(), Some("all".into())),
    };
    if dropped.is_some() {
        let message = "Stored message blocks hold entries that are not blocks; reading the rest";
        BLOCKS.warn(services, id, message, dropped);
    }
    kept
}

/// The first text of a message. What woke a bot is its prompt, never shown as a message.
pub fn text(blocks: &[Value]) -> String {
    if blocks.iter().any(|block| kind(block) == Some("delivery")) {
        return String::new();
    }
    let mut texts = blocks
        .iter()
        .filter_map(|block| block.get("text")?.as_str());
    texts.next().map(plain_text).unwrap_or_default()
}

struct Message {
    id: String,
    seq: i32,
    run: Option<String>,
    replies: bool,
    /// Only what each names as its kind, until the message is `loaded`.
    blocks: Vec<Value>,
    loaded: bool,
}

impl Message {
    fn has(&self, kinds: &[&str]) -> bool {
        let mut found = self.blocks.iter().filter_map(kind);
        found.any(|kind| kinds.contains(&kind))
    }

    /// Whether another bot hands this bot new work here. The run's reply goes back to that bot;
    /// anything else wakes the bot to speak to its person.
    fn starts_peer_work(&self) -> bool {
        let new = |block: &Value| {
            let intent = block.get("intent");
            kind(block) == Some("bot_message_received")
                && intent
                    .is_none_or(|intent| matches!(intent.as_str(), Some("request" | "question")))
        };
        !self.replies && self.blocks.iter().any(new)
    }
}

type Chats = Vec<(String, Vec<Message>)>;

/// The newest page of messages of each chat, before a message when one is given. Kinds decide what
/// most messages show, so only those whose fields matter are opened.
async fn outlines(
    services: &Services,
    db: &Scoped,
    space: Option<&str>,
    pages: &[(String, i32)],
) -> Result<(Chats, HashMap<String, Timestamp>), Error> {
    let mut chats: Chats = Vec::new();
    let mut newest = HashMap::new();
    if pages.is_empty() {
        return Ok((chats, newest));
    }
    let sql = r#"SELECT m."id", m."threadId", m."seq", m."runId", m."replyToMessageId" <> '', m."createdAt",
            jsonb_path_query_array(m."blocks", '$[*].kind'),
            CASE WHEN m."blocks" @> '[{"kind":"bot_message_received"}]'
                OR m."blocks" @> '[{"kind":"text","peerInline":true}]' THEN m."blocks" END
        FROM unnest($1::text[], $2::int[]) AS t("id", "before")
        CROSS JOIN LATERAL (
            SELECT * FROM "messages" WHERE "threadId" = t."id" AND "seq" < t."before"
            ORDER BY "seq" DESC LIMIT $3
        ) AS m
        ORDER BY m."threadId", m."seq" DESC"#;
    let (threads, before): (Vec<_>, Vec<_>) = pages.iter().cloned().unzip();
    for row in db.rows(sql, &[&threads, &before, &WINDOW]).await? {
        let (id, thread): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let blocks: Option<Value> = row.try_get(7)?;
        let loaded = blocks.is_some();
        let blocks = match (blocks, row.try_get(6)?) {
            (Some(blocks), _) => {
                let blocks = open(services, &id, &thread, space, blocks).await?;
                entries(services, &id, blocks)
            }
            (None, Value::Array(kinds)) => {
                let named = kinds.into_iter();
                named
                    .map(|kind| serde_json::json!({ "kind": kind }))
                    .collect()
            }
            _ => Vec::new(),
        };
        let message = Message {
            id,
            seq: row.try_get(2)?,
            run: row.try_get(3)?,
            replies: row.try_get::<_, Option<bool>>(4)?.unwrap_or_default(),
            blocks,
            loaded,
        };
        match chats.last_mut().filter(|(last, _)| *last == thread) {
            Some((_, messages)) => messages.push(message),
            None => {
                newest.insert(thread.clone(), row.try_get(5)?);
                chats.push((thread, vec![message]));
            }
        }
    }
    Ok((chats, newest))
}

/// Which runs another bot started, and which work in the background.
#[derive(Default)]
struct Triggers {
    checked: HashSet<String>,
    peer: HashSet<String>,
    background: HashSet<String>,
}

impl Triggers {
    async fn check(&mut self, db: &Scoped, chats: &Chats) -> Result<(), Error> {
        let runs = chats.iter().flat_map(|(_, messages)| messages);
        let runs = runs.filter_map(|message| message.run.clone());
        let new = runs.filter(|run| self.checked.insert(run.clone()));
        let new: Vec<String> = new.collect();
        if new.is_empty() {
            return Ok(());
        }
        let sql = r#"SELECT "id", "trigger" = 'tickets' FROM "runs"
            WHERE "id" = ANY($1) AND "trigger" IN ('bot_message', 'tickets')"#;
        for row in db.rows(sql, &[&new]).await? {
            let background: bool = row.try_get(1)?;
            let kind = if background {
                &mut self.background
            } else {
                &mut self.peer
            };
            kind.insert(row.try_get(0)?);
        }
        Ok(())
    }

    /// The messages a person sees, without what bots say to each other. Mirrors
    /// `userVisibleMessages` in `packages/core/src/messages/message-visibility.ts` as the previews
    /// call it.
    fn visible(&self, messages: &[Message]) -> Vec<usize> {
        let mut woken: HashMap<&str, bool> = HashMap::new();
        for message in messages {
            if let Some(run) = &message.run
                && message.has(&["bot_message_received"])
            {
                woken.entry(run).or_insert(!message.starts_peer_work());
            }
        }
        let seen = |message: &Message| {
            if message.has(&["delivery"]) {
                return false;
            }
            let run = message.run.as_deref();
            if run.is_some_and(|run| self.background.contains(run)) {
                return message.has(&[
                    "ask",
                    "computer",
                    "mcp_approval",
                    "app_connect",
                    "tool_question",
                ]);
            }
            if message.has(&["bot_message_sent", "bot_message_received"]) {
                return false;
            }
            let woken = run.and_then(|run| woken.get(run));
            if woken.is_none() && !run.is_some_and(|run| self.peer.contains(run)) {
                return true;
            }
            let inline = |block: &Value| {
                kind(block) == Some("text")
                    && block.get("peerInline").and_then(Value::as_bool) == Some(true)
            };
            // What a bot says about work it gave away is its own reply to its person.
            let reply = ["text", "file", "image", "chart", "products", "page", "app"];
            message.has(&["ask"])
                || message.blocks.iter().any(inline)
                || woken == Some(&true) && message.has(&reply)
        };
        let seen = messages.iter().enumerate().filter(|(_, one)| seen(one));
        seen.map(|(index, _)| index).collect()
    }
}

pub struct Previews {
    /// By chat, where a message has text.
    pub texts: HashMap<String, String>,
    /// When each chat's newest message was added.
    pub newest: HashMap<String, Timestamp>,
}

/// The preview of each bot's chat, read page by page. Only messages a preview may come from are
/// opened.
pub async fn of_bots(
    services: &Services,
    db: &Scoped,
    space: Option<&str>,
    threads: Vec<String>,
) -> Result<Previews, Error> {
    let first: Vec<_> = threads.into_iter().map(|id| (id, i32::MAX)).collect();
    let (mut chats, newest) = outlines(services, db, space, &first).await?;
    let mut triggers = Triggers::default();
    let mut texts: HashMap<String, String> = HashMap::new();
    for page in 1.. {
        if chats.is_empty() {
            break;
        }
        triggers.check(db, &chats).await?;
        let mut scanning: Vec<_> = chats
            .iter()
            .map(|(_, messages)| triggers.visible(messages))
            .enumerate()
            .collect();
        let mut exhausted = Vec::new();
        // Usually the first message that may be shown has text. When it does not, the rest of the
        // page is opened at once.
        for round in 0.. {
            let mut closed = Vec::new();
            let mut unread = Vec::new();
            for (chat, visible) in scanning {
                let Some((thread, messages)) = chats.get(chat) else {
                    continue;
                };
                let shown = visible
                    .iter()
                    .filter_map(|at| Some((*at, messages.get(*at)?)));
                let mut waiting = Vec::new();
                let mut found = None;
                for (at, message) in shown {
                    if !message.loaded {
                        waiting.push((chat, at));
                        if round == 0 {
                            break;
                        }
                    } else if waiting.is_empty() {
                        found = Some(text(&message.blocks)).filter(|text| !text.is_empty());
                        if found.is_some() {
                            break;
                        }
                    }
                }
                if let Some(text) = found {
                    texts.insert(thread.clone(), text);
                } else if waiting.is_empty() {
                    exhausted.push(chat);
                } else {
                    closed.append(&mut waiting);
                    unread.push((chat, visible));
                }
            }
            if closed.is_empty() {
                break;
            }
            load(services, db, space, &mut chats, &closed).await?;
            scanning = unread;
        }
        if page == PAGES {
            break;
        }
        let older = exhausted.iter().filter_map(|chat| {
            let (thread, messages) = chats.get(*chat)?;
            Some((thread.clone(), messages.last()?.seq))
        });
        let older: Vec<_> = older.collect();
        (chats, _) = outlines(services, db, space, &older).await?;
    }
    Ok(Previews { texts, newest })
}

/// Opens messages, each named by its chat's place and its own. One deleted meanwhile has nothing
/// to show.
async fn load(
    services: &Services,
    db: &Scoped,
    space: Option<&str>,
    chats: &mut Chats,
    closed: &[(usize, usize)],
) -> Result<(), Error> {
    let message = |(chat, at): &(usize, usize)| chats.get(*chat)?.1.get(*at);
    let ids = closed.iter().filter_map(message).map(|one| one.id.clone());
    let ids: Vec<String> = ids.collect();
    let sql = r#"SELECT "id", "threadId", "blocks" FROM "messages" WHERE "id" = ANY($1)"#;
    let mut opened: HashMap<String, Vec<Value>> = HashMap::new();
    for row in db.rows(sql, &[&ids]).await? {
        let (id, thread): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let blocks = open(services, &id, &thread, space, row.try_get(2)?).await?;
        let blocks = entries(services, &id, blocks);
        opened.insert(id, blocks);
    }
    for (chat, at) in closed {
        let messages = chats.get_mut(*chat).map(|(_, messages)| messages);
        if let Some(message) = messages.and_then(|messages| messages.get_mut(*at)) {
            message.blocks = opened.remove(&message.id).unwrap_or_default();
            message.loaded = true;
        }
    }
    Ok(())
}

/// The newest message a list query read beside its chat: its id and its blocks.
pub async fn of_row(
    services: &Services,
    row: &Row,
    at: usize,
    thread: &str,
    space: &str,
) -> Result<String, Error> {
    let Some(id) = row.try_get::<_, Option<String>>(at)? else {
        return Ok(String::new());
    };
    let blocks = row.try_get(at + 1)?;
    let blocks = open(services, &id, thread, Some(space), blocks).await?;
    Ok(blocks
        .as_array()
        .map(|blocks| text(blocks))
        .unwrap_or_default())
}

/// The text of each chat's newest message, past the empty one that ends a call, and when the chat
/// last moved.
pub async fn newest(
    services: &Services,
    db: &Scoped,
    threads: &[String],
) -> Result<HashMap<String, (String, Timestamp)>, Error> {
    let sql = r#"SELECT m."id", m."blocks", thread."id", thread."spaceId",
            (SELECT "createdAt" FROM "messages" WHERE "threadId" = thread."id" ORDER BY "seq" DESC LIMIT 1)
        FROM "threads" AS thread CROSS JOIN LATERAL (
            SELECT "id", "blocks" FROM "messages"
            WHERE "threadId" = thread."id" AND NOT "blocks" @> '[{"kind":"voice_call"}]'
            ORDER BY "seq" DESC LIMIT 1
        ) AS m WHERE thread."id" = ANY($1)"#;
    let mut newest = HashMap::new();
    for row in db.rows(sql, &[&threads]).await? {
        let thread: String = row.try_get(2)?;
        let text = of_row(services, &row, 0, &thread, row.try_get(3)?).await?;
        newest.insert(thread, (text, row.try_get(4)?));
    }
    Ok(newest)
}
