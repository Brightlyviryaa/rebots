//! Signs members in to tool servers. A sign-in that waits for a person is a row of the database, so
//! that any process can finish it. Mirrors `packages/adapters/src/mcp/oauth/mcp-oauth.ts`.

pub mod begin;
pub mod complete;
pub mod store;

use std::sync::atomic::Ordering;
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;
use rakazo_mcp::oauth::material::{Material, Merge};
use rakazo_mcp::oauth::refused;

use super::Server;
use super::address::told;
use super::kept::{Replacing, Sealed, replace, sealed};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

/// How long a person has to sign in.
const WAIT: Duration = Duration::from_secs(10 * 60);
const GONE: &str = "MCP OAuth session is invalid or expired";
/// The field of a waiting sign-in that holds the card it answers.
const CARD: &str = "approvalCard";

fn refuse(message: &str) -> Error {
    told(refused(message))
}

fn gone() -> Error {
    refuse(GONE)
}

/// The oldest sign-in that still counts.
fn oldest() -> Timestamp {
    let wait = i64::try_from(WAIT.as_millis()).unwrap_or(i64::MAX);
    Timestamp(Timestamp::now().0 - wait)
}

/// Drops the sign-ins that nobody finished in time, and answers whether any still wait.
async fn sweep(services: &Services) -> Result<bool, Error> {
    let db = &services.db;
    let db = db.system("expire abandoned MCP sign-ins in every Space");
    let sql = r#"DELETE FROM "mcp_oauth_sessions" WHERE "createdAt" < $1"#;
    db.execute(sql, &[&oldest()]).await?;
    let sql = r#"SELECT 1 FROM "mcp_oauth_sessions" LIMIT 1"#;
    Ok(db.first(sql, &[]).await?.is_some())
}

/// Drops this sign-in in time also where nobody signs in to anything afterwards. One task waits for
/// all of them, and ends by itself.
fn sweep_later(call: &Call) {
    let services = call.services.clone();
    if services.outside.tools.sweeps.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(WAIT).await;
            let sweeps = &services.outside.tools.sweeps;
            // Whoever begins from here on is either seen below or starts another task.
            sweeps.store(false, Ordering::Release);
            let still_wait = sweep(&services).await.unwrap_or(true);
            if !still_wait || sweeps.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    });
}

/// Ends the sign-in to a server, and every one to it that this member did not finish. Answers the
/// server's revision, or nothing where the member uses no such server here.
pub async fn disconnect(call: &Call, id: &str) -> Result<Option<i32>, Error> {
    let actor = &call.actor;
    let sql = r#"DELETE FROM "mcp_oauth_sessions" WHERE "serverId" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
    let params = [&id as _, &actor.space_id as _, &actor.user_id as _];
    call.db.execute(sql, &params).await?;
    let Some(server) = Server::here(&call.db, actor, id).await? else {
        return Ok(None);
    };
    // Also where nothing is kept, whoever is signing in at this moment is stopped.
    let how = Replacing {
        merge: Merge {
            ends_others: true,
            ..Merge::default()
        },
        at: None,
        raises_revision: true,
    };
    let nothing = Material::default();
    let revision = replace(call, &server.id, &nothing, &how, &mut None).await?;
    Ok(Some(revision))
}

/// What is kept for a server.
async fn kept(call: &Call, server: &Server) -> Result<Material, Error> {
    let Some(secret) = &server.secret else {
        return Ok(Material::default());
    };
    Ok(match sealed(&call.db, &call.actor, secret).await? {
        Some(sealed) => sealed.material(call).await,
        None => Material::default(),
    })
}

/// A sign-in on its way, as it is stored.
struct Waiting {
    material: Material,
    card: Option<serde_json::Value>,
}

impl Waiting {
    async fn sealed(mut self, call: &Call, id: &str) -> Result<String, Failure> {
        if let Some(card) = self.card {
            self.material.fields.insert(CARD.into(), card);
        }
        let sealer = &call.services.sealer;
        sealer.seal(&self.material.written(), id).await
    }

    async fn read(call: &Call, id: String, text: String) -> Self {
        let mut material = Sealed { id, text }.material(call).await;
        let card = material.fields.shift_remove(CARD);
        Self { material, card }
    }
}
