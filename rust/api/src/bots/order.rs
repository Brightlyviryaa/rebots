//! The order of a Space's bots. Mirrors `reorderBots` in `packages/db/src/bots/bot-repository.ts`.

use std::collections::HashSet;

use rakazo_core::client_error::Kind;
use rakazo_db::query::{Isolation, Options, Queries, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::{refused, visible};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::is_owner;

/// Puts the bots the member sees in this order, which must name each of them.
pub async fn save(call: &Call, ids: &[String], expected: Option<&[String]>) -> Result<(), Error> {
    let actor = &call.actor;
    let sql = format!(
        r#"SELECT bot."id", bot."position" FROM "bots" AS bot
        WHERE bot."spaceId" = $1 AND bot."archivedAt" IS NULL AND ($3 OR {})
        ORDER BY bot."pinned" DESC, bot."position", bot."createdAt""#,
        visible("bot", "$2")
    );
    retry_conflicts(async || {
        let options = Options {
            isolation: Isolation::Serializable,
            ..Options::default()
        };
        let tx = call.db.begin(options).await?;
        let owner = is_owner(&tx, &actor.space_id, &actor.user_id).await?;
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &owner];
        let (mut bots, mut slots) = (Vec::new(), Vec::new());
        for row in tx.rows(&sql, &params).await? {
            bots.push(row.try_get::<_, String>(0)?);
            slots.push(row.try_get::<_, i32>(1)?);
        }
        if expected.is_some_and(|expected| expected != bots) {
            let message = "The bot order changed. Refresh and try again.";
            return Err(refused(Kind::Conflict, message));
        }
        let known: HashSet<&String> = bots.iter().collect();
        if ids.len() != bots.len() || ids.iter().any(|id| !known.contains(id)) {
            return Err(Error::Missing);
        }
        // The places these bots had, so that ones the member does not see stay where they are.
        slots.sort_unstable();
        if slots.iter().collect::<HashSet<_>>().len() != slots.len() {
            slots = (0..).take(ids.len()).collect();
        }
        let now = Timestamp::now();
        for (id, slot) in ids.iter().zip(&slots) {
            let sql = r#"UPDATE "bots" SET "position" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
            tx.execute(sql, &[id, slot, &now]).await?;
        }
        Ok::<_, Error>(tx.commit().await?)
    })
    .await
}
