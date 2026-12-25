//! Writes a change to a bot, and says it in the bot's chats. Mirrors
//! `packages/db/src/bots/bot-update.ts` and the retiring of members' computers in
//! `packages/db/src/computers/computers.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::Kind;
use rakazo_db::columns::Columns;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::Map;

use super::instructions::{self, Next};
use super::{Control, assert_can_change, refused, thread_of};
use crate::jobs::{self, Job};
use crate::organizations::lock;
use crate::routes::space_owner;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::Policy;
use crate::threads::messages::Reader;
use crate::threads::{Event, append, locking, reads};

/// How often deleting a computer is tried.
const CLEANUP_ATTEMPTS: i16 = 20;

#[derive(Default)]
pub struct Change<'a> {
    pub to: Columns,
    /// What must still hold for the change to be written.
    pub from: Columns,
    /// The model it sets.
    pub model: Option<(&'a str, &'a str)>,
    /// Whether each member gets their own chat, where that changes.
    pub private: Option<bool>,
    pub instructions: Option<Next<'a>>,
    /// The instructions whoever changes them saw.
    pub expected: Option<&'a str>,
    /// The style the bot's creator has by default, which must still be so.
    pub style: Option<(&'a str, Option<&'a str>)>,
    /// Whether the member mutes the bot for themselves.
    pub mutes: Option<bool>,
    /// Whether open chats are told.
    pub tells: bool,
}

pub enum Written {
    Done,
    /// The bot is no longer as the change expects.
    Stale,
    /// Its creator's default style is another one by now.
    Restyled,
}

impl Change<'_> {
    /// Writes the bot's row, and answers its name, what it is for and who made it. Nothing when it
    /// is not as expected.
    async fn row(&mut self, tx: &Transaction, bot_id: &str) -> Result<Option<Labels>, Error> {
        if !self.to.is_empty() {
            self.to.set("updatedAt", Timestamp::now());
        }
        let mut params: Vec<&dyn Param> = vec![&bot_id];
        let sets = self.to.assigned(2);
        params.extend(self.to.params());
        let held = self.from.held("bot", params.len() + 1);
        params.extend(self.from.params());
        let shown = r#"bot."name", bot."description", bot."userId""#;
        let own = format!(r#"WHERE bot."id" = $1{held}"#);
        let sql = if self.to.is_empty() {
            format!(r#"SELECT {shown} FROM "bots" AS bot {own}"#)
        } else {
            format!(r#"UPDATE "bots" AS bot SET {sets} {own} RETURNING {shown}"#)
        };
        let Some(row) = tx.first(&sql, &params).await? else {
            return Ok(None);
        };
        Ok(Some(Labels {
            name: row.try_get(0)?,
            description: row.try_get(1)?,
            maker: row.try_get(2)?,
        }))
    }

    /// Refuses another model than the bot has where the Space's owner chose one for every bot.
    async fn assert_unlocked(&self, call: &Call, tx: &Transaction, bot: &str) -> Result<(), Error> {
        let Some((provider, model)) = self.model else {
            return Ok(());
        };
        if Policy::held(tx, &call.actor.space_id)
            .await?
            .model
            .is_none()
        {
            return Ok(());
        }
        let sql =
            r#"SELECT 1 FROM "bots" WHERE "id" = $1 AND "modelProvider" = $2 AND "modelId" = $3"#;
        match tx.first(sql, &[&bot, &provider, &model]).await? {
            Some(_) => Ok(()),
            None => {
                let message = "This Space's owner chose the model for every bot";
                Err(refused(Kind::Forbidden, message))
            }
        }
    }
}

struct Labels {
    name: String,
    description: String,
    maker: String,
}

/// Writes the change for a member who may make it. `thread_id` is the chat they have with the bot.
pub async fn write(
    call: &Call,
    bot_id: &str,
    thread_id: &str,
    mut change: Change<'_>,
) -> Result<Written, Error> {
    let actor = &call.actor;
    let space = actor.space_id.as_str();
    let tx = call.db.begin(locking()).await?;
    let quiet = !change.tells
        && change.private.is_none()
        && change.instructions.is_none()
        && change.mutes.is_none();
    if quiet {
        let bot = Control::locked(&tx, actor, bot_id).await?;
        assert_can_change(&tx, actor, bot_id, &bot).await?;
        change.assert_unlocked(call, &tx, bot_id).await?;
        if change.row(&tx, bot_id).await?.is_none() {
            return Ok(Written::Stale);
        }
        tx.commit().await?;
        return Ok(Written::Done);
    }
    // Muting takes the same lock, so no choice lands on a chat that this hides.
    lock(&tx, &format!("bot-settings:{bot_id}")).await?;
    // Before the chats: a time zone is saved with the person held while it moves routines, whose
    // runs wait for a chat.
    if let Some((maker, style)) = change.style {
        let sql = r#"SELECT 1 FROM "user" WHERE "id" = $1 AND "botAvatarSet" IS NOT DISTINCT FROM $2 FOR SHARE"#;
        if tx.first(sql, &[&maker, &style]).await?.is_none() {
            return Ok(Written::Restyled);
        }
    }
    // Every chat of the bot, members' own ones too, before the bot itself, as all writers do.
    let system = tx.elevate("bot.updated fanout to bot threads").await?;
    let sql = r#"SELECT "id" FROM "threads"
        WHERE "spaceId" = $1 AND ("id" = $2 OR "botId" = $3 OR "memberBotId" = $3) ORDER BY "id" FOR UPDATE"#;
    let rows = system.rows(sql, &[&space, &thread_id, &bot_id]).await?;
    system.restore().await?;
    let threads = rows.iter().map(|row| row.try_get(0));
    let threads: Vec<String> = threads.collect::<Result<_, _>>()?;
    let bot = Control::locked(&tx, actor, bot_id).await?;
    if change.private.is_some() {
        assert_decides(call, &tx, bot_id, &bot).await?;
        assert_idle(&tx, bot_id, bot.switching).await?;
    } else {
        assert_can_change(&tx, actor, bot_id, &bot).await?;
    }
    if change.private == Some(false) {
        retire_computers(&tx, bot_id).await?;
    }
    change.assert_unlocked(call, &tx, bot_id).await?;
    if let Some(next) = change.instructions.take() {
        instructions::write(&call.services, &tx, bot_id, next, change.expected).await?;
    }
    let Some(labels) = change.row(&tx, bot_id).await? else {
        return Ok(Written::Stale);
    };
    let sql = r#"SELECT "id" FROM "threads" WHERE "botId" = $1"#;
    let shared = tx.first(sql, &[&bot_id]).await?;
    let shared = shared.map(|row| row.try_get::<_, String>(0)).transpose()?;
    let shared = shared.as_deref().unwrap_or(thread_id);
    let private = change.private.unwrap_or(bot.private);
    if private != bot.private {
        let except = change.mutes.map(|_| actor.user_id.as_str());
        let moved = Moved {
            call,
            bot_id,
            shared,
            private,
        };
        moved.mutes(&tx, except).await?;
    }
    if let Some(muted) = change.mutes {
        let own;
        let thread = if private {
            own = thread_of(&tx, space, &actor.user_id, bot_id).await?;
            own.as_str()
        } else {
            shared
        };
        let reader = Reader {
            services: &call.services,
            thread,
            viewer: &actor.user_id,
            space,
        };
        reads::put_mute(&tx, &reader, muted).await?;
    }
    if change.private == Some(false) {
        // Only its creator reaches a shared bot from a chat app.
        for table in ["messaging_link_codes", "messaging_identities"] {
            let sql = format!(r#"DELETE FROM "{table}" WHERE "botId" = $1 AND "userId" <> $2"#);
            tx.execute(&sql, &[&bot_id, &labels.maker]).await?;
        }
    }
    let system = tx.elevate("bot.updated fanout to bot threads").await?;
    let mut told = Vec::with_capacity(threads.len());
    for thread in &threads {
        let payload = [
            ("botId", Value::from(bot_id)),
            ("name", labels.name.as_str().into()),
            ("description", labels.description.as_str().into()),
        ];
        let event = Event {
            space_id: space,
            thread_id: thread,
            bot_id,
            run_id: None,
            kind: "bot.updated",
            payload: payload.into_iter().collect(),
        };
        told.push((thread, append(&call.services.db, &system, event).await?));
    }
    system.restore().await?;
    tx.commit().await?;
    for (thread, seq) in told {
        call.services.signals.thread_changed(thread, seq);
    }
    Ok(Written::Done)
}

/// Refuses anyone who may not decide who sees the bot's chats.
pub async fn assert_decides(
    call: &Call,
    db: &impl Queries,
    bot_id: &str,
    bot: &Control,
) -> Result<(), Error> {
    if bot.user_id == call.actor.user_id || space_owner(call).await? {
        return Ok(());
    }
    if bot.selected {
        bot.role_of(db, &call.actor, bot_id).await?;
    }
    let message = "Only this bot's creator or a Space owner can change who sees its chats.";
    Err(refused(Kind::Forbidden, message))
}

/// Refuses to change who sees the chats of a bot that is at work in one of them, or that somebody
/// teaches. A run stays in the chat it began in, and its answer would land where nobody sees it.
/// Groups stay as they are, and a run that waits for a member's answer in their own chat waits on.
async fn assert_idle(tx: &Transaction, bot_id: &str, switching: bool) -> Result<(), Error> {
    if switching {
        let message =
            "Wait for the computer switch to finish before changing who sees this bot's chats.";
        return Err(refused(Kind::Conflict, message));
    }
    let system = tx.elevate("find any lesson before a mode switch").await?;
    let sql =
        r#"SELECT 1 FROM "taught_skills" WHERE "botId" = $1 AND "status" = 'recording' LIMIT 1"#;
    let taught = system.first(sql, &[&bot_id]).await?;
    system.restore().await?;
    if taught.is_some() {
        let message = "Stop teaching this bot before changing who sees its chats.";
        return Err(refused(Kind::Conflict, message));
    }
    let sql = r#"SELECT 1 FROM "runs" AS run WHERE run."botId" = $1 AND (
            (run."status" IN ('queued', 'leased', 'running') AND NOT EXISTS (
                SELECT 1 FROM "threads" WHERE "id" = run."threadId" AND "groupId" IS NOT NULL))
            OR (run."status" IN ('waiting_input', 'waiting_takeover') AND EXISTS (
                SELECT 1 FROM "threads" WHERE "id" = run."threadId" AND "botId" = $1)))
        LIMIT 1"#;
    if tx.first(sql, &[&bot_id]).await?.is_some() {
        let message = "Wait for this bot to finish before changing who sees its chats.";
        return Err(refused(Kind::Conflict, message));
    }
    Ok(())
}

/// Takes the computers that members had in their own chats off the bot, and has a worker delete
/// each with its machine and files. A member who comes back gets a fresh one.
async fn retire_computers(tx: &Transaction, bot_id: &str) -> Result<(), Error> {
    let sql = r#"UPDATE "computers" SET "scopeKey" = 'retired:' || "id", "memberBotId" = NULL
        WHERE "memberBotId" = $1 AND "scope" = 'member' RETURNING "id", "spaceId", "userId""#;
    for row in tx.rows(sql, &[&bot_id]).await? {
        let id: String = row.try_get(0)?;
        let key = format!("computer.member-cleanup:{id}");
        let payload = [
            ("spaceId", row.try_get(1)?),
            ("userId", row.try_get(2)?),
            ("computerId", id),
        ];
        let payload = payload.map(|(name, id)| (name.to_owned(), id.into()));
        let job = Job {
            attempts: Some(CLEANUP_ATTEMPTS),
            ..Job::new(
                "computer.member-cleanup",
                Map::from_iter(payload),
                &key,
                Timestamp::now(),
            )
        };
        jobs::enqueue(tx, job).await?;
    }
    Ok(())
}

/// A bot whose members now see other chats than before.
struct Moved<'a> {
    call: &'a Call,
    bot_id: &'a str,
    /// Its one shared chat.
    shared: &'a str,
    private: bool,
}

impl Moved<'_> {
    /// Takes along what each member chose about hearing from the bot, but `except`'s.
    async fn mutes(&self, tx: &Transaction, except: Option<&str>) -> Result<(), Error> {
        let space = self.call.actor.space_id.as_str();
        let system = tx.elevate("bot.updated fanout to bot threads").await?;
        let sql = r#"SELECT state."userId", state."muted" FROM "thread_reads" AS state
            JOIN "threads" AS thread ON thread."id" = state."threadId"
            WHERE state."muted" IS NOT NULL AND state."userId" IS DISTINCT FROM $4
                AND CASE WHEN $3 THEN thread."id" = $2 ELSE thread."memberBotId" = $1 END"#;
        let params: [&dyn Param; 4] = [&self.bot_id, &self.shared, &self.private, &except];
        for row in system.rows(sql, &params).await? {
            let viewer: String = row.try_get(0)?;
            let own;
            let thread = if self.private {
                own = thread_of(&*system, space, &viewer, self.bot_id).await?;
                own.as_str()
            } else {
                self.shared
            };
            let reader = Reader {
                services: &self.call.services,
                thread,
                viewer: &viewer,
                space,
            };
            reads::put_mute(&system, &reader, row.try_get(1)?).await?;
        }
        Ok(system.restore().await?)
    }
}
