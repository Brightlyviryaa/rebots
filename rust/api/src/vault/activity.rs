//! Where bots used an item. Mirrors `vault-activity.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{HELD, Scope, not_found};
use crate::rpc::error::Error;

const MOST: usize = 20;

struct Use {
    row: Row,
    at: Timestamp,
    /// The bot, the run and the chat.
    by: [Option<String>; 3],
    /// It names the item, which only the record in an organization that may know it does.
    full: bool,
}

impl Use {
    fn read(row: Row) -> Result<Self, Error> {
        Ok(Self {
            at: row.try_get(0)?,
            by: [row.try_get(1)?, row.try_get(2)?, row.try_get(3)?],
            full: row.try_get(4)?,
            row,
        })
    }

    fn moment(&self) -> (String, [Option<String>; 3]) {
        (self.at.iso(), self.by.clone())
    }
}

/// The newest uses. A guest's use of an account item is recorded twice at one time, without the
/// item's name in the Space's organization and in full in their own, so each record without a name is
/// dropped for one full record of the same moment. One without such a twin is a use of its own.
fn distinct(uses: Vec<Use>) -> Vec<Use> {
    let mut twins: HashMap<_, usize> = HashMap::new();
    for used in uses.iter().filter(|used| used.full) {
        *twins.entry(used.moment()).or_default() += 1;
    }
    let kept = uses.into_iter().filter(|used| {
        let twin = twins.get_mut(&used.moment()).filter(|left| **left > 0);
        match twin {
            Some(left) if !used.full => {
                *left -= 1;
                false
            }
            _ => true,
        }
    });
    kept.take(MOST).collect()
}

pub async fn list(scope: &Scope<'_>, name: &str) -> Result<Vec<Value>, Error> {
    let call = scope.call;
    let vault = scope.vault(&call.db).await?;
    let sql = format!(r#"SELECT "id" FROM "vault_credentials" WHERE {HELD} AND "name" = $3"#);
    let params: [&dyn Param; 3] = [&vault.user_id, &vault.space_id, &name];
    let row = call.db.first(&sql, &params).await?;
    let id: String = row.ok_or_else(not_found)?.try_get(0)?;
    // Uses are in the audit logs of organizations the owner may not read, so they are found by the
    // item's id only now that the item is known to be theirs.
    let system = call
        .services
        .db
        .system("read a vault item's uses for its owner");
    let sql = r#"SELECT "createdAt", "actorId", "runId", "threadId", "targetLabel" IS NOT NULL, coalesce("actorLabel", ''),
            CASE WHEN jsonb_typeof("metadata"->'site') = 'string' THEN "metadata"->>'site' END
        FROM "audit_events" WHERE "targetType" = 'vault_credential' AND "targetId" = $1 AND "action" = 'credential.used'
        ORDER BY "createdAt" DESC, "id" DESC LIMIT 40"#;
    let uses = system.rows(sql, &[&id]).await?.into_iter().map(Use::read);
    let uses = distinct(uses.collect::<Result<_, _>>()?);
    let threads: Vec<String> = uses.iter().filter_map(|used| used.by[2].clone()).collect();
    // Only the owner's own chats are named.
    let sql = r#"SELECT thread."id", coalesce(chat."name", bot."name") FROM "threads" AS thread
        LEFT JOIN "bots" AS bot ON bot."id" = thread."botId"
        LEFT JOIN "chat_groups" AS chat ON chat."id" = thread."groupId"
        WHERE thread."id" = ANY($1) AND thread."userId" = $2"#;
    let mut chats: HashMap<String, String> = HashMap::new();
    for row in system.rows(sql, &[&threads, &call.actor.user_id]).await? {
        if let Some(title) = row.try_get(1)? {
            chats.insert(row.try_get(0)?, title);
        }
    }
    let shown = uses.iter().map(|used| {
        let title = used.by[2].as_ref().and_then(|thread| chats.get(thread));
        let chat =
            title.map(|title| -> Object { [("title", title.as_str())].into_iter().collect() });
        let used: Object = [
            ("at", Value::from(used.at.iso())),
            ("botName", used.row.try_get::<_, String>(5)?.into()),
            ("site", used.row.try_get::<_, Option<String>>(6)?.into()),
            ("chat", chat.into()),
        ]
        .into_iter()
        .collect();
        Ok(used.into())
    });
    shown.collect()
}
