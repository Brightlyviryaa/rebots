//! Has runs start. Mirrors `packages/adapters/src/runs/wakeups/wake-run.ts` and the handing over in
//! `run-wakeup.ts` beside it.

use rakazo_core::failure::Failure;
use rakazo_core::logging::Level;
use rakazo_db::content::models::TASK;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use crate::rpc::Call;
use crate::rpc::error::Error;

/// Work nobody wrote a message for, which a bot does in one of its chats.
pub struct Queued<'a> {
    pub bot: &'a str,
    pub thread: &'a str,
    /// Whose bot it is, as whom the run works.
    pub user: &'a str,
    /// What the run is recorded as started by.
    pub trigger: &'a str,
    /// What the bot is told.
    pub prompt: String,
}

impl Queued<'_> {
    /// Records the run in the actor's Space. It starts once that is committed and [`wake`] is told.
    pub async fn record(self, call: &Call, tx: &Transaction) -> Result<String, Error> {
        let Self {
            bot,
            thread,
            user,
            trigger,
            prompt,
        } = self;
        let space = &call.actor.space_id;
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
        let params: [&dyn Param; 7] = [&task, space, &bot, &thread, &user, &prompt, &now];
        tx.execute(sql, &params).await?;
        let sql = r#"INSERT INTO "runs" ("id", "spaceId", "botId", "threadId", "taskId", "userId", "status",
                "trigger", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $8, $8)"#;
        let params: [&dyn Param; 8] = [&run, space, &bot, &thread, &task, &user, &trigger, &now];
        tx.execute(sql, &params).await?;
        Ok(run)
    }
}

/// Starts a committed run now: a worker takes it as soon as it is told. The row says when the run
/// is due and workers also look for what they missed, so a run that cannot be announced does not
/// fail what recorded it. A moment the run already waits for stays.
pub async fn wake(call: &Call, run_id: &str) {
    let sql = r#"UPDATE "runs" SET "wakeAt" = $2, "updatedAt" = $2 WHERE "id" = $1 AND "status" = 'queued'
        AND "checkpoint" IS DISTINCT FROM 'quota' AND "wakeAt" IS NULL"#;
    let due = call.db.execute(sql, &[&run_id, &Timestamp::now()]).await;
    if let Err(error) = due {
        let (failure, log) = (Failure::from(error), &call.services.log);
        let run = [("run.id", run_id.into())];
        return log.emit(Level::Error, "run wake failed", Some(&failure), &run);
    }
    call.services.signals.run_ready(run_id);
}

/// Goes on with the member's own runs of a bot that waited for their model to have quota again, now
/// that another one runs. A run whose model was chosen for it keeps waiting.
pub async fn resume_quota(call: &Call, bot_id: &str) -> Result<(), Error> {
    let sql = r#"UPDATE "runs" SET "wakeAt" = $4, "checkpoint" = NULL, "updatedAt" = $4
        WHERE "botId" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "status" = 'queued'
            AND "checkpoint" = 'quota' AND NOT "modelPinned" RETURNING "id""#;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let params: [&dyn Param; 4] = [&bot_id, space, user, &Timestamp::now()];
    for row in call.db.rows(sql, &params).await? {
        wake(call, row.try_get(0)?).await;
    }
    Ok(())
}
