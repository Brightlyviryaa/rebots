//! Workspaces of a chat app that members let their bots into. Mirrors
//! `packages/adapters/src/messaging/messaging-installations.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::compare;
use rakazo_core::{random, sealed};
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::value::{Name, Param, Timestamp};

use super::slack::Slack;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// The app whose workspaces can be connected.
pub const APP: &str = "slack";
/// How long a member has to allow it.
const LASTS: i64 = 10 * 60_000;

/// The member's own bots, in Spaces they belong to that are neither paused nor being deleted.
pub fn own_bots(user: &str) -> String {
    format!(
        r#"(bot."userId" = {user} AND bot."archivedAt" IS NULL AND EXISTS (SELECT 1 FROM "spaces" AS space
            JOIN "space_members" AS member ON member."spaceId" = space."id"
            WHERE space."id" = bot."spaceId" AND member."userId" = {user}
                AND space."pausedAt" IS NULL AND space."deletingAt" IS NULL))"#
    )
}

/// The member has to start over, and is not told why.
fn refused() -> Error {
    ClientError::new(Kind::BadRequest, "Bad Request").into()
}

pub const NO_BOT: Error = Error::NotFound("Bot not found");

fn changed() -> Error {
    Failure::new("Workspace connection changed; try again").into()
}

/// The address at which the member lets their bot into a workspace. Without a choice that is their
/// first bot in this Space.
pub async fn start(call: &Call, slack: &Slack, bot: Option<&str>) -> Result<String, Error> {
    let user = &call.actor.user_id;
    let db = call
        .services
        .db
        .system("start messaging workspace installation");
    let bot = match bot {
        Some(bot) => {
            let own = own_bots("$1");
            let sql = format!(
                r#"SELECT bot."id", bot."spaceId" FROM "bots" AS bot WHERE bot."id" = $2 AND {own}"#
            );
            db.first(&sql, &[user, &bot]).await?
        }
        None => {
            let sql = r#"SELECT "id", "spaceId" FROM "bots"
                WHERE "spaceId" = $2 AND "userId" = $1 AND "archivedAt" IS NULL
                ORDER BY "createdAt", "id" LIMIT 1"#;
            db.first(sql, &[user, &call.actor.space_id]).await?
        }
    };
    let bot = bot.ok_or(NO_BOT)?;
    let (bot, space): (String, String) = (bot.try_get(0)?, bot.try_get(1)?);
    let state = base64_url(&random::bytes::<32>()?);
    let now = Timestamp::now();
    let sql =
        r#"DELETE FROM "messaging_install_sessions" WHERE "userId" = $1 AND "expiresAt" < $2"#;
    db.execute(sql, &[user, &now]).await?;
    let sql = r#"INSERT INTO "messaging_install_sessions" ("id", "provider", "spaceId", "userId", "botId", "expiresAt")
        VALUES ($1, $2, $3, $4, $5, $6)"#;
    let (id, until) = (sealed::digest(&state), Timestamp(now.0 + LASTS));
    let params: [&dyn Param; 6] = [&id, &APP, &space, user, &bot, &until];
    db.execute(sql, &params).await?;
    Ok(slack.address(&state))
}

fn base64_url(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The Space and the bot for which the member started, which can be finished once.
async fn claim(call: &Call, db: &Scoped, state: &str) -> Result<(String, String), Error> {
    let is_known = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if state.len() != 43 || !state.bytes().all(is_known) {
        return Err(refused());
    }
    let user = &call.actor.user_id;
    let sql = r#"DELETE FROM "messaging_install_sessions"
        WHERE "id" = $1 AND "userId" = $2 AND "provider" = $3 AND "expiresAt" > $4
        RETURNING "spaceId", "botId""#;
    let (id, now) = (sealed::digest(state), Timestamp::now());
    let params: [&dyn Param; 4] = [&id, user, &APP, &now];
    let started = db.first(sql, &params).await?.ok_or_else(refused)?;
    let (space, bot): (String, String) = (started.try_get(0)?, started.try_get(1)?);
    // Much can change while the member is at Slack.
    let own = own_bots("$1");
    let sql = format!(
        r#"SELECT 1 FROM "bots" AS bot WHERE bot."id" = $2 AND bot."spaceId" = $3 AND {own}"#
    );
    let params: [&dyn Param; 3] = [user, &bot, &space];
    db.first(&sql, &params).await?.ok_or_else(refused)?;
    Ok((space, bot))
}

/// A workspace that is connected already.
struct Known {
    id: String,
    space: String,
    user: String,
    bot: String,
    sealed: String,
}

/// Only the member who started may finish, so that nobody can have another allow their workspace.
pub async fn complete(call: &Call, slack: &Slack, state: &str, code: &str) -> Result<(), Error> {
    if code.is_empty() {
        return Err(refused());
    }
    let services = &call.services;
    let db = services
        .db
        .system("complete messaging workspace installation");
    let (space, bot) = claim(call, &db, state).await?;
    let user = &call.actor.user_id;
    let allowed = slack.exchange(&services.outside.plain, code).await?;
    let allowed = allowed.ok_or_else(refused)?;
    let sql = r#"SELECT "id", "spaceId", "userId", "botId", "ciphertext" FROM "messaging_installations"
        WHERE "provider" = $1 AND "workspaceId" = $2"#;
    let known = db.first(sql, &[&APP, &allowed.workspace]).await?;
    let known = known.map(|row| {
        Ok::<_, Error>(Known {
            id: row.try_get(0)?,
            space: row.try_get(1)?,
            user: row.try_get(2)?,
            bot: row.try_get(3)?,
            sealed: row.try_get(4)?,
        })
    });
    let known = known.transpose()?;
    if known
        .as_ref()
        .is_some_and(|known| known.space != space || known.user != *user)
    {
        return Err(refused());
    }
    let id = match &known {
        Some(known) => known.id.clone(),
        None => hex::encode(random::bytes::<16>()?),
    };
    let owner = allowed.owner.as_ref();
    let owner = owner.map(|owner| format!("{}:{owner}", allowed.workspace));
    let sealed = services.sealer.seal(allowed.token.reveal(), &id).await?;
    let name = Name(&allowed.name);
    let now = Timestamp::now();
    let Some(known) = known else {
        // Nobody else can have connected the workspace meanwhile: there is one row for each.
        let sql = r#"INSERT INTO "messaging_installations" ("id", "provider", "workspaceId", "workspaceName",
                "spaceId", "userId", "botId", "ciphertext", "ownerAddress", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"#;
        let params: [&dyn Param; 10] = [
            &id,
            &APP,
            &allowed.workspace,
            &name,
            &space,
            user,
            &bot,
            &sealed,
            &owner,
            &now,
        ];
        return match db.execute(sql, &params).await {
            Err(error) if error.is_unique_violation() => Err(refused()),
            Err(error) => Err(error.into()),
            Ok(_) => Ok(()),
        };
    };
    let tx = db.begin(Options::default()).await?;
    // One that was disconnected or connected anew meanwhile stays as it is.
    let sql = r#"UPDATE "messaging_installations" SET "ciphertext" = $1, "workspaceName" = $2, "ownerAddress" = $3,
            "botId" = $4, "updatedAt" = $5
        WHERE "id" = $6 AND "spaceId" = $7 AND "userId" = $8 AND "botId" = $9 AND "ciphertext" = $10"#;
    let params: [&dyn Param; 10] = [
        &sealed,
        &name,
        &owner,
        &bot,
        &now,
        &id,
        &space,
        user,
        &known.bot,
        &known.sealed,
    ];
    if tx.execute(sql, &params).await? != 1 {
        return Err(refused());
    }
    let moved = (APP, allowed.workspace.as_str(), id.as_str());
    move_channels(&tx, moved, &known.bot, &bot).await?;
    tx.commit().await?;
    Ok(())
}

/// A workspace's channels are answered by the bot that answers in it, and keep what was said in
/// them and how they are set.
async fn move_channels(
    tx: &Transaction,
    (provider, workspace, id): (&str, &str, &str),
    from: &str,
    to: &str,
) -> Result<(), Error> {
    if from == to {
        return Ok(());
    }
    let sql = r#"UPDATE "external_conversations" SET "botId" = $1, "updatedAt" = $2
        WHERE "provider" = $3 AND "workspaceId" = $4 AND "botId" = $5 AND starts_with("externalKey", $6)"#;
    let key = format!("{id}:");
    let params: [&dyn Param; 6] = [&to, &Timestamp::now(), &provider, &workspace, &from, &key];
    tx.execute(sql, &params).await?;
    Ok(())
}

struct Bot {
    id: String,
    name: String,
    space: String,
    space_name: String,
}

impl Bot {
    fn shown(&self) -> Object {
        Object::from_iter([
            ("id", Value::from(self.id.as_str())),
            ("name", self.name.as_str().into()),
        ])
    }
}

/// The member's workspaces in all their Spaces, and the bots that can answer in one: only their
/// own, though a Space can have others.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let user = &call.actor.user_id;
    let db = call
        .services
        .db
        .system("list a user's messaging workspaces");
    let sql = format!(
        r#"SELECT bot."id", bot."name", bot."spaceId", home."name" FROM "bots" AS bot
            JOIN "spaces" AS home ON home."id" = bot."spaceId"
            WHERE {} ORDER BY bot."name", bot."id""#,
        own_bots("$1")
    );
    let mut bots = Vec::new();
    for row in db.rows(&sql, &[user]).await? {
        bots.push(Bot {
            id: row.try_get(0)?,
            name: row.try_get(1)?,
            space: row.try_get(2)?,
            space_name: row.try_get(3)?,
        });
    }
    let sql = r#"SELECT place."id", place."provider", place."workspaceName", place."botId", bot."name", place."spaceId"
        FROM "messaging_installations" AS place JOIN "bots" AS bot ON bot."id" = place."botId"
        JOIN "space_members" AS member ON member."spaceId" = place."spaceId" AND member."userId" = place."userId"
        WHERE place."provider" = $1 AND place."userId" = $2 ORDER BY place."createdAt""#;
    let mut places: Vec<Value> = Vec::new();
    for row in db.rows(sql, &[&APP, user]).await? {
        let space: String = row.try_get(5)?;
        let own = bots.iter().filter(|bot| bot.space == space);
        let own: Vec<Value> = own.map(|bot| bot.shown().into()).collect();
        let place = Object::from_iter([
            ("id", Value::from(row.try_get::<_, String>(0)?)),
            ("provider", row.try_get::<_, String>(1)?.into()),
            ("workspaceName", row.try_get::<_, String>(2)?.into()),
            ("botId", row.try_get::<_, String>(3)?.into()),
            ("botName", row.try_get::<_, String>(4)?.into()),
            ("bots", own.into()),
        ]);
        places.push(place.into());
    }
    let is_here = |bot: &Bot| bot.space == call.actor.space_id;
    bots.sort_by(|one, two| {
        let here = is_here(two).cmp(&is_here(one));
        here.then_with(|| compare(&one.space_name, &two.space_name))
    });
    let has_many = bots
        .windows(2)
        .any(|two| matches!(two, [one, two] if one.space != two.space));
    let bots: Vec<Value> = bots
        .iter()
        .map(|bot| {
            let mut shown = bot.shown();
            if has_many {
                shown.insert("spaceName", bot.space_name.as_str());
            }
            shown.into()
        })
        .collect();
    let shown = Object::from_iter([
        ("available", Value::from(true)),
        ("installations", places.into()),
        ("bots", bots.into()),
        ("personalLinkAvailable", can_link(call, &db).await?.into()),
    ]);
    Ok(shown.into())
}

/// Whether the member can write to a bot of theirs in a workspace that somebody else of this Space
/// connected.
async fn can_link(call: &Call, db: &Scoped) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "messaging_installations" AS place
        JOIN "bots" AS bot ON bot."id" = place."botId" AND bot."spaceId" = place."spaceId"
            AND bot."userId" = place."userId" AND bot."archivedAt" IS NULL
        JOIN "space_members" AS owner ON owner."spaceId" = place."spaceId" AND owner."userId" = place."userId"
        JOIN "space_members" AS member ON member."spaceId" = place."spaceId" AND member."userId" = $3
        WHERE place."provider" = $1 AND place."spaceId" = $2 AND place."userId" <> $3 LIMIT 1"#;
    let params: [&dyn Param; 3] = [&APP, &call.actor.space_id, &call.actor.user_id];
    Ok(db.first(sql, &params).await?.is_some())
}

pub async fn set_bot(call: &Call, id: &str, bot: &str) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let db = call
        .services
        .db
        .system("move a messaging workspace to another bot");
    let sql = r#"SELECT place."provider", place."workspaceId", place."spaceId", place."botId"
        FROM "messaging_installations" AS place
        JOIN "space_members" AS member ON member."spaceId" = place."spaceId" AND member."userId" = $2
        WHERE place."id" = $1 AND place."userId" = $2"#;
    let place = db.first(sql, &[&id, user]).await?;
    let place = place.ok_or(Error::NotFound("Workspace not found"))?;
    let (provider, workspace): (String, String) = (place.try_get(0)?, place.try_get(1)?);
    let (space, before): (String, String) = (place.try_get(2)?, place.try_get(3)?);
    if before == bot {
        return Ok(());
    }
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "archivedAt" IS NULL"#;
    let params: [&dyn Param; 3] = [&bot, &space, user];
    db.first(sql, &params).await?.ok_or(NO_BOT)?;
    let tx = db.begin(Options::default()).await?;
    let sql = r#"UPDATE "messaging_installations" SET "botId" = $1, "updatedAt" = $2
        WHERE "id" = $3 AND "userId" = $4 AND "botId" = $5"#;
    let params: [&dyn Param; 5] = [&bot, &Timestamp::now(), &id, user, &before];
    if tx.execute(sql, &params).await? != 1 {
        return Err(changed());
    }
    move_channels(&tx, (&provider, &workspace, id), &before, bot).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let db = call
        .services
        .db
        .system("disconnect a user's messaging workspace");
    let sql = r#"SELECT "provider", "spaceId", "ciphertext" FROM "messaging_installations" WHERE "id" = $1 AND "userId" = $2"#;
    let Some(place) = db.first(sql, &[&id, user]).await? else {
        return Ok(());
    };
    let (provider, space): (String, String) = (place.try_get(0)?, place.try_get(1)?);
    let sealed: String = place.try_get(2)?;
    let tx = db.begin(Options::default()).await?;
    let sql = r#"DELETE FROM "messaging_identities"
        WHERE "spaceId" = $1 AND "provider" = $2 AND starts_with("dmThreadId", $3)"#;
    let params: [&dyn Param; 3] = [&space, &provider, &format!("{provider}~{id}:")];
    tx.execute(sql, &params).await?;
    let sql = r#"DELETE FROM "messaging_installations"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "ciphertext" = $4"#;
    let params: [&dyn Param; 4] = [&id, &space, user, &sealed];
    if tx.execute(sql, &params).await? != 1 {
        return Err(changed());
    }
    tx.commit().await?;
    Ok(())
}
