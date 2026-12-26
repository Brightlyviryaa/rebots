//! Has runs start. Mirrors `packages/adapters/src/runs/wakeups/wake-run.ts` and the handing over in
//! `run-wakeup.ts` beside it.

pub mod continuation;
pub mod ended;
pub mod stop;
pub mod superseded;

use rakazo_core::failure::Failure;
use rakazo_core::logging::Level;
use rakazo_db::columns::Columns;
use rakazo_db::content::models::TASK;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use crate::rpc::Call;
use crate::rpc::error::Error;

/// The states of runs that hold up what comes after them. One that waits for an answer does not.
pub const HOLDING: &str = "('queued', 'leased', 'running', 'waiting_takeover')";
/// What starts runs that do work of their own instead of being part of the conversation.
pub const APART: &str = "('routine', 'webhook', 'created', 'tickets', 'bot_message', 'helper')";
/// Whether a run holds up its chat: one of a routine that works beside the chat does not.
pub const HOLDS_CHAT: &str = r#"NOT (run."trigger" = 'routine' AND EXISTS (SELECT 1 FROM "routines" AS routine
    WHERE routine."id" = run."routineId" AND NOT routine."inChat"))"#;

/// Work for a bot in one of its chats.
pub struct Queued<'a> {
    pub bot: &'a str,
    pub thread: &'a str,
    /// Whose bot it is, as whom the run works.
    pub user: &'a str,
    /// What the run is recorded as started by.
    pub trigger: &'a str,
}

impl Queued<'_> {
    /// Records what the bot is told, and the run that does it, in the actor's Space. The run starts
    /// once that is committed and [`wake`] is told.
    pub async fn record(
        &self,
        call: &Call,
        tx: &Transaction,
        prompt: String,
    ) -> Result<String, Error> {
        let task = self.task(call, tx, prompt, &Columns::default()).await?;
        self.run(call, tx, &task, &Columns::default()).await
    }

    /// Records what the bot is told. `more` holds what further columns are to have.
    pub async fn task(
        &self,
        call: &Call,
        tx: &Transaction,
        prompt: String,
        more: &Columns,
    ) -> Result<String, Error> {
        let (space, id) = (&call.actor.space_id, row_id::create()?);
        let at = RowRef {
            id: &id,
            owner: self.thread,
            space_id: Some(space),
        };
        let content = [("prompt", Content::Text(prompt))];
        let vault = call.services.db.vault();
        let sealed = vault.seal(&TASK, &at, Write::Create, &content).await?;
        let missing = || Failure::new("The prompt was not sealed");
        let prompt = sealed.values.into_iter().next().ok_or_else(missing)?;
        let now = Timestamp::now();
        let mut params: Vec<&dyn Param> = vec![
            &id,
            space,
            &self.bot,
            &self.thread,
            &self.user,
            &prompt,
            &now,
        ];
        let (names, values) = more.added(params.len() + 1);
        params.extend(more.params());
        let sql = format!(
            r#"INSERT INTO "tasks"
                ("id", "spaceId", "botId", "threadId", "userId", "prompt", "status", "createdAt", "updatedAt"{names})
            VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $7{values})"#
        );
        tx.execute(&sql, &params).await?;
        Ok(id)
    }

    /// Records the run of a task, with further columns.
    pub async fn run(
        &self,
        call: &Call,
        tx: &Transaction,
        task: &str,
        more: &Columns,
    ) -> Result<String, Error> {
        let (space, id) = (&call.actor.space_id, row_id::create()?);
        let now = Timestamp::now();
        let mut params: Vec<&dyn Param> = vec![
            &id,
            space,
            &self.bot,
            &self.thread,
            &task,
            &self.user,
            &self.trigger,
            &now,
        ];
        let (names, values) = more.added(params.len() + 1);
        params.extend(more.params());
        let sql = format!(
            r#"INSERT INTO "runs" ("id", "spaceId", "botId", "threadId", "taskId", "userId", "status",
                "trigger", "createdAt", "updatedAt"{names})
            VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $8, $8{values})"#
        );
        tx.execute(&sql, &params).await?;
        Ok(id)
    }
}

/// Starts a committed run now: a worker takes it as soon as it is told. The row says when the run
/// is due and workers also look for what they missed, so a run that cannot be announced does not
/// fail what recorded it.
pub async fn wake(call: &Call, run_id: &str) {
    let sql = r#"UPDATE "runs" SET "wakeAt" = $2, "updatedAt" = $2 WHERE "id" = $1 AND "status" = 'queued'
        AND "checkpoint" IS DISTINCT FROM 'quota'"#;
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
        call.services.signals.run_ready(row.try_get(0)?);
    }
    Ok(())
}
