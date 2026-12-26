//! Bots as their Space's members reach and change them. Mirrors `getBot` in
//! `packages/db/src/bots/bot-repository.ts`, `bot-access.ts` and `member-threads.ts`.

pub mod access;
pub mod archive;
pub mod change;
pub mod create;
pub mod import;
pub mod instructions;
pub mod intro;
mod intro_prompt;
pub mod order;
pub mod sharing;
pub mod teaching;
pub mod tools;
pub mod update;

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Scoped, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use crate::auth::session::Actor;
use crate::routes::space_owner;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::{is_owner, owner_required};

fn refused(kind: Kind, message: &str) -> Error {
    ClientError::new(kind, message).into()
}

pub struct Bot {
    pub id: String,
    pub name: String,
    /// Who made it.
    pub user_id: String,
    /// Whether each member has their own chat with it.
    pub private: bool,
    pub browser_egress: Value,
}

/// A bot of the actor's Space that they may use and that is not archived.
pub async fn get(call: &Call, bot_id: &str) -> Result<Bot, Error> {
    find(call, bot_id, false).await
}

/// The same, archived or not.
pub async fn get_any(call: &Call, bot_id: &str) -> Result<Bot, Error> {
    find(call, bot_id, true).await
}

/// The bot, for a member who may delete it for good: its creator or an owner of the Space.
pub async fn removable(call: &Call, bot_id: &str) -> Result<Bot, Error> {
    let bot = find(call, bot_id, true).await?;
    if bot.user_id == call.actor.user_id || space_owner(call).await? {
        return Ok(bot);
    }
    Err(owner_required())
}

/// A private bot gets its chat with the member here, as every read of it does.
async fn find(call: &Call, bot_id: &str, archived: bool) -> Result<Bot, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let sql = r#"SELECT bot."userId", bot."browserEgress", bot."conversationMode" = 'private',
            bot."access" <> 'selected' OR bot."userId" = $3 OR EXISTS (SELECT 1 FROM "bot_members" AS member
                WHERE member."botId" = bot."id" AND member."userId" = $3), bot."name"
        FROM "bots" AS bot WHERE bot."id" = $1 AND bot."spaceId" = $2 AND ($4 OR bot."archivedAt" IS NULL)"#;
    let params: [&dyn Param; 4] = [&bot_id, space, user, &archived];
    let row = call.db.first(sql, &params).await?;
    let row = row.ok_or(Error::Missing)?;
    let open: bool = row.try_get(3)?;
    if !open && !space_owner(call).await? {
        return Err(Error::Missing);
    }
    let private: bool = row.try_get(2)?;
    if private {
        member_thread(call, bot_id).await?;
    }
    let egress: Option<serde_json::Value> = row.try_get(1)?;
    Ok(Bot {
        id: bot_id.to_owned(),
        name: row.try_get(4)?,
        user_id: row.try_get(0)?,
        private,
        browser_egress: egress.into(),
    })
}

/// The member's own chat with a private bot, made when it is first needed.
pub async fn member_thread(call: &Call, bot_id: &str) -> Result<String, Error> {
    let Actor { user_id, space_id } = &call.actor;
    thread_of(&call.db, space_id, user_id, bot_id).await
}

/// A member's own chat with a private bot, made when it is first needed.
pub async fn thread_of(
    db: &impl Queries,
    space: &str,
    user: &str,
    bot_id: &str,
) -> Result<String, Error> {
    let sql = r#"SELECT "id" FROM "threads" WHERE "memberBotId" = $1 AND "memberUserId" = $2"#;
    if let Some(row) = db.first(sql, &[&bot_id, &user]).await? {
        return Ok(row.try_get(0)?);
    }
    let made = r#"INSERT INTO "threads" ("id", "spaceId", "memberBotId", "memberUserId", "userId")
        VALUES ($1, $2, $3, $4, $4) ON CONFLICT DO NOTHING"#;
    let params: [&dyn Param; 4] = [&row_id::create()?, &space, &bot_id, &user];
    db.execute(made, &params).await?;
    let row = db.first(sql, &[&bot_id, &user]).await?;
    let missing = || rakazo_core::failure::Failure::new("Member chat was not created");
    Ok(row.ok_or_else(missing)?.try_get(0)?)
}

/// Gives the member a chat with each of these private bots. One somebody else just made stays.
pub async fn add_member_threads(
    db: &Scoped,
    space: &str,
    user: &str,
    bots: &[String],
) -> Result<(), Error> {
    let ids = bots.iter().map(|_| row_id::create());
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    let sql = r#"INSERT INTO "threads" ("id", "spaceId", "memberBotId", "memberUserId", "userId")
        SELECT made."id", $3, made."bot", $4, $4 FROM unnest($1::text[], $2::text[]) AS made("id", "bot")
        ON CONFLICT DO NOTHING"#;
    db.execute(sql, &[&ids, &bots, &space, &user]).await?;
    Ok(())
}

/// Which rows of `bot` a member who does not own the Space may see. The parameter holds their id.
pub fn visible(bot: &str, user: &str) -> String {
    format!(
        r#"({bot}."access" = 'space' OR {bot}."userId" = {user} OR EXISTS (SELECT 1 FROM "bot_members" AS member
            WHERE member."botId" = {bot}."id" AND member."userId" = {user}))"#
    )
}

/// Whether the member may see the bot now, archived or not.
pub async fn can_view(call: &Call, bot_id: &str) -> Result<bool, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let owner = space_owner(call).await?;
    let sql = format!(
        r#"SELECT 1 FROM "bots" AS bot WHERE bot."id" = $1 AND bot."spaceId" = $2 AND ($4 OR {})"#,
        visible("bot", "$3")
    );
    let params: [&dyn Param; 4] = [&bot_id, space, user, &owner];
    Ok(call.db.first(&sql, &params).await?.is_some())
}

/// What decides who may change a bot.
pub struct Control {
    pub user_id: String,
    pub private: bool,
    selected: bool,
    editable: bool,
    /// Whether it is getting another computer.
    switching: bool,
    updated: Timestamp,
}

const CONTROL: &str = r#"SELECT "userId", "conversationMode" = 'private', "access" = 'selected', "spaceRole" <> 'user',
        "computerSwitching", "updatedAt"
    FROM "bots" WHERE "id" = $1 AND "spaceId" = $2"#;

impl Control {
    pub async fn read(db: &impl Queries, actor: &Actor, bot_id: &str) -> Result<Self, Error> {
        Self::of(db, actor, bot_id, "").await
    }

    /// The same bot as if its chats were not private.
    pub fn shared(self) -> Self {
        Self {
            private: false,
            ..self
        }
    }

    async fn of(db: &impl Queries, actor: &Actor, bot_id: &str, lock: &str) -> Result<Self, Error> {
        let sql = format!("{CONTROL}{lock}");
        let row = db.first(&sql, &[&bot_id, &actor.space_id]).await?;
        let row = row.ok_or(Error::Missing)?;
        Ok(Self {
            user_id: row.try_get(0)?,
            private: row.try_get(1)?,
            selected: row.try_get(2)?,
            editable: row.try_get(3)?,
            switching: row.try_get(4)?,
            updated: row.try_get(5)?,
        })
    }

    /// Whether somebody it is kept to may edit it. It is missing for everyone else.
    async fn role_of(&self, db: &impl Queries, actor: &Actor, bot: &str) -> Result<bool, Error> {
        let sql = r#"SELECT "role" = 'editor' FROM "bot_members"
            WHERE "botId" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
        let params: [&dyn Param; 3] = [&bot, &actor.space_id, &actor.user_id];
        let row = db.first(sql, &params).await?.ok_or(Error::Missing)?;
        Ok(row.try_get(0)?)
    }

    /// Holds the bot, so nobody changes who may do what with it before the transaction ends.
    pub async fn locked(tx: &Transaction, actor: &Actor, bot_id: &str) -> Result<Self, Error> {
        Self::of(tx, actor, bot_id, " FOR UPDATE").await
    }
}

/// Refuses a member who may not change the bot: anyone but its creator, the Space's owners and,
/// unless its chats are private, its editors. A bot they cannot see is missing.
pub async fn assert_can_change(
    db: &impl Queries,
    actor: &Actor,
    bot_id: &str,
    bot: &Control,
) -> Result<(), Error> {
    if bot.user_id == actor.user_id || is_owner(db, &actor.space_id, &actor.user_id).await? {
        return Ok(());
    }
    let mut editor = bot.editable;
    if bot.selected {
        editor = bot.role_of(db, actor, bot_id).await?;
    }
    let message = if bot.private {
        "Only this bot's creator or a Space owner can change this bot's settings."
    } else if editor {
        return Ok(());
    } else {
        "You don't have permission to edit this bot."
    };
    Err(refused(Kind::Forbidden, message))
}

/// Refuses a member who may not decide about the bot as a whole: anyone but its creator and the
/// Space's owners. A bot they cannot see is missing.
pub async fn assert_manageable(
    db: &impl Queries,
    actor: &Actor,
    bot_id: &str,
    bot: &Control,
) -> Result<(), Error> {
    if bot.user_id == actor.user_id || is_owner(db, &actor.space_id, &actor.user_id).await? {
        return Ok(());
    }
    if bot.selected {
        bot.role_of(db, actor, bot_id).await?;
    }
    let message = match bot.private {
        true => "Only this bot's creator or a Space owner can change this bot's settings.",
        false => "Only this bot's owner or a Space owner can perform this action.",
    };
    Err(refused(Kind::Forbidden, message))
}

/// Holds the bot and refuses a member who may not change it.
pub async fn changeable(tx: &Transaction, actor: &Actor, bot_id: &str) -> Result<Control, Error> {
    let bot = Control::locked(tx, actor, bot_id).await?;
    assert_can_change(tx, actor, bot_id, &bot).await?;
    Ok(bot)
}

/// Refuses a member who may not change the bot now.
pub async fn assert_changeable(
    db: &impl Queries,
    actor: &Actor,
    bot_id: &str,
) -> Result<(), Error> {
    let bot = Control::of(db, actor, bot_id, "").await?;
    assert_can_change(db, actor, bot_id, &bot).await
}

/// Refuses a chat its bot left for another since the caller read it. Answers the group it is of.
/// What the transaction wrote keeps the bot from leaving it now.
pub async fn chat_group(tx: &Transaction, thread: &str) -> Result<Option<String>, Error> {
    let sql = r#"SELECT thread."groupId", COALESCE(bot."conversationMode" = 'private', false)
                OR COALESCE(own."conversationMode" <> 'private', false)
        FROM "threads" AS thread LEFT JOIN "bots" AS bot ON bot."id" = thread."botId"
        LEFT JOIN "bots" AS own ON own."id" = thread."memberBotId" WHERE thread."id" = $1"#;
    let row = tx.first(sql, &[&thread]).await?.ok_or(Error::Missing)?;
    match row.try_get(1)? {
        true => Err(chat_moved()),
        false => Ok(row.try_get(0)?),
    }
}

/// The bot switched between one shared chat and private chats after its caller read it.
pub fn chat_moved() -> Error {
    let message = "This chat changed. Open it again to send.";
    ClientError::new(Kind::Conflict, message)
        .with_code("CHAT_MOVED")
        .into()
}
