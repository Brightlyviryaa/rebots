//! What a person who leaves made for everyone, and who has it from then on.

use std::collections::HashMap;

use rakazo_core::js::{prefix, trim};
use rakazo_core::names::shown_name;
use rakazo_db::query::Queries;
use rakazo_db::value::{Name, Param};
use serde_json::json;
use uuid::Uuid;

use super::{Leaving, Peer};
use crate::computers::{self, Of};
use crate::organizations::{Role, admin_required, role};
use crate::rpc::error::Error;

/// Where a routine that watches an app looked for it, once its accounts are gone. Mirrors
/// `TRANSFERRED_WATCH_ROUTE` in `packages/contracts/src/routines/routine-watch.ts`.
const NO_ROUTE: &str = "transferred";

impl Leaving<'_> {
    /// Gives the Space of a person who owned it to whoever was there first and stays in the
    /// organization, or else to the manager who took them out. Answers its new owner.
    pub(super) async fn hand_over(&self, peers: &[Peer], by: &str) -> Result<String, Error> {
        let Self {
            tx, space, user, ..
        } = *self;
        if let Some(next) = peers.iter().find(|peer| !peer.guest) {
            let sql = r#"UPDATE "space_members" SET "role" = 'owner' WHERE "id" = $1"#;
            tx.execute(sql, &[&next.id]).await?;
            return Ok(next.user.clone());
        }
        // Held, so that their role either changes after this or is seen here.
        let sql = r#"SELECT "role" FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 FOR SHARE"#;
        let manager = tx.first(sql, &[&self.organization, &by]).await?;
        let manages = match manager {
            Some(row) => role(row.try_get(0)?) != Role::Member,
            None => false,
        };
        if !manages {
            return Err(admin_required().into());
        }
        // Named after them, which tells it from the manager's own Spaces.
        let sql = r#"SELECT "name" FROM "user" WHERE "id" = $1"#;
        if let Some(row) = tx.first(sql, &[&user]).await? {
            let name = trim(prefix(shown_name(row.try_get(0)?, "")?, 60)).to_owned();
            let sql = r#"UPDATE "spaces" SET "name" = $2 WHERE "id" = $1"#;
            if !name.is_empty() {
                tx.execute(sql, &[&space, &Name(&name)]).await?;
            }
        }
        let sql = r#"INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
            VALUES ($1, $2, $3, $4, 'owner', $5) ON CONFLICT ("spaceId", "userId") DO UPDATE SET "role" = 'owner'"#;
        let id = Uuid::new_v4().to_string();
        let params: [&dyn Param; 5] = [&id, &space, &self.organization, &by, &self.now];
        tx.execute(sql, &params).await?;
        Ok(by.to_owned())
    }

    /// Everything they made for the others becomes the owner's.
    pub(super) async fn hand_on(&self, owner: &str) -> Result<(), Error> {
        let Self {
            tx,
            space,
            user,
            now,
            ..
        } = *self;
        self.move_sections(owner).await?;
        let given: [&dyn Param; 4] = [&space, &user, &owner, &now];
        let sql = r#"UPDATE "bots" SET "userId" = $3, "updatedAt" = $4 WHERE "spaceId" = $1 AND "userId" = $2"#;
        tx.execute(sql, &given).await?;
        // Their own chats with private bots stay theirs, where nobody reads them.
        let sql = r#"UPDATE "threads" SET "userId" = $3
            WHERE "spaceId" = $1 AND "userId" = $2 AND "memberUserId" IS NULL"#;
        tx.execute(sql, &[&space, &user, &owner]).await?;
        let sql = r#"UPDATE "chat_groups" SET "userId" = $3, "updatedAt" = $4 WHERE "spaceId" = $1 AND "userId" = $2"#;
        tx.execute(sql, &given).await?;
        self.hand_on_computers(owner).await?;
        let sql = r#"UPDATE "routines" SET "active" = false, "nextRunAt" = NULL, "resumeOnRestore" = false, "updatedAt" = $3
            WHERE "spaceId" = $1 AND "memberUserId" = $2"#;
        tx.execute(sql, &[&space, &user, &now]).await?;
        // Paused, because the owner did not ask for them to run with the owner's accounts.
        let sql = r#"UPDATE "routines" SET "userId" = $3, "active" = false, "nextRunAt" = NULL,
                "watch" = CASE WHEN "watch"->>'kind' = 'tool' THEN ("watch" - 'installId' - 'installName') || $5
                    ELSE "watch" END,
                "watchState" = NULL, "accountFailures" = 0, "resumeOnRestore" = false, "updatedAt" = $4
            WHERE "spaceId" = $1 AND "userId" = $2 AND "memberUserId" IS NULL"#;
        let route = json!({ "routeKey": NO_ROUTE });
        let params: [&dyn Param; 5] = [&space, &user, &owner, &now, &route];
        tx.execute(sql, &params).await?;
        Ok(())
    }

    /// Their sections come after the owner's. One that the owner has by the same name takes in what
    /// theirs held.
    async fn move_sections(&self, owner: &str) -> Result<(), Error> {
        let Self {
            tx,
            space,
            user,
            now,
            ..
        } = *self;
        let sql = r#"SELECT "id", "name", "position", "userId" = $2 FROM "bot_sections"
            WHERE "spaceId" = $1 AND "userId" IN ($2, $3) ORDER BY "position", "createdAt""#;
        let rows = tx.rows(sql, &[&space, &user, &owner]).await?;
        let (mut kept, mut moving, mut last) = (HashMap::new(), Vec::new(), -1);
        for row in &rows {
            let (id, name): (&str, &str) = (row.try_get(0)?, row.try_get(1)?);
            if row.try_get(3)? {
                moving.push((id, name));
            } else {
                kept.insert(name, id);
                last = last.max(row.try_get(2)?);
            }
        }
        for (id, name) in moving {
            let Some(into) = kept.get(name) else {
                last += 1;
                let sql = r#"UPDATE "bot_sections" SET "userId" = $2, "position" = $3, "updatedAt" = $4 WHERE "id" = $1"#;
                let params: [&dyn Param; 4] = [&id, &owner, &last, &now];
                tx.execute(sql, &params).await?;
                continue;
            };
            for table in ["bots", "chat_groups"] {
                let sql = format!(
                    r#"UPDATE "{table}" SET "sectionId" = $2, "updatedAt" = $3 WHERE "sectionId" = $1"#
                );
                tx.execute(&sql, &[&id, into, &now]).await?;
            }
            let sql = r#"DELETE FROM "bot_sections" WHERE "id" = $1"#;
            tx.execute(sql, &[&id]).await?;
        }
        Ok(())
    }

    async fn hand_on_computers(&self, owner: &str) -> Result<(), Error> {
        let Self {
            tx,
            space,
            user,
            now,
            ..
        } = *self;
        // Ending their control of a screen takes the computer behind it. One from before the holder
        // was kept is held by whom the computer is for.
        let sql = r#"SELECT 1 FROM "computers" WHERE "spaceId" = $1 AND "controlHolder" = 'user'
            AND coalesce("controlUserId", "userId") = $2 LIMIT 1"#;
        if tx.first(sql, &[&space, &user]).await?.is_some() {
            return Err(Error::Elsewhere);
        }
        // Those of their own chats go to nobody.
        computers::retire(tx, Of::Member(space, user)).await?;
        let sql = r#"UPDATE "computers" SET "userId" = $3, "updatedAt" = $4
            WHERE "spaceId" = $1 AND "userId" = $2 AND "scope" <> 'member'"#;
        let given: [&dyn Param; 4] = [&space, &user, &owner, &now];
        tx.execute(sql, &given).await?;
        // A Team Computer is found by its person: the one of the Space's owner is the Space's, which
        // the next owner finds from now on. Any other is found by nobody, and its files stay.
        let key = |of: &str| format!("team:{space}:{of}");
        let sql = r#"UPDATE "computers" AS computer SET "updatedAt" = $4, "scopeKey" = CASE WHEN $3 AND NOT EXISTS
                (SELECT 1 FROM "computers" AS known WHERE known."scopeKey" = $2) THEN $2
                ELSE 'transferred:' || computer."id" END
            WHERE computer."scopeKey" = $1"#;
        let params: [&dyn Param; 4] = [&key(user), &key(owner), &self.owned, &now];
        tx.execute(sql, &params).await?;
        Ok(())
    }
}
