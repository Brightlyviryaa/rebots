//! Routines: what starts a bot without anyone asking. Mirrors `apps/api/src/routes/routines.ts`,
//! `apps/api/src/routines/` and `packages/adapters/src/routines/`.

pub mod change;
pub mod create;
mod events;
pub mod from_page;
pub mod history;
pub mod notice;
pub mod press;
pub mod resume;
mod timing;
pub mod views;

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::error::Error as DatabaseError;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::Map;

use crate::bots::{self, Control};
use crate::jobs::{self, Job};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Services};
pub use timing::all_repeat;

/// A routine as it is stored.
pub struct Routine {
    pub id: String,
    pub space_id: String,
    pub bot_id: String,
    /// Whose accounts it uses.
    pub user_id: String,
    /// The chat it was made in, where that is not the bot's own.
    pub thread_id: Option<String>,
    /// Whose private chat it was made in, and belongs to.
    pub member_user_id: Option<String>,
    pub name: String,
    pub prompt: String,
    pub crons: Vec<String>,
    pub timezone: String,
    pub active: bool,
    pub notify: bool,
    pub in_chat: bool,
    pub to_messaging_app: bool,
    pub remembers: bool,
    /// The prompt that may use its owner's computer, as a hash.
    pub computer_prompt: Option<String>,
    pub webhook: bool,
    pub git: bool,
    pub chat: Option<String>,
    pub senders: Option<String>,
    pub filters: Value,
    pub subscriptions: Value,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub watch: Value,
    pub watched: Value,
    pub last_run: Option<Timestamp>,
    pub next_run: Option<Timestamp>,
    pub ends: Option<Timestamp>,
    pub created: Timestamp,
    pub updated: Timestamp,
}

/// Its columns, in the order `Routine::read` takes them.
const COLUMNS: &str = r#"routine."id", routine."spaceId", routine."botId", routine."userId", routine."threadId",
    routine."memberUserId", routine."name", routine."prompt", routine."crons", routine."timezone", routine."active",
    routine."notify", routine."inChat", routine."sendToMessagingApp", routine."rememberItems",
    routine."computerPromptHash", routine."webhookEnabled", routine."githubEnabled", routine."messageProvider",
    routine."emailSenders", routine."eventFilters", routine."subscriptions", routine."modelProvider",
    routine."modelId", routine."thinkingLevel", routine."watch", routine."watchState", routine."lastRunAt",
    routine."nextRunAt", routine."endsAt", routine."createdAt", routine."updatedAt""#;

impl Routine {
    fn read(row: &Row) -> Result<Self, Error> {
        let json = |index| {
            let value: Option<serde_json::Value> = row.try_get(index)?;
            Ok::<_, Error>(value.map_or(Value::Null, Value::from))
        };
        Ok(Self {
            id: row.try_get(0)?,
            space_id: row.try_get(1)?,
            bot_id: row.try_get(2)?,
            user_id: row.try_get(3)?,
            thread_id: row.try_get(4)?,
            member_user_id: row.try_get(5)?,
            name: row.try_get(6)?,
            prompt: row.try_get(7)?,
            crons: row.try_get(8)?,
            timezone: row.try_get(9)?,
            active: row.try_get(10)?,
            notify: row.try_get(11)?,
            in_chat: row.try_get(12)?,
            to_messaging_app: row.try_get(13)?,
            remembers: row.try_get(14)?,
            computer_prompt: row.try_get(15)?,
            webhook: row.try_get(16)?,
            git: row.try_get(17)?,
            chat: row.try_get(18)?,
            senders: row.try_get(19)?,
            filters: json(20)?,
            subscriptions: json(21)?,
            provider: row.try_get(22)?,
            model: row.try_get(23)?,
            thinking: row.try_get(24)?,
            watch: json(25)?,
            watched: json(26)?,
            last_run: row.try_get(27)?,
            next_run: row.try_get(28)?,
            ends: row.try_get(29)?,
            created: row.try_get(30)?,
            updated: row.try_get(31)?,
        })
    }

    /// One the member may see, by its id. `bot` narrows it by the bot it is for.
    pub async fn find(call: &Call, id: &str, bot: &str) -> Result<Option<Self>, Error> {
        let sql = format!(
            r#"SELECT {COLUMNS} FROM "routines" AS routine
            WHERE routine."id" = $1 AND routine."spaceId" = $2 AND {} {bot}"#,
            visible("$3")
        );
        let params: [&dyn Param; 3] = [&id, &call.actor.space_id, &call.actor.user_id];
        let row = call.db.first(&sql, &params).await?;
        row.as_ref().map(Self::read).transpose()
    }

    /// Those of these bots that the member may see.
    pub async fn of(call: &Call, bots: &[String]) -> Result<Vec<Self>, Error> {
        let sql = format!(
            r#"SELECT {COLUMNS} FROM "routines" AS routine
            WHERE routine."botId" = ANY($1) AND routine."spaceId" = $2 AND {}"#,
            visible("$3")
        );
        let params: [&dyn Param; 3] = [&bots, &call.actor.space_id, &call.actor.user_id];
        let rows = call.db.rows(&sql, &params).await?;
        rows.iter().map(Self::read).collect()
    }
}

/// Which `routine` a member may see: their own private ones, any of a shared bot, any they made and
/// any of a group. The parameter holds their id.
pub fn visible(user: &str) -> String {
    format!(
        r#"(routine."memberUserId" = {user} OR (routine."memberUserId" IS NULL AND (routine."userId" = {user}
            OR EXISTS (SELECT 1 FROM "bots" WHERE "id" = routine."botId" AND "conversationMode" = 'shared')
            OR EXISTS (SELECT 1 FROM "threads" WHERE "id" = routine."threadId" AND "groupId" IS NOT NULL))))"#
    )
}

/// What a routine takes from its bot.
pub struct Owner {
    pub id: String,
    pub user_id: String,
    /// Whether each member has their own chat with it.
    pub private: bool,
    /// The chat the member has with it.
    pub thread: Option<String>,
    /// Whether it may use its owner's own computer.
    pub uses_computer: bool,
}

const COMPUTER: &str = "user_computer_shell";

impl Owner {
    /// The bot, for a member who may use it.
    pub async fn get(call: &Call, bot_id: &str) -> Result<Self, Error> {
        let bot = bots::get(call, bot_id).await?;
        let sql = r#"SELECT CASE WHEN $2 THEN (SELECT "id" FROM "threads" WHERE "memberBotId" = $1 AND "memberUserId" = $3)
                ELSE (SELECT "id" FROM "threads" WHERE "botId" = $1) END, $4 <> ALL("disabledBuiltinTools")
            FROM "bots" WHERE "id" = $1"#;
        let params: [&dyn Param; 4] = [&bot_id, &bot.private, &call.actor.user_id, &COMPUTER];
        let row = call.db.first(sql, &params).await?.ok_or(Error::Missing)?;
        Ok(Self {
            id: bot.id,
            user_id: bot.user_id,
            private: bot.private,
            thread: row.try_get(0)?,
            uses_computer: row.try_get(1)?,
        })
    }
}

/// Refuses a member who may not change the bot's routines. That each has their own chat with it
/// keeps nobody from having routines of their own.
pub async fn assert_changeable(call: &Call, bot_id: &str) -> Result<(), Error> {
    let bot = Control::read(&call.db, &call.actor, bot_id).await?.shared();
    bots::assert_can_change(&call.db, &call.actor, bot_id, &bot).await
}

fn not_found() -> Error {
    Refused::new("NOT_FOUND", 404, "Not Found").into()
}

fn bad(message: impl Into<String>) -> Error {
    ClientError::new(Kind::BadRequest, message).into()
}

fn forbidden(message: &str) -> Error {
    ClientError::new(Kind::Forbidden, message).into()
}

/// Since when the member has a computer of their own here, if they do.
async fn has_computer(call: &Call, user_id: &str) -> Result<bool, Error> {
    if !call.services.site.user_devices {
        return Ok(false);
    }
    let system = call.services.db.system("find a user's paired device");
    let sql = r#"SELECT 1 FROM "user_devices"
        WHERE "userId" = $1 AND "kind" = 'computer' AND "revokedAt" IS NULL LIMIT 1"#;
    Ok(system.first(sql, &[&user_id]).await?.is_some())
}

/// Refuses an email trigger where the server receives no mail or the bot has no address.
async fn assert_mail(call: &Call, bot_id: &str) -> Result<(), Error> {
    if call.services.site.mail_domain.is_none() {
        return Err(bad("This server doesn't receive email."));
    }
    let sql = r#"SELECT 1 FROM "bot_email_addresses" WHERE "botId" = $1"#;
    let address = call.db.first(sql, &[&bot_id]).await?;
    let missing = || bad("Choose an email address for this bot first.");
    address.map(|_| ()).ok_or_else(missing)
}

fn job(routine: &str) -> String {
    format!("routine:{routine}")
}

/// Asks for the routine's next run, in place of the one asked for before.
pub async fn wake(services: &Services, routine: &str, at: Timestamp) -> Result<(), DatabaseError> {
    let system = services.db.system("wake a routine");
    let tx = system.begin(Options::default()).await?;
    wake_in(&tx, routine, at).await?;
    tx.commit().await
}

/// The same with what else a transaction changes.
async fn wake_in(tx: &Transaction, routine: &str, at: Timestamp) -> Result<(), DatabaseError> {
    let payload: Map<String, serde_json::Value> = [
        ("routineId".into(), routine.into()),
        ("scheduledFor".into(), at.iso().into()),
    ]
    .into_iter()
    .collect();
    let key = job(routine);
    jobs::enqueue(tx, Job::new("routine.wakeup", payload, &key, at)).await
}

/// Takes back the run that waits, if one does.
pub async fn forget(services: &Services, routine: &str) -> Result<(), DatabaseError> {
    let system = services.db.system("take back a routine's run");
    let tx = system.begin(Options::default()).await?;
    jobs::cancel(&tx, &job(routine)).await?;
    tx.commit().await
}
