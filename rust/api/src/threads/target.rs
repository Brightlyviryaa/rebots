//! Which chat a call means. Mirrors `apps/api/src/threads/thread-target.ts`.

use rakazo_contract::value::Value;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use crate::bots::{self, Bot, chat_moved, member_thread};
use crate::inbox::GROUP_MIN;
use crate::roster::avatar_set;
use crate::roster::groups::Member;
use crate::rpc::Call;
use crate::rpc::error::Error;

pub struct Target {
    pub thread: String,
    pub chat: Chat,
}

pub enum Chat {
    Bot(Bot),
    Group {
        id: String,
        name: String,
        /// Those that are not archived, in the order they were given.
        members: Vec<Member>,
    },
}

impl Target {
    /// The chat of a bot or a group that is not archived.
    pub async fn get(call: &Call, input: &Value) -> Result<Self, Error> {
        Self::find(call, input, false).await
    }

    /// The same, also of an archived bot. An archived group has to be restored first.
    pub async fn get_any(call: &Call, input: &Value) -> Result<Self, Error> {
        Self::find(call, input, true).await
    }

    async fn find(call: &Call, input: &Value, archived: bool) -> Result<Self, Error> {
        let named = |name| input.at(name).as_str().filter(|id: &&str| !id.is_empty());
        if let Some(bot) = named("botId") {
            let bot = match archived {
                true => bots::get_any(call, bot).await?,
                false => bots::get(call, bot).await?,
            };
            return Self::of_bot(call, bot, named("sideThreadId")).await;
        }
        let group = named("groupId").ok_or(Error::Missing)?;
        Self::of_group(call, group).await
    }

    async fn of_bot(call: &Call, bot: Bot, side: Option<&str>) -> Result<Self, Error> {
        let mut thread = if bot.private {
            member_thread(call, &bot.id).await?
        } else {
            let sql = r#"SELECT "id" FROM "threads" WHERE "botId" = $1"#;
            let row = call.db.first(sql, &[&bot.id]).await?;
            row.ok_or(Error::Missing)?.try_get(0)?
        };
        if let Some(side) = side {
            let sql = r#"SELECT side."id" FROM "threads" AS side
                JOIN "messages" AS anchor ON anchor."id" = side."sideChatOfMessageId"
                WHERE side."id" = $1 AND side."spaceId" = $2 AND side."memberUserId" = $3 AND anchor."threadId" = $4"#;
            let actor = &call.actor;
            let params: [&dyn Param; 4] = [&side, &actor.space_id, &actor.user_id, &thread];
            let row = call.db.first(sql, &params).await?;
            thread = row.ok_or(Error::Missing)?.try_get(0)?;
        }
        let chat = Chat::Bot(bot);
        Ok(Self { thread, chat })
    }

    async fn of_group(call: &Call, group: &str) -> Result<Self, Error> {
        let sql = r#"SELECT thread."id", chat."name", bot."id", bot."name", bot."color", bot."avatarSet"
            FROM "chat_groups" AS chat
            JOIN "threads" AS thread ON thread."groupId" = chat."id"
            JOIN "chat_group_members" AS member ON member."groupId" = chat."id"
            JOIN "bots" AS bot ON bot."id" = member."botId" AND bot."archivedAt" IS NULL
            WHERE chat."id" = $1 AND chat."spaceId" = $2 AND chat."archivedAt" IS NULL
            ORDER BY member."createdAt", member."botId""#;
        let rows = call.db.rows(sql, &[&group, &call.actor.space_id]).await?;
        let first = rows.first().filter(|_| rows.len() as i64 >= GROUP_MIN);
        let first = first.ok_or(Error::Missing)?;
        let members = rows.iter().map(|row| {
            Ok(Member {
                bot: row.try_get(2)?,
                name: row.try_get(3)?,
                color: row.try_get(4)?,
                avatar_set: avatar_set(row.try_get(5)?),
                archived: false,
            })
        });
        let chat = Chat::Group {
            id: group.to_owned(),
            name: first.try_get(1)?,
            members: members.collect::<Result<_, Error>>()?,
        };
        Ok(Self {
            thread: first.try_get(0)?,
            chat,
        })
    }

    /// Refuses what was meant for the chat its caller showed: the bot switched between one shared
    /// chat and private chats since.
    pub fn assert_shown(&self, input: &Value) -> Result<(), Error> {
        let expected = input.at("expectedThreadId").as_str();
        match expected.filter(|expected| !expected.is_empty() && *expected != self.thread) {
            Some(_) => Err(chat_moved()),
            None => Ok(()),
        }
    }

    /// The bot files of this chat are kept with: a group's first one.
    pub fn first_bot(&self) -> Result<&str, Error> {
        match &self.chat {
            Chat::Bot(bot) => Ok(&bot.id),
            Chat::Group { members, .. } => match members.first() {
                Some(first) => Ok(&first.bot),
                None => Err(Error::Missing),
            },
        }
    }

    pub fn name(&self) -> &str {
        match &self.chat {
            Chat::Bot(bot) => &bot.name,
            Chat::Group { name, .. } => name,
        }
    }

    /// The place of the chat's newest event, or one before the first.
    pub async fn head(&self, db: &impl Queries) -> Result<i32, Error> {
        let sql = r#"SELECT "seq" FROM "events" WHERE "threadId" = $1 ORDER BY "seq" DESC LIMIT 1"#;
        let row = db.first(sql, &[&self.thread]).await?;
        Ok(row.map_or(Ok(-1), |row| row.try_get(0))?)
    }
}
