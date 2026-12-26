//! The accounts with which members write to bots from chat apps. They belong to the account and
//! are linked to bots in any of its Spaces. Mirrors the parts of
//! `packages/db/src/messaging/messaging.ts` and `apps/api/src/routes/messaging.ts` on them.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::random;
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::value::{Param, Timestamp};
use rakazo_db::{Row, row_id};

use crate::bots::visible;
use crate::organizations;
use crate::routes::availability::not_found;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// No letters that look alike: the code is typed on a phone.
const LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";
const LASTS: i64 = 10 * 60_000;

/// Every use names the caller's own identities or bots, or a bot they are connected to.
pub fn across(call: &Call) -> Scoped {
    let reason = "the account's chat identities and agent connections across Spaces";
    call.services.db.system(reason)
}

/// Bots a person may write to from a chat app: their own, and the private ones of their Spaces,
/// where they reach their own chat.
pub fn linkable(user: &str) -> String {
    let visible = visible("bot", user);
    format!(
        r#"(bot."archivedAt" IS NULL
            AND EXISTS (SELECT 1 FROM "space_members" AS place
                WHERE place."spaceId" = bot."spaceId" AND place."userId" = {user})
            AND (bot."userId" = {user} OR (bot."conversationMode" = 'private'
                AND ({visible} OR EXISTS (SELECT 1 FROM "space_members" AS place
                    WHERE place."spaceId" = bot."spaceId" AND place."userId" = {user} AND place."role" LIKE '%owner%')))))"#
    )
}

pub struct Identity {
    id: String,
    pub provider: String,
    address: String,
    display_name: Option<String>,
    pub bot_id: String,
    /// Nothing where the member may not see the bot any more.
    bot_name: Option<String>,
    /// The Space of the workspace it came from.
    workspace_space: Option<String>,
}

/// `$1` is the member.
fn columns() -> String {
    let visible = visible("bot", "$1");
    format!(
        r#"identity."id", identity."provider", identity."address", identity."displayName", identity."botId",
        (SELECT bot."name" FROM "bots" AS bot WHERE bot."id" = identity."botId" AND bot."spaceId" = identity."spaceId"
            AND ({visible} OR EXISTS (SELECT 1 FROM "space_members" AS place
                WHERE place."spaceId" = bot."spaceId" AND place."userId" = $1 AND place."role" LIKE '%owner%'))),
        CASE WHEN identity."installationId" IS NOT NULL THEN identity."spaceId" END"#
    )
}

impl Identity {
    fn of(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            provider: row.try_get(1)?,
            address: row.try_get(2)?,
            display_name: row.try_get(3)?,
            bot_id: row.try_get(4)?,
            bot_name: row.try_get(5)?,
            workspace_space: row.try_get(6)?,
        })
    }

    pub fn shown(&self) -> Object {
        let mut shown = Object::from_iter([
            ("id", Value::from(self.id.as_str())),
            ("provider", self.provider.as_str().into()),
            ("address", self.address.as_str().into()),
            ("botId", self.bot_id.as_str().into()),
            (
                "botName",
                self.bot_name.as_deref().unwrap_or_default().into(),
            ),
        ]);
        let name = self.display_name.as_deref();
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            shown.insert("displayName", name);
        }
        if let Some(space) = &self.workspace_space {
            shown.insert("workspaceSpaceId", space.as_str());
        }
        shown
    }
}

/// The member's own, the first linked first.
pub async fn list(call: &Call) -> Result<Vec<Identity>, Error> {
    let sql = format!(
        r#"SELECT {} FROM "messaging_identities" AS identity WHERE identity."userId" = $1 ORDER BY identity."createdAt""#,
        columns()
    );
    let rows = across(call).rows(&sql, &[&call.actor.user_id]).await?;
    rows.iter().map(Identity::of).collect()
}

pub struct Bot {
    pub id: String,
    pub name: String,
    pub space: String,
    pub space_name: String,
    pub is_own: bool,
}

pub async fn linkable_bots(call: &Call) -> Result<Vec<Bot>, Error> {
    let sql = format!(
        r#"SELECT bot."id", bot."name", bot."spaceId", home."name", bot."userId" = $1 FROM "bots" AS bot
            JOIN "spaces" AS home ON home."id" = bot."spaceId" WHERE {} ORDER BY bot."name", bot."id""#,
        linkable("$1")
    );
    let mut bots = Vec::new();
    for row in across(call).rows(&sql, &[&call.actor.user_id]).await? {
        bots.push(Bot {
            id: row.try_get(0)?,
            name: row.try_get(1)?,
            space: row.try_get(2)?,
            space_name: row.try_get(3)?,
            is_own: row.try_get(4)?,
        });
    }
    Ok(bots)
}

/// A code that the member sends to the bot from a chat app, which takes the place of the last one.
async fn issue(call: &Call, space: &str, bot: &str) -> Result<(String, Timestamp), Error> {
    let user = &call.actor.user_id;
    let code = random::text(LETTERS, 8)?;
    let until = Timestamp(Timestamp::now().0 + LASTS);
    let tx = call.db.begin(Options::default()).await?;
    organizations::lock(&tx, &format!("messaging-link-code:{user}")).await?;
    let sql = r#"DELETE FROM "messaging_link_codes" WHERE "userId" = $1"#;
    tx.execute(sql, &[user]).await?;
    let sql = r#"INSERT INTO "messaging_link_codes" ("id", "code", "userId", "spaceId", "botId", "expiresAt")
        VALUES ($1, $2, $3, $4, $5, $6)"#;
    let id = row_id::create()?;
    let params: [&dyn Param; 6] = [&id, &code, user, &space, &bot, &until];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    Ok((code, until))
}

pub async fn start_link(call: &Call, bot: &str) -> Result<Value, Error> {
    let db = across(call);
    let user = &call.actor.user_id;
    // Any bot of theirs, so that a workspace's messages can be linked from whichever Space is open.
    let sql = format!(
        r#"SELECT bot."spaceId", bot."conversationMode" = 'private',
            EXISTS (SELECT 1 FROM "messaging_identities" AS identity WHERE identity."botId" = bot."id"
                AND (bot."conversationMode" <> 'private' OR identity."userId" = $1)),
            (SELECT count(*) > 1 FROM "space_members" AS place WHERE place."spaceId" = bot."spaceId")
        FROM "bots" AS bot WHERE bot."id" = $2 AND {}"#,
        linkable("$1")
    );
    let found = db.first(&sql, &[user, &bot]).await?;
    let found = found.ok_or_else(not_found)?;
    let (space, is_private): (String, bool) = (found.try_get(0)?, found.try_get(1)?);
    // What a bot says goes to exactly one conversation. A private one has a chat for each member.
    if found.try_get(2)? {
        let message = "That bot is already linked to a chat app; unlink it first.";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    let has_others: bool = found.try_get(3)?;
    let (code, until) = issue(call, &space, bot).await?;
    let (start, end) = code.split_at(4);
    let mut shown = Object::from_iter([
        ("code", Value::from(format!("{start}-{end}"))),
        ("expiresAt", until.iso().into()),
    ]);
    if has_others && !is_private {
        shown.insert("shared", true);
    }
    Ok(shown.into())
}

/// Whether the member may write to the bot, which stays so until the transaction ends: a bot that
/// goes back to one chat for all drops the members' links.
async fn lock_linkable(tx: &Transaction, call: &Call, bot: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 AND "spaceId" = $2 FOR SHARE"#;
    tx.first(sql, &[&bot, &call.actor.space_id]).await?;
    let sql = format!(
        r#"SELECT 1 FROM "bots" AS bot WHERE bot."id" = $1 AND bot."spaceId" = $2 AND {}"#,
        linkable("$3")
    );
    let params: [&dyn Param; 3] = [&bot, &call.actor.space_id, &call.actor.user_id];
    Ok(tx.first(&sql, &params).await?.is_some())
}

pub async fn set_bot(call: &Call, id: &str, bot: &str) -> Result<Value, Error> {
    let db = across(call);
    let (user, space) = (&call.actor.user_id, &call.actor.space_id);
    let sql = r#"SELECT "installationId" IS NOT NULL AND "spaceId" <> $3 FROM "messaging_identities"
        WHERE "id" = $1 AND "userId" = $2"#;
    let params: [&dyn Param; 3] = [&id, user, space];
    let found = db.first(sql, &params).await?.ok_or_else(not_found)?;
    // A workspace's messages reach only its own Space, so elsewhere they would silently be lost.
    if found.try_get(0)? {
        let message = "Pick a bot in the space this Slack workspace is connected to.";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    let tx = db.begin(Options::default()).await?;
    if !lock_linkable(&tx, call, bot).await? {
        return Err(not_found());
    }
    // It lives in the bot's Space, which is where a run finds credentials, memories and rules.
    let sql = r#"UPDATE "messaging_identities" SET "botId" = $1, "spaceId" = $2, "updatedAt" = $3 WHERE "id" = $4"#;
    let params: [&dyn Param; 4] = [&bot, space, &Timestamp::now(), &id];
    match tx.execute(sql, &params).await {
        Err(error) if error.is_unique_violation() => {
            let message = "That bot is already linked to a chat app.";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        changed => changed?,
    };
    tx.commit().await?;
    let sql = format!(
        r#"SELECT {} FROM "messaging_identities" AS identity WHERE identity."id" = $2"#,
        columns()
    );
    let row = db.first(&sql, &[user, &id]).await?;
    let row = row.ok_or_else(|| Failure::new("The identity is gone"))?;
    Ok(Identity::of(&row)?.shown().into())
}

pub async fn unlink(call: &Call, id: &str) -> Result<(), Error> {
    let sql = r#"DELETE FROM "messaging_identities" WHERE "id" = $1 AND "userId" = $2"#;
    match across(call)
        .execute(sql, &[&id, &call.actor.user_id])
        .await?
    {
        0 => Err(not_found()),
        _ => Ok(()),
    }
}
