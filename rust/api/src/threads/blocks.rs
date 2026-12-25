//! The blocks a message is made of, as they are stored. Mirrors
//! `packages/db/src/threads/message-blocks.ts` and what `packages/core/src/messages` says of them.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;
use rakazo_db::content::history_text::recorded_speech;
use rakazo_db::content::models::MESSAGE;
use rakazo_db::content::{RowRef, Vault};

use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::{Column, StoredShape};

const BLOCKS: StoredShape<'static> = StoredShape {
    table: "messages",
    name: "blocks",
    shape: "",
};
const SHOWN: Column = Column {
    table: "messages",
    name: "blocks",
    procedure: "threads/messages",
    path: &["messages", "blocks"],
};

pub fn kind(block: &Value) -> Option<&str> {
    block.at("kind").as_str()
}

pub fn is_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

pub fn has(blocks: &[Value], kinds: &[&str]) -> bool {
    let mut found = blocks.iter().filter_map(kind);
    found.any(|kind| kinds.contains(&kind))
}

/// The blocks of a stored message: every entry that names its kind, as it is written. Rows of
/// earlier releases hold kinds and fields the contract refuses, so what acts on a block's fields
/// checks it with `checked` first.
#[derive(Clone, Default)]
pub struct Blocks {
    pub all: Vec<Value>,
    /// Whether nothing was left out. That a block is missing from a row that lost some proves
    /// nothing.
    pub intact: bool,
}

/// A column of a stored message, opened.
pub async fn open(
    vault: &Vault,
    at: &RowRef<'_>,
    column: &'static str,
    value: serde_json::Value,
) -> Result<Value, Error> {
    let opened = vault.open_json(&MESSAGE, at, column, value).await?;
    Ok(opened.into())
}

impl Blocks {
    pub async fn open(
        services: &Services,
        at: &RowRef<'_>,
        value: serde_json::Value,
    ) -> Result<Self, Error> {
        let opened = open(services.db.vault(), at, "blocks", value).await?;
        Ok(Self::of(services, at.id, opened))
    }

    /// Warns once a row of what is left out.
    pub fn of(services: &Services, id: &str, stored: Value) -> Self {
        let (all, dropped) = match stored {
            Value::Array(all) => {
                let count = all.len();
                let kept = all.into_iter().filter(|block| kind(block).is_some());
                let kept: Vec<_> = kept.collect();
                let dropped = count - kept.len();
                (kept, (dropped > 0).then(|| dropped.into()))
            }
            _ => (Vec::new(), Some("all".into())),
        };
        let intact = dropped.is_none();
        if !intact {
            let message =
                "Stored message blocks hold entries that are not blocks; reading the rest";
            BLOCKS.warn(services, id, message, dropped);
        }
        Self { all, intact }
    }

    /// The blocks as this release knows them, unless one of them has another shape.
    pub fn checked(&self, services: &Services) -> Option<Vec<Value>> {
        checked(services, &self.all)
    }
}

pub fn checked(services: &Services, blocks: &[Value]) -> Option<Vec<Value>> {
    let procedure = services.contract.procedure(SHOWN.procedure)?;
    match procedure.part(SHOWN.path, &blocks.to_vec().into())? {
        Value::Array(blocks) => Some(blocks),
        _ => None,
    }
}

/// What woke a bot is its prompt, never shown as a message.
pub fn is_delivery(blocks: &[Value]) -> bool {
    has(blocks, &["delivery"])
}

/// What one bot told another.
pub fn is_peer_receipt(blocks: &[Value]) -> bool {
    has(blocks, &["bot_message_sent", "bot_message_received"])
}

/// Whether the receipt leaves the chat unread.
pub fn marks_unread(blocks: &[Value]) -> bool {
    let of_peers = |block: &&Value| is_peer_receipt(std::slice::from_ref(*block));
    let mut receipts = blocks.iter().filter(of_peers);
    receipts.any(|block| is_true(block.at("markUnread")))
}

pub fn has_shared_files(blocks: &[Value]) -> bool {
    let receipt = blocks
        .iter()
        .find(|block| kind(block) == Some("bot_message_received"));
    receipt.is_some_and(|receipt| {
        is_true(receipt.at("hasSharedFiles")) || has(blocks, &["file", "image"])
    })
}

/// Cards a person has to act on, which show even when the rest of the work does not.
pub const INPUT: [&str; 5] = [
    "ask",
    "computer",
    "mcp_approval",
    "app_connect",
    "tool_question",
];
/// What bots say to each other, apart from their tools and activity.
pub const PEER_REPLY: [&str; 6] = ["text", "file", "image", "chart", "products", "page"];

/// Whether a card asks for something no message may hold.
pub fn asks_secret(block: &Value) -> bool {
    kind(block) == Some("ask")
        && block.at("input").as_str() == Some("secret")
        && !block.at("approvalEffectId").is_truthy()
}

/// Whether a card is a question in the conversation, not a permission or a protected input.
pub fn is_question(block: &Value) -> bool {
    kind(block) == Some("ask")
        && !asks_secret(block)
        && !block.at("approvalEffectId").is_truthy()
        && !block.at("instructionUpdate").is_truthy()
}

/// The block without the frame that marks recorded speech for models.
pub fn without_frame(block: Value) -> Value {
    let speech = (kind(&block) == Some("text"))
        .then(|| recorded_speech(block.at("text").as_str()?))
        .flatten();
    match (speech, block) {
        (Some(speech), Value::Object(mut block)) => {
            block.insert("text", speech);
            block.into()
        }
        (_, block) => block,
    }
}

/// Whether the person may see these blocks: a card that connects an app is only for who asked for
/// it.
pub fn may_read(blocks: &[Value], viewer: &str) -> bool {
    let of_another = |block: &Value| {
        let by = block.at("requestedByUserId");
        kind(block) == Some("app_connect") && by.is_truthy() && by.as_str() != Some(viewer)
    };
    !blocks.iter().any(of_another)
}

/// The emoji an answer is when it is nothing else.
pub fn reaction<'a>(
    role: &str,
    replies: bool,
    blocks: &'a [Value],
    quotes: &Value,
) -> Option<&'a str> {
    let [block] = blocks else {
        return None;
    };
    let quotes = quotes.as_array().is_some_and(|quotes| !quotes.is_empty());
    if role != "user" || !replies || quotes || kind(block) != Some("text") {
        return None;
    }
    block
        .at("text")
        .as_str()
        .filter(|text| REACTIONS.contains(text))
}

/// Mirrors `MESSAGE_REACTIONS` of `packages/contracts/src/threads/reactions.ts`.
const REACTIONS: [&str; 6] = ["👍", "👎", "❤️", "😂", "🎉", "😮"];

/// Whether a message is stored content of the chat a person can pin.
pub fn is_pinnable(id: &str, role: &str, replies: bool, blocks: &[Value]) -> bool {
    let shown = |block: &Value| match kind(block) {
        Some("text") => {
            let text = block.at("text").as_str();
            text.is_some_and(|text| !trim(text).is_empty())
        }
        kind => matches!(kind, Some("image" | "file")),
    };
    !id.starts_with("progress:")
        && !id.starts_with("subagent:")
        && role != "system"
        && !has(blocks, &["channel_message"])
        && reaction(role, replies, blocks, &Value::Undefined).is_none()
        && !is_delivery(blocks)
        && !is_peer_receipt(blocks)
        && blocks.iter().any(shown)
}

/// The items of the product cards, in order.
pub fn products(blocks: &[Value]) -> impl Iterator<Item = &Value> {
    let cards = blocks
        .iter()
        .filter(|block| kind(block) == Some("products"));
    cards.flat_map(|card| card.at("items").as_array().unwrap_or_default())
}

/// An object without the fields that are not there.
pub fn present<const N: usize>(fields: [(&str, Value); N]) -> Object {
    let fields = fields.into_iter();
    fields.filter(|(_, value)| !value.is_undefined()).collect()
}
