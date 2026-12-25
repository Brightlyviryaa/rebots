//! Which columns hold user content, and how a row is bound to its Space and owner. Mirrors
//! `ENCRYPTED_MODELS` of `encryption/content-encryption.ts`, checked against it by
//! `packages/db/src/encryption/rust-content-fixtures.test.ts`.

/// A table whose rows can be resolved to a Space and an owner.
pub struct Source {
    pub table: &'static str,
    /// The column naming the parent a row is bound to. Application code never changes it.
    pub owner: &'static str,
    /// Reads a row's Space and owner by its id.
    pub(crate) context: &'static str,
}

/// Where a row's Space comes from.
#[derive(Clone, Copy)]
pub enum SpaceFrom {
    /// Its own `spaceId`.
    Row,
    /// The row its owner column names.
    Parent(&'static Source),
    /// A fixed scope.
    Scope(&'static str),
}

pub struct Field {
    pub column: &'static str,
    /// For JSON columns, the scalars kept readable beside the sealed copy because queries filter on
    /// them. Everything in a block, these included, is only authoritative inside the sealed copy.
    pub plain_keys: Option<&'static [&'static str]>,
    /// Read only by code that asks for it, and never searched.
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    Prefixes,
    /// Prefixes, and adjacent pairs with a Han character.
    PrefixesAndPairs,
}

pub struct Model {
    pub source: &'static Source,
    pub space: SpaceFrom,
    pub fields: &'static [Field],
    pub search: Option<Search>,
}

/// Provider thread ids are not Rakazo threads, and receipts can outlive their identity, so queued
/// messages have a key of their own.
pub const OUTBOUND_SCOPE: &str = "system:messaging_outbound";

const fn text(column: &'static str) -> Field {
    Field {
        column,
        plain_keys: None,
        hidden: false,
    }
}

const fn hidden(column: &'static str) -> Field {
    Field {
        column,
        plain_keys: None,
        hidden: true,
    }
}

const fn json(column: &'static str, plain_keys: &'static [&'static str]) -> Field {
    Field {
        column,
        plain_keys: Some(plain_keys),
        hidden: false,
    }
}

const fn hidden_json(column: &'static str) -> Field {
    Field {
        column,
        plain_keys: Some(&[]),
        hidden: true,
    }
}

macro_rules! sources {
    ($($name:ident = $table:literal, $owner:literal, $context:expr;)*) => {
        $(pub static $name: Source = Source {
            table: $table,
            owner: $owner,
            context: $context,
        };)*
    };
}

macro_rules! own_space {
    ($table:literal, $owner:literal) => {
        concat!(
            r#"SELECT "spaceId", ""#,
            $owner,
            r#"" FROM "#,
            $table,
            " WHERE id = $1"
        )
    };
}

macro_rules! parent_space {
    ($table:literal, $owner:literal, $parent:literal) => {
        concat!(
            r#"SELECT parent."spaceId", own.""#,
            $owner,
            r#"" FROM "#,
            $table,
            " own JOIN ",
            $parent,
            r#" parent ON parent.id = own.""#,
            $owner,
            r#"" WHERE own.id = $1"#
        )
    };
}

sources! {
    THREADS = "threads", "userId", own_space!("threads", "userId");
    MESSAGES = "messages", "threadId", parent_space!("messages", "threadId", "threads");
    EVENTS = "events", "threadId", own_space!("events", "threadId");
    ROUTINE_ITEMS = "routine_items", "routineId", own_space!("routine_items", "routineId");
    CALENDAR_REQUESTS = "native_calendar_requests", "userId",
        own_space!("native_calendar_requests", "userId");
    MEETING_SESSIONS = "meeting_sessions", "userId", own_space!("meeting_sessions", "userId");
    PHONE_CALLS = "phone_calls", "userId", own_space!("phone_calls", "userId");
    MEMORY_DOCUMENTS = "memory_documents", "userId", own_space!("memory_documents", "userId");
    MEMORY_REVISIONS = "memory_revisions", "documentId",
        parent_space!("memory_revisions", "documentId", "memory_documents");
    MEMBER_MEMORY_DOCUMENTS = "member_memory_documents", "botId",
        own_space!("member_memory_documents", "botId");
    MEMBER_MEMORY_REVISIONS = "member_memory_revisions", "documentId",
        parent_space!("member_memory_revisions", "documentId", "member_memory_documents");
    MEMORY_SUGGESTIONS = "memory_suggestions", "botId", own_space!("memory_suggestions", "botId");
    TASKS = "tasks", "threadId", own_space!("tasks", "threadId");
    // Its owner is made of four columns, so a receipt cannot be sent anywhere else.
    MESSAGING_OUTBOUND = "messaging_outbound", "idempotencyKey",
        r#"SELECT 'system:messaging_outbound', array_to_json(ARRAY["idempotencyKey", "kind", "identityId", "threadId"])::text
        FROM messaging_outbound WHERE id = $1"#;
    PAGE_READER_STATES = "page_reader_states", "userId", own_space!("page_reader_states", "userId");
    EXTERNAL_CONVERSATIONS = "external_conversations", "botId",
        own_space!("external_conversations", "botId");
    EXTERNAL_MESSAGES = "external_messages", "externalConversationId",
        parent_space!("external_messages", "externalConversationId", "external_conversations");
    COLLECTION_RECORDS = "collection_records", "collectionId",
        own_space!("collection_records", "collectionId");
    BOT_EMAIL_MESSAGES = "bot_email_messages", "botId", own_space!("bot_email_messages", "botId");
}

macro_rules! models {
    ($($(#[$doc:meta])* $name:ident = $source:ident, $space:expr, $search:expr, [$($field:expr),* $(,)?];)*) => {
        $($(#[$doc])* pub static $name: Model = Model {
            source: &$source,
            space: $space,
            fields: &[$($field),*],
            search: $search,
        };)*

        /// Every model, in the order TypeScript lists them.
        #[cfg(test)]
        static ALL: &[&Model] = &[$(&$name),*];
    };
}

models! {
    MESSAGE = MESSAGES, SpaceFrom::Parent(&THREADS), Some(Search::PrefixesAndPairs), [
        json("blocks", &["kind", "status", "channelId", "serverId", "artifactId", "peerInline"]),
        hidden("toolHistory"),
        json("replyQuotes", &[]),
    ];
    EVENT = EVENTS, SpaceFrom::Row, None, [
        json("payload", &["messageId", "notice", "state", "updatedAt", "streaming"]),
    ];
    ROUTINE_ITEM = ROUTINE_ITEMS, SpaceFrom::Row, None, [hidden("itemKey")];
    NATIVE_CALENDAR_REQUEST = CALENDAR_REQUESTS, SpaceFrom::Row, None, [
        json("operation", &[]),
        json("result", &[]),
    ];
    MEETING_SESSION = MEETING_SESSIONS, SpaceFrom::Row, None, [
        hidden("meetingUrl"),
        hidden("transcript"),
        hidden("attendees"),
    ];
    /// Who was called, why, what the call agent could say, and everything said.
    PHONE_CALL = PHONE_CALLS, SpaceFrom::Row, None, [
        hidden("toNumber"),
        hidden("toLabel"),
        hidden("goal"),
        hidden("outcome"),
        hidden_json("facts"),
        hidden_json("transcript"),
    ];
    MEMORY_DOCUMENT = MEMORY_DOCUMENTS, SpaceFrom::Row, None, [text("content")];
    MEMORY_REVISION = MEMORY_REVISIONS, SpaceFrom::Parent(&MEMORY_DOCUMENTS), None,
        [text("content")];
    MEMBER_MEMORY_DOCUMENT = MEMBER_MEMORY_DOCUMENTS, SpaceFrom::Row, None, [text("content")];
    MEMBER_MEMORY_REVISION = MEMBER_MEMORY_REVISIONS, SpaceFrom::Parent(&MEMBER_MEMORY_DOCUMENTS),
        None, [text("content")];
    /// Written from a member's private chat, so it is sealed like their private memory.
    MEMORY_SUGGESTION = MEMORY_SUGGESTIONS, SpaceFrom::Row, None, [text("content")];
    /// The compacted summary of older history is derived from messages.
    THREAD = THREADS, SpaceFrom::Row, None, [text("historyCompactionSummary")];
    /// The text that starts a run: often the person's own words.
    TASK = TASKS, SpaceFrom::Row, None, [
        text("prompt"),
        hidden("routineScript"),
        hidden("codeModeActivity"),
    ];
    MESSAGING_OUTBOUND_MESSAGE = MESSAGING_OUTBOUND, SpaceFrom::Scope(OUTBOUND_SCOPE), None,
        [text("body")];
    PAGE_READER_STATE = PAGE_READER_STATES, SpaceFrom::Row, None, [json("values", &[])];
    /// Ambient prompts and the judge's reason can repeat the message text.
    EXTERNAL_MESSAGE = EXTERNAL_MESSAGES, SpaceFrom::Parent(&EXTERNAL_CONVERSATIONS), None, [
        text("content"),
        text("batchContext"),
        text("engagementReason"),
        json("voiceTranscripts", &[]),
    ];
    COLLECTION_RECORD = COLLECTION_RECORDS, SpaceFrom::Row, Some(Search::Prefixes),
        [json("values", &[])];
    /// A bot's inbox. Recipients and file names stay readable; `key` and `messageId` are lookups.
    BOT_EMAIL_MESSAGE = BOT_EMAIL_MESSAGES, SpaceFrom::Row, Some(Search::Prefixes), [
        text("fromAddress"),
        text("fromName"),
        text("subject"),
        text("text"),
    ];
}

impl Model {
    pub(crate) fn field(&self, column: &str) -> Option<&'static Field> {
        self.fields.iter().find(|field| field.column == column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_same_columns_are_encrypted_on_both_sides() {
        let expected: Value =
            serde_json::from_str(include_str!("../../generated/content-models.json")).unwrap();
        let own: Vec<_> = ALL
            .iter()
            .map(|model| {
                let fields: Vec<_> = model
                    .fields
                    .iter()
                    .map(|field| {
                        json!({
                            "column": field.column,
                            "plainKeys": field.plain_keys,
                            "hidden": field.hidden,
                        })
                    })
                    .collect();
                json!({
                    "table": model.source.table,
                    "owner": model.source.owner,
                    "space": match model.space {
                        SpaceFrom::Row => json!({ "column": "spaceId" }),
                        SpaceFrom::Parent(parent) => json!({ "parent": parent.table }),
                        SpaceFrom::Scope(scope) => json!({ "scope": scope }),
                    },
                    "search": match model.search {
                        None => Value::Null,
                        Some(Search::Prefixes) => "prefix".into(),
                        Some(Search::PrefixesAndPairs) => "han-pairs".into(),
                    },
                    "fields": fields,
                })
            })
            .collect();
        assert_eq!(Value::from(own), expected);
    }
}
