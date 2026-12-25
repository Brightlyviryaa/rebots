//! The first turn of a new bot, in which it greets its maker and asks what it is for. Mirrors
//! `apps/api/src/bots/bot-intro.ts`.

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::names::is_readable;
use rakazo_db::content::models::TASK;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::Queries;
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::intro_prompt::{Survey, prompt};
use crate::models::secret::texts;
use crate::models::setup::Setup;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs;
use crate::threads::locking;

/// The key of the bot that someone's first Space starts with.
const FIRST: &str = "onboarding:first";

/// Has a bot that was just made begin, unless nothing would run it.
pub async fn begin(call: &Call, bot: &Value) -> Result<(), Error> {
    // A script answers in the order it is written, so a turn of its own would take a reply.
    if call.services.site.scripted || Setup::of(call).await?.missing(call) {
        return Ok(());
    }
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let (bot_id, thread) = (given(bot, "id"), given(bot, "threadId"));
    let sql = r#"SELECT person."name", space."name", space."isDefault", space."createdByUserId" = person."id"
        FROM "user" AS person JOIN "spaces" AS space ON space."id" = $2 WHERE person."id" = $1"#;
    let row = call.db.first(sql, &[user, space]).await?;
    let row = row.ok_or(Error::Missing)?;
    let (name, space_name): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let default: bool = row.try_get(2)?;
    let own: Option<bool> = row.try_get(3)?;
    // What someone said of themselves stays out of chats that others read.
    let mut survey = Survey::default();
    if default && own == Some(true) && given(bot, "spawnKey") == FIRST {
        let sql = r#"SELECT "use", "teamSize", "reason" FROM "signup_surveys" WHERE "userId" = $1"#;
        if let Some(row) = call.db.first(sql, &[user]).await? {
            survey = Survey {
                usage: row.try_get(0)?,
                team_size: row.try_get(1)?,
                reason: row.try_get(2)?,
            };
        }
    }
    let name = trim(&name);
    let name = if is_readable(name)? { name } else { "" };
    let space_name = Some(trim(&space_name)).filter(|name| !default && !name.is_empty());
    let disabled = texts(bot.at("disabledBuiltinTools")).unwrap_or_default();
    let prompt = prompt(name, space_name, &disabled, &survey);

    let tx = call.db.begin(locking()).await?;
    // A bot asked for twice with one key is one bot, which greets once.
    let sql = r#"SELECT "id" FROM "threads" WHERE "id" = $1 FOR UPDATE"#;
    tx.rows(sql, &[&thread]).await?;
    let sql = r#"SELECT 1 FROM "runs" WHERE "botId" = $1 LIMIT 1"#;
    if tx.first(sql, &[&bot_id]).await?.is_some() {
        return Ok(());
    }
    let (task, run) = (row_id::create()?, row_id::create()?);
    let at = RowRef {
        id: &task,
        owner: thread,
        space_id: Some(space),
    };
    let content = [("prompt", Content::Text(prompt))];
    let vault = call.services.db.vault();
    let sealed = vault.seal(&TASK, &at, Write::Create, &content).await?;
    let missing = || Failure::new("The prompt was not sealed");
    let prompt = sealed.values.into_iter().next().ok_or_else(missing)?;
    let now = Timestamp::now();
    let sql = r#"INSERT INTO "tasks"
            ("id", "spaceId", "botId", "threadId", "userId", "prompt", "status", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $7)"#;
    let params: [&dyn Param; 7] = [&task, space, &bot_id, &thread, user, &prompt, &now];
    tx.execute(sql, &params).await?;
    let sql = r#"INSERT INTO "runs"
            ("id", "spaceId", "botId", "threadId", "taskId", "userId", "status", "trigger", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, 'queued', 'created', $7, $7)"#;
    let params: [&dyn Param; 7] = [&run, space, &bot_id, &thread, &task, user, &now];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    runs::wake(call, &run).await;
    Ok(())
}
