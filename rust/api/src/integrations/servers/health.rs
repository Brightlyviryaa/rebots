//! What the last try to reach a tool server showed. Mirrors
//! `packages/adapters/src/mcp/mcp-server-health.ts`.

use rakazo_contract::value::Value;
use rakazo_core::js::prefix;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{Server, own_server};
use crate::auth::session::Actor;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// A server that lists its tools may still refuse to run them, so this stays until one runs.
pub const TOOL_REFUSED: &str = "The server rejected the connection credentials.";
/// How long a message is kept.
const LONGEST: usize = 2_000;

/// What one try showed.
#[derive(Clone)]
pub struct Seen {
    pub status: &'static str,
    pub message: Option<String>,
    pub count: Option<i32>,
    /// Nothing where nobody asked the server.
    pub at: Option<Timestamp>,
    /// The tools as members choose which of them run without asking.
    pub tools: Option<Vec<Value>>,
}

impl Seen {
    pub fn unknown(message: Option<&str>, at: Option<Timestamp>) -> Self {
        Self {
            status: "unknown",
            message: message.map(str::to_owned),
            count: None,
            at,
            tools: None,
        }
    }

    pub fn failed(message: impl Into<String>, at: Option<Timestamp>) -> Self {
        Self {
            status: "error",
            message: Some(message.into()),
            count: None,
            at,
            tools: None,
        }
    }

    fn message(&self) -> Option<&str> {
        let message = self.message.as_deref();
        let message = message.filter(|text| self.status != "ok" && !text.is_empty());
        message.map(|message| prefix(message, LONGEST))
    }

    /// Keeps it for a server that still has this revision, unless a later try was kept. Says
    /// whether it was. `managed` asks that the member can still change the server, on their own or
    /// for this organization.
    pub async fn write(
        &self,
        db: &impl Queries,
        actor: &Actor,
        (server, revision): (&str, i32),
        managed: Option<Option<&str>>,
    ) -> Result<bool, Error> {
        let sql = format!(
            r#"UPDATE "mcp_servers" AS item SET "healthStatus" = $5, "healthMessage" = $6, "healthToolCount" = $7,
                    "healthCheckedAt" = $8, "updatedAt" = $8
                WHERE item."id" = $3 AND item."revision" = $4
                    AND (NOT $9 OR item."healthCheckedAt" IS NULL OR item."healthCheckedAt" <= $8)
                    AND ($5 <> 'ok' OR item."healthMessage" IS NULL OR item."healthMessage" <> $10)
                    AND ($11 OR item."organizationId" = $12 OR {})"#,
            own_server("item")
        );
        let at = self.at.unwrap_or_else(Timestamp::now);
        let has_time = self.at.is_some();
        let message = self.message();
        let (is_anyones, organization) = (managed.is_none(), managed.flatten());
        let params: [&dyn Param; 12] = [
            &actor.space_id,
            &actor.user_id,
            &server,
            &revision,
            &self.status,
            &message,
            &self.count,
            &at,
            &has_time,
            &TOOL_REFUSED,
            &is_anyones,
            &organization,
        ];
        Ok(db.execute(&sql, &params).await? > 0)
    }

    /// The same where nothing depends on it.
    pub async fn record(&self, call: &Call, server: &str, revision: i32) -> bool {
        let written = self.write(&call.db, &call.actor, (server, revision), None);
        match written.await {
            Ok(written) => written,
            Err(error) => {
                let failure = error.into_failure();
                let id = [("mcp.server.id", server.into())];
                let log = &call.services.log;
                log.error("mcp server health write failed", &failure, &id);
                false
            }
        }
    }
}

impl Server {
    /// Whether a tool was refused since the server last ran one.
    pub fn refused_a_tool(&self) -> bool {
        self.health.message.as_deref() == Some(TOOL_REFUSED)
    }

    /// Shows what a try showed, or what is kept by now where a later one was kept.
    pub async fn shows(&mut self, call: &Call, seen: &Seen) {
        if seen.record(call, &self.id, self.revision).await {
            self.health = super::Health {
                status: seen.status.to_owned(),
                message: seen.message().map(str::to_owned),
                tools: None,
                checked: seen.at,
            };
            return;
        }
        let read = async {
            let sql = r#"SELECT "healthStatus", "healthMessage", "healthToolCount", "healthCheckedAt" FROM "mcp_servers"
                WHERE "id" = $1 AND "revision" = $2"#;
            let params: [&dyn Param; 2] = [&self.id, &self.revision];
            let row = call.db.first(sql, &params).await?;
            let read = row.map(|row| super::Health::read(&row, 0)).transpose()?;
            Ok::<_, Error>(read)
        };
        let label = "read current MCP health after a missed update";
        let read = async { read.await.map_err(Error::into_failure) };
        let now = call.services.log.best_effort(label, read).await;
        if let Some(now) = now.flatten() {
            self.health = now;
        }
    }
}
