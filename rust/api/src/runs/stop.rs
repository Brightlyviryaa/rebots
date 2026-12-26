//! Ends work that is under way. Mirrors `packages/db/src/runs/cancel-runs.ts`,
//! `packages/adapters/src/runs/lifecycle/thread-stop.ts` and what
//! `packages/adapters/src/tasks/background-helpers.ts` does about a helper that was stopped.

use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::logging::Level;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::ended;
use crate::roster::ACTIVE;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::asks::{asks_approval, is_open};
use crate::threads::blocks::{kind, present};
use crate::threads::messages::Reader;
use crate::threads::write::Row as Message;
use crate::threads::{Event, Note, append, append_after_end, hold, locking, note};

/// Says in the chat that a message ended the work.
const STOPPED: &str = "Stopped. Anything already done stays done.";
/// What the card of a helper that was stopped says it came to.
const RESULT: &str = "stopped";

/// Which work is to end: what is all that is given here.
#[derive(Clone, Copy, Default)]
pub struct Which<'a> {
    /// Of these chats, with the helpers that bots started there, which work in chats of their own.
    pub chats: Option<&'a [String]>,
    pub bots: Option<&'a [String]>,
    /// The helper with this card.
    pub card: Option<&'a str>,
    /// This run of this routine.
    pub routine: Option<(&'a str, &'a str)>,
    /// What goes on in this Space as this person.
    pub person: Option<(&'a str, &'a str)>,
}

/// Whether `run` is work of one of the chats the parameter holds.
pub fn of_chats(chats: &str) -> String {
    format!(
        r#"(run."threadId" = ANY({chats}) OR run."trigger" = 'helper' AND EXISTS (SELECT 1 FROM "messages" AS source
            WHERE source."id" = run."sourceMessageId" AND source."threadId" = ANY({chats})))"#
    )
}

/// A run that was ended here.
pub struct Run {
    pub id: String,
    task: String,
    pub bot: String,
    pub thread: String,
    trigger: String,
    /// The message it began with.
    source: Option<String>,
    /// The routine it is of, and its name.
    routine: Option<(String, String)>,
    created: Timestamp,
}

impl Run {
    fn is_helper(&self) -> bool {
        self.trigger == "helper"
    }

    /// The routine that started it.
    fn routine(&self) -> Option<&(String, String)> {
        let routine = self.routine.as_ref()?;
        (self.trigger == "routine" && !routine.1.is_empty()).then_some(routine)
    }
}

/// Marks the runs as cancelled, and drops what they kept to go on with. `releases` also takes them
/// from the worker that has them.
async fn mark(
    call: &Call,
    tx: &Transaction,
    which: Which<'_>,
    now: Timestamp,
    releases: bool,
) -> Result<Vec<Run>, Error> {
    let of_chats = of_chats("$2");
    let sql = format!(
        r#"UPDATE "runs" AS run SET "status" = 'cancelled', "completedAt" = $1, "updatedAt" = $1,
            "leaseOwner" = CASE WHEN $7 THEN NULL ELSE run."leaseOwner" END,
            "leaseExpiresAt" = CASE WHEN $7 THEN NULL ELSE run."leaseExpiresAt" END
        WHERE run."status" IN {ACTIVE} AND ($2::text[] IS NULL OR {of_chats})
            AND ($3::text[] IS NULL OR run."botId" = ANY($3)) AND ($4::text IS NULL
                OR run."trigger" = 'helper' AND run."sourceMessageId" = $4)
            AND ($5::text IS NULL OR run."id" = $5 AND run."routineId" = $6)
            AND ($8::text IS NULL OR run."spaceId" = $8 AND run."userId" = $9)
        RETURNING run."id", run."taskId", run."botId", run."threadId", run."trigger", run."sourceMessageId",
            run."routineId", (SELECT "name" FROM "routines" WHERE "id" = run."routineId"), run."createdAt""#
    );
    let (run, routine) = which.routine.unzip();
    let (space, person) = which.person.unzip();
    let Which {
        chats, bots, card, ..
    } = which;
    let params: [&dyn Param; 9] = [
        &now, &chats, &bots, &card, &run, &routine, &releases, &space, &person,
    ];
    let mut runs = Vec::new();
    for row in tx.rows(&sql, &params).await? {
        let routine: Option<String> = row.try_get(6)?;
        runs.push(Run {
            id: row.try_get(0)?,
            task: row.try_get(1)?,
            bot: row.try_get(2)?,
            thread: row.try_get(3)?,
            trigger: row.try_get(4)?,
            source: row.try_get(5)?,
            routine: routine.zip(row.try_get(7)?),
            created: row.try_get(8)?,
        });
    }
    // As they began.
    runs.sort_by(|one, two| (one.created, &one.id).cmp(&(two.created, &two.id)));
    ended::clear(call, tx, &ids(&runs)).await?;
    Ok(runs)
}

pub fn ids(runs: &[Run]) -> Vec<String> {
    runs.iter().map(|run| run.id.clone()).collect()
}

/// Ends the work, with its attempts and tasks. One that finished meanwhile keeps what it came to.
pub async fn end(
    call: &Call,
    tx: &Transaction,
    which: Which<'_>,
    now: Timestamp,
) -> Result<Vec<Run>, Error> {
    let runs = mark(call, tx, which, now, true).await?;
    if runs.is_empty() {
        return Ok(runs);
    }
    let sql = r#"UPDATE "attempts" SET "status" = 'cancelled', "finishedAt" = $2
        WHERE "runId" = ANY($1) AND "status" = 'running'"#;
    tx.execute(sql, &[&ids(&runs), &now]).await?;
    let tasks: Vec<String> = runs.iter().map(|run| run.task.clone()).collect();
    let sql = r#"UPDATE "tasks" SET "status" = 'cancelled', "updatedAt" = $2 WHERE "id" = ANY($1)"#;
    tx.execute(sql, &[&tasks, &now]).await?;
    Ok(runs)
}

/// Passes the request on where one of these runs has work on a computer, which only the TypeScript
/// API can stop. Called once they are marked, so that none takes a computer any more.
pub async fn assert_off_computers(tx: &Transaction, runs: &[String]) -> Result<(), Error> {
    if runs.is_empty() {
        return Ok(());
    }
    let sql = r#"SELECT 1 FROM "computer_execution_leases" AS lease
        JOIN "computers" AS computer ON computer."id" = lease."computerId"
        WHERE lease."runId" = ANY($1) AND computer."providerRef" <> '' LIMIT 1"#;
    match tx.first(sql, &[&runs]).await? {
        Some(_) => Err(Error::Elsewhere),
        None => Ok(()),
    }
}

/// Lets other runs have the computers of these. The rows stay, so that whoever takes one next
/// counts on from them.
pub async fn release_computers(db: &impl Queries, runs: &[String]) -> Result<(), Error> {
    let sql = r#"UPDATE "computer_execution_leases" SET "expiresAt" = $2, "updatedAt" = $3 WHERE "runId" = ANY($1)"#;
    if !runs.is_empty() {
        db.execute(sql, &[&runs, &Timestamp(0), &Timestamp::now()])
            .await?;
    }
    Ok(())
}

/// Drops the events that only told how these runs went on.
pub async fn forget_progress(tx: &Transaction, runs: &[String]) -> Result<(), Error> {
    let sql = r#"DELETE FROM "events" WHERE "runId" = ANY($1) AND ("type" = 'thread.progress' OR "type" = 'thread.meta'
        AND "payload" IN ('{"activity":{"thinking":true}}'::jsonb, '{"activity":{"thinking":false}}'::jsonb))"#;
    if !runs.is_empty() {
        tx.execute(sql, &[&runs]).await?;
    }
    Ok(())
}

/// What of a chat's work a member stops.
#[derive(Clone, Copy)]
pub enum Part<'a> {
    /// All of it, and what these bots were still to be told. The chat hears of it from the bot
    /// named beside them, where a message asked for it.
    All(&'a [String], Option<&'a str>),
    /// The helper with this card.
    Helper(&'a str),
    /// This run of this routine.
    Routine(&'a str, &'a str),
}

/// Work of a chat that was stopped.
pub struct Stopped {
    pub thread: String,
    runs: Vec<Run>,
    /// The chat's newest event about it.
    event: Option<i32>,
}

/// Stops work of a chat in the caller's transaction. [`Stopped::finish`] follows once that is
/// committed.
pub async fn stop(
    call: &Call,
    tx: &Transaction,
    thread: &str,
    part: Part<'_>,
) -> Result<Stopped, Error> {
    hold(tx, thread).await?;
    let chats = [thread.to_owned()];
    let which = Which {
        chats: Some(&chats),
        ..Which::default()
    };
    let now = Timestamp::now();
    let runs = match part {
        Part::Routine(run, routine) => {
            let routine = Some((run, routine));
            end(call, tx, Which { routine, ..which }, now).await?
        }
        // Whoever works on these gives them up itself.
        Part::Helper(card) => {
            let card = Some(card);
            mark(call, tx, Which { card, ..which }, now, false).await?
        }
        Part::All(bots, _) => {
            let runs = mark(call, tx, which, now, false).await?;
            let sql = r#"DELETE FROM "steering_messages" AS told USING "messages" AS message
                WHERE told."botId" = ANY($1) AND message."id" = told."messageId" AND message."threadId" = $2"#;
            tx.execute(sql, &[&bots, &thread]).await?;
            runs
        }
    };
    let ended = ids(&runs);
    assert_off_computers(tx, &ended).await?;
    let mut event = None;
    // A helper works in a chat of its own. Here it would read as if the bot had stopped, and its
    // card says so already.
    for run in runs.iter().filter(|run| run.thread == thread) {
        event = Some(cancelled(call, tx, run, now).await?);
    }
    let mut said: IndexMap<&str, (&str, String)> = IndexMap::new();
    for run in &runs {
        if let Some((routine, name)) = run.routine() {
            said.insert(
                routine,
                (&run.bot, format!("Stopped the routine \"{name}\".")),
            );
        }
    }
    let mut said: Vec<_> = said.into_values().collect();
    if let Part::All(_, Some(bot)) = part
        && runs.iter().any(|run| run.routine().is_none())
    {
        said.push((bot, STOPPED.to_owned()));
    }
    for (bot, text) in said {
        event = Some(say(call, tx, thread, bot, &text).await?);
    }
    forget_progress(tx, &ended).await?;
    Ok(Stopped {
        thread: thread.to_owned(),
        runs,
        event,
    })
}

/// Says in the run's chat that it ended. The event also takes the place of those that told how it
/// went on, so that nobody who read them takes what comes next for old.
pub async fn cancelled(
    call: &Call,
    tx: &Transaction,
    run: &Run,
    at: Timestamp,
) -> Result<i32, Error> {
    let event = Event {
        space_id: &call.actor.space_id,
        thread_id: &run.thread,
        bot_id: &run.bot,
        run_id: Some(&run.id),
        kind: "run.cancelled",
        payload: present([
            ("trigger", run.trigger.as_str().into()),
            ("runCreatedAt", run.created.iso().into()),
            ("completedAt", at.iso().into()),
        ]),
    };
    append(&call.services.db, tx, event).await
}

async fn say(
    call: &Call,
    tx: &Transaction,
    thread: &str,
    bot: &str,
    text: &str,
) -> Result<i32, Error> {
    let block = present([("kind", "meta".into()), ("text", text.into())]);
    let blocks = Value::from(vec![Value::from(block)]);
    let said = Note {
        thread_id: thread,
        bot_id: Some(bot),
        role: "system",
        unread: false,
        blocks: blocks.clone(),
    };
    let id = note(&call.services.db, tx, said).await?;
    let event = Event {
        space_id: &call.actor.space_id,
        thread_id: thread,
        bot_id: bot,
        run_id: None,
        kind: "thread.message.created",
        payload: present([
            ("messageId", id.into()),
            ("role", "system".into()),
            ("blocks", blocks),
        ]),
    };
    append(&call.services.db, tx, event).await
}

impl Stopped {
    /// Tells everyone, settles the cards of the helpers that were stopped, and lets others have the
    /// computers.
    pub async fn finish(self, call: &Call) -> Result<(), Error> {
        let signals = &call.services.signals;
        if let Some(event) = self.event {
            signals.thread_changed(&self.thread, event);
        }
        if !self.runs.is_empty() {
            signals.space_changed(&call.actor.space_id, "runs");
        }
        for run in self.runs.iter().filter(|run| run.is_helper()) {
            if let Err(error) = settle(call, run).await {
                let (failure, log) = (error.into_failure(), &call.services.log);
                log.emit(Level::Error, "stopped helper card", Some(&failure), &[]);
            }
        }
        release_computers(&call.db, &ids(&self.runs)).await
    }
}

/// Stops work of a chat on its own.
pub async fn stop_now(call: &Call, thread: &str, part: Part<'_>) -> Result<(), Error> {
    let tx = call.db.begin(locking()).await?;
    let stopped = stop(call, &tx, thread, part).await?;
    tx.commit().await?;
    stopped.finish(call).await
}

/// Settles the card of a helper that was stopped, once.
async fn settle(call: &Call, run: &Run) -> Result<(), Error> {
    // Read first, so that the chat is held before any other row.
    let thread = match &run.source {
        Some(card) => {
            let sql = r#"SELECT "threadId" FROM "messages" WHERE "id" = $1"#;
            let row = call.db.first(sql, &[card]).await?;
            row.map(|row| row.try_get::<_, String>(0)).transpose()?
        }
        None => None,
    };
    let tx = call.db.begin(locking()).await?;
    if let Some(thread) = &thread {
        hold(&tx, thread).await?;
    }
    let sql = r#"UPDATE "runs" SET "botOutcomeReturnedAt" = $2, "updatedAt" = $2 WHERE "id" = $1 AND "trigger" = 'helper'
        AND "status" IN ('completed', 'failed', 'cancelled') AND "botOutcomeReturnedAt" IS NULL"#;
    let is_first = tx.execute(sql, &[&run.id, &Timestamp::now()]).await? == 1;
    let place = thread.as_deref().zip(run.source.as_deref());
    let event = match place.filter(|_| is_first) {
        Some((thread, card)) => settle_card(call, &tx, run, thread, card).await?,
        None => None,
    };
    tx.commit().await?;
    if let (Some(thread), Some(event)) = (thread, event) {
        call.services.signals.thread_changed(&thread, event);
    }
    Ok(())
}

async fn settle_card(
    call: &Call,
    tx: &Transaction,
    run: &Run,
    thread: &str,
    card: &str,
) -> Result<Option<i32>, Error> {
    let reader = Reader::of(call, thread);
    let found = Message::all(tx, &reader, r#"m."id" = $2"#, &[&card]).await?;
    let is_card = |block: &&Value| kind(block) == Some("subagent");
    let found = found.into_iter().next();
    // The chat may have been cleared since.
    let Some((message, helper)) = found.and_then(|message| {
        let blocks = message.blocks(&reader).all;
        let helper = blocks.iter().find(is_card)?.clone();
        Some((message, helper))
    }) else {
        return Ok(None);
    };
    let space = &call.actor.space_id;
    let db = &call.services.db;
    let place = (space.as_str(), thread, run.bot.as_str());
    let updated = "thread.message.updated";
    let of_run = r#"m."runId" = $2 AND m."role" = 'bot'"#;
    for asked in Message::all(tx, &reader, of_run, &[&run.id]).await? {
        let id = asked.id.clone();
        let denied = |_, block: &Value| {
            let is_open = is_open(block) && asks_approval(block);
            is_open.then(|| with(block, &[("status", "answered"), ("answer", "deny")]))
        };
        if let Some(blocks) = asked.change(tx, &reader, denied).await? {
            let event = Event::of_message(place, updated, (&id, blocks));
            let run_id = Some(run.id.as_str());
            append_after_end(db, tx, Event { run_id, ..event }).await?;
        }
    }
    let mut left = Some(helper);
    let settled = |_, block: &Value| {
        // The first of them is the helper's.
        let helper = left.take_if(|_| kind(block) == Some("subagent"))?;
        Some(with(&helper, &[("status", "failed"), ("result", RESULT)]))
    };
    let Some(blocks) = message.change(tx, &reader, settled).await? else {
        return Ok(None);
    };
    let event = Event::of_message(place, updated, (card, blocks));
    Ok(Some(append(db, tx, event).await?))
}

/// The block with these texts, and without how far it was.
fn with(block: &Value, texts: &[(&str, &str)]) -> Value {
    let fields = block.as_object().into_iter().flat_map(Object::iter);
    let kept = fields.filter(|(name, _)| *name != "progress");
    let mut with: Object = kept.map(|(name, value)| (name, value.clone())).collect();
    for (name, text) in texts {
        with.insert(*name, *text);
    }
    with.into()
}
