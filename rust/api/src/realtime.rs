//! Signals to open apps and the other processes. Mirrors the publishing half of
//! `packages/adapters/src/notifications/realtime.ts` and `space-changes.ts`.

use std::sync::Arc;
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_core::logging::{Level, Logger, inherit};
use rakazo_db::Database;
use rakazo_db::error::Error;
use rakazo_db::outage::Outage;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use serde_json::json;
use tokio_util::task::TaskTracker;
use uuid::Uuid;

use crate::organizations::GUEST;

const CHANNEL: &str = "rakazo_events";
/// Postgres refuses a notification of 8,000 bytes.
const MAX_BYTES: usize = 7_900;
/// How long a signal rides out a database outage. Past that apps catch up when they reconnect.
const RETRY: Duration = Duration::from_secs(15);

fn envelope(topic: &str, payload: &str) -> String {
    // Changes have an id, so a stream that reconnects can say which it saw last.
    let numbered =
        topic.starts_with("space-changes:") || topic.starts_with("organization-changes:");
    if numbered {
        json!({ "topic": topic, "payload": payload, "id": Uuid::new_v4().to_string() }).to_string()
    } else {
        json!({ "topic": topic, "payload": payload }).to_string()
    }
}

#[derive(Clone)]
pub struct Signals {
    pub db: Database,
    pub outage: Arc<Outage>,
    pub log: Logger,
    pub tasks: TaskTracker,
}

impl Signals {
    async fn publish(&self, topic: &str, payload: &str) -> Result<(), Error> {
        let envelope = envelope(topic, payload);
        if envelope.len() > MAX_BYTES {
            let reason = "Realtime signal exceeds the PostgreSQL NOTIFY payload limit";
            return Err(Error::Mismatch(reason.into()));
        }
        let system = self.db.system("signal a change to open apps");
        system
            .execute("SELECT pg_notify($1, $2)", &[&CHANNEL, &envelope])
            .await?;
        Ok(())
    }

    /// Tells a Space's open apps to read `kind` again, once the change is committed. It works on
    /// after the request that made the change is answered.
    pub fn space_changed(&self, space_id: &str, kind: &'static str) {
        let signals = self.clone();
        let topic = format!("space-changes:{space_id}");
        self.tasks
            .spawn(inherit(async move { signals.tell(&topic, kind).await }));
    }

    async fn tell(&self, topic: &str, kind: &'static str) {
        let source = format!("{kind} signal");
        let publish = || self.publish(topic, kind);
        if let Err(error) = self.outage.wait_out(&source, RETRY, publish).await {
            self.unheard("space change signal not published", error);
        }
    }

    fn unheard(&self, message: &str, error: Error) {
        let failure = Failure::from(error);
        self.log.emit(Level::Warn, message, Some(&failure), &[]);
    }

    /// Tells the open apps of a chat how far its events go now.
    pub fn thread_changed(&self, thread_id: &str, seq: i32) {
        let signals = self.clone();
        let topic = format!("thread:{thread_id}");
        self.tasks.spawn(inherit(async move {
            let payload = json!({ "cursor": seq }).to_string();
            let publish = async {
                signals
                    .publish(&topic, &payload)
                    .await
                    .map_err(Failure::from)
            };
            signals
                .log
                .best_effort("publish thread change", publish)
                .await;
        }));
    }

    /// Has a person's open apps look again at who is calling them.
    pub fn calls_changed(&self, user_id: &str) {
        let signals = self.clone();
        let topic = format!("incoming-calls:{user_id}");
        self.tasks.spawn(inherit(async move {
            // They look again by themselves too.
            let _ = signals.publish(&topic, "").await;
        }));
    }

    /// Shows an alert in a person's open apps.
    pub async fn alert(&self, user_id: &str, alert: &serde_json::Value) -> Result<(), Error> {
        let topic = format!("chat-alerts:{user_id}");
        self.publish(&topic, &alert.to_string()).await
    }

    /// Has a worker start a run that is due. Without one that listens, the run waits until a worker
    /// looks for what it missed.
    pub fn run_ready(&self, run_id: &str) {
        let signals = self.clone();
        let run_id = run_id.to_owned();
        self.tasks.spawn(inherit(async move {
            if let Err(error) = signals.publish("runs:ready", &run_id).await {
                let failure = Failure::from(error);
                let message = "run handoff notification";
                signals.log.emit(Level::Error, message, Some(&failure), &[]);
            }
        }));
    }

    /// Tells everyone in these Spaces, and these people, to read their Spaces and chats again.
    pub fn roster_changed(&self, spaces: &[impl AsRef<str>], users: &[&str]) {
        let spaces = spaces
            .iter()
            .map(|space| format!("roster-space:{}", space.as_ref()));
        let users = users.iter().map(|user| format!("roster-user:{user}"));
        for topic in spaces.chain(users) {
            let signals = self.clone();
            self.tasks.spawn(inherit(async move {
                let publish = || signals.publish(&topic, "");
                let source = "roster signal";
                if let Err(error) = signals.outage.wait_out(source, RETRY, publish).await {
                    signals.unheard("roster signal not published", error);
                }
            }));
        }
    }

    /// Tells each full member of an organization that its members or settings changed.
    pub fn organization_changed(&self, organization_id: &str) {
        self.members_changed(organization_id, None);
    }

    /// The same, and tells who was removed from it.
    pub fn organization_left(&self, organization_id: &str, user_id: &str) {
        self.members_changed(organization_id, Some(user_id.to_owned()));
    }

    fn members_changed(&self, organization_id: &str, also: Option<String>) {
        let signals = self.clone();
        let organization_id = organization_id.to_owned();
        self.tasks.spawn(inherit(async move {
            let system = signals.db.system("signal an organization's members");
            let publish = async || {
                let sql = r#"SELECT "userId" FROM "member" WHERE "organizationId" = $1 AND "role" <> $2
                    UNION SELECT $3::text WHERE $3::text IS NOT NULL"#;
                let params: [&dyn Param; 3] = [&organization_id, &GUEST, &also];
                for row in system.rows(sql, &params).await? {
                    let topic = format!("organization-changes:{}", row.try_get::<_, &str>(0)?);
                    signals.publish(&topic, "").await?;
                }
                Ok(())
            };
            let source = "organization signal";
            if let Err(error) = signals.outage.wait_out(source, RETRY, publish).await {
                signals.unheard("organization signal not published", error);
            }
        }));
    }

    /// Tells every Space of an organization that what it shares changed.
    pub fn organization_capabilities_changed(&self, organization_id: &str) {
        self.spaces_changed(organization_id, "capabilities");
    }

    /// Tells every Space of an organization that the apps it connected changed.
    pub fn organization_connections_changed(&self, organization_id: &str) {
        self.spaces_changed(organization_id, "integrations");
    }

    fn spaces_changed(&self, organization_id: &str, kind: &'static str) {
        let signals = self.clone();
        let organization_id = organization_id.to_owned();
        self.tasks.spawn(inherit(async move {
            let reason = "notify Spaces whose shared capabilities changed";
            let system = signals.db.system(reason);
            let spaces = async || {
                let sql =
                    r#"SELECT "id" FROM "spaces" WHERE "organizationId" = $1 AND "deletingAt" IS NULL"#;
                let rows = system.rows(sql, &[&organization_id]).await?;
                let spaces = rows.iter().map(|row| Ok(row.try_get(0)?));
                spaces.collect::<Result<Vec<String>, Error>>()
            };
            let source = "organization capability signal";
            let found = signals.outage.wait_out(source, RETRY, spaces).await;
            let found = found.map_err(Failure::from);
            let label = "publish organization capability changes";
            let spaces = signals.log.best_effort(label, async { found }).await;
            for space in spaces.unwrap_or_default() {
                signals.space_changed(&space, kind);
            }
        }));
    }

    /// Tells these people's open apps that a page they can open changed.
    pub fn page_changed_for(&self, users: impl IntoIterator<Item = String>) {
        for user in users {
            self.space_changed(&format!("pages:{user}"), "pages");
        }
    }

    /// Tells everyone who may open a page now: its owner, the people it was shared with and, when
    /// its Space was too, that Space.
    pub fn page_changed(&self, page_id: &str) {
        let signals = self.clone();
        let page_id = page_id.to_owned();
        self.tasks.spawn(inherit(async move {
            let system = signals.db.system("find recipients of a page change");
            let readers = async || {
                let sql = r#"SELECT "userId" FROM "pages" WHERE "id" = $1
                    UNION SELECT access."userId" FROM "page_grants" AS access
                        JOIN "pages" AS page ON page."id" = access."pageId"
                        JOIN "user" AS person ON person."id" = access."userId"
                        WHERE page."id" = $1 AND page."visibility" = 'people'
                            AND person."deactivatedAt" IS NULL AND person."emailVerified"
                    UNION SELECT member."userId" FROM "space_members" AS member
                        JOIN "pages" AS page ON page."spaceId" = member."spaceId"
                        WHERE page."id" = $1 AND page."visibility" = 'people' AND page."spaceAccess" <> ''"#;
                let rows = system.rows(sql, &[&page_id]).await?;
                let users = rows.iter().map(|row| Ok(row.try_get(0)?));
                users.collect::<Result<Vec<String>, Error>>()
            };
            let found = signals.outage.wait_out("page signal", RETRY, readers).await;
            let found = found.map_err(Failure::from);
            let label = "signal page reviewers";
            if let Some(users) = signals.log.best_effort(label, async { found }).await {
                signals.page_changed_for(users);
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_carry_an_id() {
        let change: serde_json::Value =
            serde_json::from_str(&envelope("space-changes:s", "pins")).unwrap();
        assert_eq!(change["payload"], "pins");
        assert_eq!(change["id"].as_str().unwrap().len(), 36);
        assert_eq!(
            envelope("thread:t", ""),
            r#"{"topic":"thread:t","payload":""}"#
        );
    }
}
