//! The computers bots work on. Mirrors `packages/db/src/computers/computers.ts`.

pub mod assign;
mod retire;
pub mod status;

use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

pub use self::retire::{Of, retire};
use crate::rpc::error::Error;

/// A stored computer.
pub struct Computer {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub scope: String,
    /// Who it was made for.
    pub user: String,
    /// The private bot whose chats with one member it serves.
    pub member_bot: Option<String>,
    pub control_holder: String,
    pub control_bot: Option<String>,
    pub control_user: Option<String>,
    pub control_lease: Option<String>,
    pub home_revision: String,
    pub home_revision_at: Option<Timestamp>,
    pub home_storage_revision: Option<String>,
    pub home_inventory: serde_json::Value,
    pub home_save_limit: serde_json::Value,
    pub screen_generation: i32,
    pub provider_ref: Option<String>,
    pub maintenance: Option<String>,
    /// Bytes used and free when the disk was last measured.
    pub disk: Option<(i64, i64)>,
    /// How full the disk was when its warning was hidden.
    pub disk_dismissed: Option<i32>,
}

const COLUMNS: &str = r#"computer."id", computer."kind", computer."state", computer."scope", computer."userId",
    computer."memberBotId", computer."controlHolder", computer."controlBotId", computer."controlUserId",
    computer."controlLeaseId", computer."homeRevision", computer."homeRevisionAt",
    computer."homeStorageRevision", computer."homeInventory", computer."homeSaveLimit",
    computer."screenGeneration", computer."providerRef", computer."maintenanceId",
    computer."diskUsedBytes", computer."diskFreeBytes", computer."diskDismissedPercent""#;

impl Computer {
    /// The one a bot shares with everyone who uses it.
    pub async fn of_bot(db: &impl Queries, bot: &str) -> Result<Option<Self>, Error> {
        let from = r#""bots" AS bot JOIN "computers" AS computer ON computer."id" = bot."computerId"
            WHERE bot."id" = $1"#;
        Self::find(db, from, bot).await
    }

    /// The one a private bot works on for this member.
    pub async fn of_member(
        db: &impl Queries,
        bot: &str,
        member: &str,
    ) -> Result<Option<Self>, Error> {
        let from = r#""computers" AS computer WHERE computer."scopeKey" = $1"#;
        Self::find(db, from, &format!("member:{bot}:{member}")).await
    }

    async fn find(db: &impl Queries, from: &str, key: &str) -> Result<Option<Self>, Error> {
        let sql = format!("SELECT {COLUMNS} FROM {from}");
        let Some(row) = db.first(&sql, &[&key]).await? else {
            return Ok(None);
        };
        let json = |at: usize| row.try_get::<_, Option<serde_json::Value>>(at);
        let (used, free): (Option<i64>, Option<i64>) = (row.try_get(18)?, row.try_get(19)?);
        Ok(Some(Self {
            id: row.try_get(0)?,
            kind: row.try_get(1)?,
            state: row.try_get(2)?,
            scope: row.try_get(3)?,
            user: row.try_get(4)?,
            member_bot: row.try_get(5)?,
            control_holder: row.try_get(6)?,
            control_bot: row.try_get(7)?,
            control_user: row.try_get(8)?,
            control_lease: row.try_get(9)?,
            home_revision: row.try_get(10)?,
            home_revision_at: row.try_get(11)?,
            home_storage_revision: row.try_get(12)?,
            home_inventory: json(13)?.unwrap_or_default(),
            home_save_limit: json(14)?.unwrap_or_default(),
            screen_generation: row.try_get(15)?,
            provider_ref: row.try_get(16)?,
            maintenance: row.try_get(17)?,
            disk: used.zip(free),
            disk_dismissed: row.try_get(20)?,
        }))
    }

    /// Whether the person holds control of it. A Space's members share its computers, never that.
    pub fn held_by(&self, user: &str) -> bool {
        let holder = self.control_user.as_deref().filter(|user| !user.is_empty());
        let holder = holder.unwrap_or(&self.user);
        holder.is_empty() || holder == user
    }
}
