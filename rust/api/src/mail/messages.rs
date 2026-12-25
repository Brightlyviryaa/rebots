//! Emails as they are stored: sealed, with their files named beside them.

use rakazo_contract::value::Value;
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::BOT_EMAIL_MESSAGE;
use rakazo_db::value::Timestamp;

use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};

const FILES: StoredShape<'_> = StoredShape {
    table: "bot_email_messages",
    name: "attachments",
    shape: "email/attachments",
};

/// The columns of `m` that [`Message::read`] reads.
pub const COLUMNS: &str = r#"m."id", m."botId", coalesce(m."threadId", m."id"), m."sent", m."verified", m."readAt",
    m."archivedAt", m."receivedAt", m."attachments", m."fromAddress", m."fromName", m."subject", m."text",
    m."messageId", m."references", m."to", m."cc",
    ARRAY(SELECT "labelId" FROM "bot_email_message_labels" WHERE "messageId" = m."id")"#;

/// A stored email whose content was not opened yet.
pub struct Message {
    pub row: Row,
    pub id: String,
    pub mailbox: String,
    pub thread: String,
    pub sent: bool,
    pub read_at: Option<Timestamp>,
    pub archived_at: Option<Timestamp>,
    pub received_at: Timestamp,
    pub labels: Vec<String>,
}

/// What of an email is sealed.
#[derive(Clone, Copy)]
pub enum Part {
    Address,
    Name,
    Subject,
    Text,
}

impl Message {
    pub fn read(row: Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            mailbox: row.try_get(1)?,
            thread: row.try_get(2)?,
            sent: row.try_get(3)?,
            read_at: row.try_get(5)?,
            archived_at: row.try_get(6)?,
            received_at: row.try_get(7)?,
            labels: row.try_get(17)?,
            row,
        })
    }

    pub async fn open(&self, call: &Call, part: Part) -> Result<String, Error> {
        let (index, column) = match part {
            Part::Address => (9, "fromAddress"),
            Part::Name => (10, "fromName"),
            Part::Subject => (11, "subject"),
            Part::Text => (12, "text"),
        };
        let at = RowRef {
            id: &self.id,
            owner: &self.mailbox,
            space_id: Some(&call.actor.space_id),
        };
        let vault = call.services.db.vault();
        let stored = self.row.try_get(index)?;
        Ok(vault
            .open_text(&BOT_EMAIL_MESSAGE, &at, column, stored)
            .await?)
    }

    /// The email's files, or none, with a warning, when the row holds something else.
    pub fn files(&self, call: &Call) -> Result<Vec<Value>, Error> {
        let stored: serde_json::Value = self.row.try_get(8)?;
        let files = FILES.read(&call.services, &stored.into());
        if files.is_none() {
            FILES.warn(&call.services, &self.id, MISMATCH, None);
        }
        Ok(match files {
            Some(Value::Array(files)) => files,
            _ => Vec::new(),
        })
    }
}
