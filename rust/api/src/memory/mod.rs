//! What bots and Spaces remember.

pub mod entries;
pub mod prompt;
pub mod providers;
pub mod store;

/// Every bot and Space keeps this document; others can be deleted.
pub const INDEX: &str = "MEMORY.md";
/// Where entries go once their end date passes. It never reaches a prompt.
pub const ARCHIVE: &str = "ARCHIVE.md";

/// Whose memory a document is, in the order a prompt shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// One member's own with a private bot.
    Member,
    Bot,
    /// The Space's, which every bot in it reads.
    User,
}

impl Scope {
    pub fn of(name: &str) -> Self {
        match name {
            "member" => Self::Member,
            "bot" => Self::Bot,
            _ => Self::User,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Bot => "bot",
            Self::User => "user",
        }
    }
}

/// How much a bot's memory may hold. Deployments that name a size get bytes, the rest count
/// characters, so an entry's allowance does not depend on its script. Mirrors
/// `packages/core/src/node/bot-memory-limit.ts`.
#[derive(Clone, Copy, Debug)]
pub struct MemoryBudget {
    pub limit: usize,
    /// How much of one document a prompt shows.
    pub inline: usize,
    bytes: bool,
}

impl MemoryBudget {
    pub fn new(kilobytes: Option<i64>) -> Self {
        let kilobytes = kilobytes.filter(|count| *count >= 1);
        let bytes = kilobytes.and_then(|count| usize::try_from(count).ok()?.checked_mul(1024));
        Self {
            limit: bytes.unwrap_or(16_000),
            inline: bytes.unwrap_or(4_000),
            bytes: bytes.is_some(),
        }
    }

    pub fn measure(&self, text: &str) -> usize {
        if self.bytes {
            text.len()
        } else {
            text.chars().count()
        }
    }

    pub fn unit(&self) -> &'static str {
        if self.bytes { "byte" } else { "character" }
    }
}
