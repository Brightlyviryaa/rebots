//! A chat as it opens. Mirrors `apps/api/src/threads/thread-snapshot.ts`.

use std::collections::HashSet;
use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_core::runs::errors::shown;
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::EVENT;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::blocks::{kind, present};
use super::live;
use super::messages::Reader;
use super::pages::{self, Asked, Page};
use super::retry::{self, Ended};
use super::target::{Chat, Target};
use crate::bots::Bot;
use crate::computers::{Computer, status};
use crate::roster::groups::{Member, shown_members};
use crate::roster::{ACTIVE, active_runs};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Messages a chat opens with.
const SIZE: usize = 40;
const BUDGET: Duration = Duration::from_secs(15);

const COLUMNS: &str = r#"run."id", run."userId", run."botId", run."threadId", run."taskId", run."status",
    run."trigger", run."routineId", run."modelProvider", run."modelId", run."error", run."startedAt",
    run."completedAt", run."createdAt", run."updatedAt", run."sourceMessageId", run."retryOfRunId""#;
/// The routine is told of runs that go on.
const WITH_ROUTINE: &str =
    r#""runs" AS run LEFT JOIN "routines" AS routine ON routine."id" = run."routineId""#;

struct Run {
    id: String,
    user: String,
    bot: String,
    thread: String,
    task: String,
    status: String,
    trigger: String,
    routine: Option<String>,
    routine_name: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    error: Option<String>,
    started: Option<Timestamp>,
    completed: Option<Timestamp>,
    created: Timestamp,
    updated: Timestamp,
    source: Option<String>,
    retry_of: Option<String>,
}

impl Run {
    fn read(row: &Row, routine: bool) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            user: row.try_get(1)?,
            bot: row.try_get(2)?,
            thread: row.try_get(3)?,
            task: row.try_get(4)?,
            status: row.try_get(5)?,
            trigger: row.try_get(6)?,
            routine: row.try_get(7)?,
            provider: row.try_get(8)?,
            model: row.try_get(9)?,
            error: row.try_get(10)?,
            started: row.try_get(11)?,
            completed: row.try_get(12)?,
            created: row.try_get(13)?,
            updated: row.try_get(14)?,
            source: row.try_get(15)?,
            retry_of: row.try_get(16)?,
            routine_name: match routine {
                true => row.try_get(17)?,
                false => None,
            },
        })
    }

    /// The runs a statement over `COLUMNS` and the routine's name answers.
    async fn active(
        tx: &Transaction,
        condition: &str,
        params: &[&dyn Param],
    ) -> Result<Vec<Self>, Error> {
        let sql =
            format!(r#"SELECT {COLUMNS}, routine."name" FROM {WITH_ROUTINE} WHERE {condition}"#);
        let rows = tx.rows(&sql, params).await?;
        rows.iter().map(|row| Self::read(row, true)).collect()
    }

    fn waits(&self) -> bool {
        matches!(self.status.as_str(), "waiting_input" | "waiting_takeover")
    }

    fn shown(&self) -> Object {
        let when = |at: Option<Timestamp>| Value::from(at.map(|at| at.iso()));
        // A huge stored error is cut as the live event of the failure is.
        let error = match self.status.as_str() {
            "failed" => shown(self.error.as_deref(), Timestamp::now().0),
            _ => self.error.clone(),
        };
        let name = self.routine_name.clone();
        present([
            ("id", self.id.as_str().into()),
            ("userId", self.user.as_str().into()),
            ("botId", self.bot.as_str().into()),
            ("threadId", self.thread.as_str().into()),
            ("taskId", self.task.as_str().into()),
            ("status", self.status.as_str().into()),
            ("trigger", self.trigger.as_str().into()),
            ("routineId", self.routine.clone().into()),
            ("routineName", name.map_or(Value::Undefined, Value::from)),
            ("modelProvider", self.provider.clone().into()),
            ("modelId", self.model.clone().into()),
            ("error", error.into()),
            ("startedAt", when(self.started)),
            ("completedAt", when(self.completed)),
            ("createdAt", self.created.iso().into()),
        ])
    }

    /// The same, with whether its reader can have the reply again.
    async fn ended(&self, tx: &Transaction, reader: &Reader<'_>) -> Result<Object, Error> {
        let run = Ended {
            id: &self.id,
            bot: &self.bot,
            user: &self.user,
            status: &self.status,
            trigger: &self.trigger,
            source: self.source.as_deref(),
        };
        let mut shown = self.shown();
        if retry::is_open(tx, reader, &run).await? {
            shown.insert("retryable", true);
        }
        Ok(shown)
    }
}

/// The runs of a chat that go on, newest first, with helpers that wait for its answer. Work bots do
/// in the background shows only while it waits for a person.
async fn active(tx: &Transaction, thread: &str, bot: Option<&str>) -> Result<Vec<Run>, Error> {
    let hidden = match bot {
        Some(_) => "('tickets')",
        None => "('bot_message', 'tickets')",
    };
    let condition = format!(
        r#"run."status" IN {ACTIVE} AND ($2::text IS NULL OR run."botId" = $2)
            AND (run."trigger" NOT IN {hidden} OR run."status" IN ('waiting_input', 'waiting_takeover'))
            AND (run."threadId" = $1 OR (run."trigger" = 'helper' AND run."status" = 'waiting_input' AND EXISTS (
                SELECT 1 FROM "messages" AS source WHERE source."id" = run."sourceMessageId" AND source."threadId" = $1)))
        ORDER BY run."createdAt" DESC, run."id" DESC"#
    );
    Run::active(tx, &condition, &[&thread, &bot]).await
}

/// Helpers that work in the background and asked something on a card of this chat, so that it can
/// be answered. They never are what the chat itself is doing.
async fn helpers(
    tx: &Transaction,
    thread: &str,
    messages: &[Value],
    known: &[Run],
) -> Result<Vec<Run>, Error> {
    let asks = |block: &Value| {
        kind(block) == Some("tool_question") && block.at("status").as_str() == Some("pending")
    };
    let asking = messages.iter().filter_map(|message| {
        let run = message.at("runId").as_str().filter(|run| !run.is_empty())?;
        let blocks = message.at("blocks").as_array().unwrap_or_default();
        let is_new = !known.iter().any(|known| known.id == run);
        (is_new && blocks.iter().any(asks)).then(|| run.to_owned())
    });
    let asking: Vec<String> = asking.collect();
    if asking.is_empty() {
        return Ok(Vec::new());
    }
    let condition = r#"run."id" = ANY($2) AND run."trigger" = 'helper' AND run."status" = 'running'
        AND EXISTS (SELECT 1 FROM "messages" AS source WHERE source."id" = run."sourceMessageId" AND source."threadId" = $1)"#;
    Run::active(tx, condition, &[&thread, &asking]).await
}

/// The chat's messages, with those that stand for what the runs are doing now.
async fn with_live(
    tx: &Transaction,
    reader: &Reader<'_>,
    mut messages: Vec<Value>,
    runs: &[Run],
    follows: impl Fn(&Run) -> bool,
) -> Result<Vec<Value>, Error> {
    let followed = runs.iter().filter(|run| follows(run));
    let followed = followed.map(|run| run.id.clone());
    let followed: Vec<String> = followed.collect();
    if followed.is_empty() {
        return Ok(messages);
    }
    let kinds: Vec<String> = live::KINDS.map(str::to_owned).into();
    let sql = r#"SELECT "id", "seq", "type", "payload", "botId", "runId", "createdAt" FROM "events"
        WHERE "threadId" = $1 AND "runId" = ANY($2) AND "type" = ANY($3) ORDER BY "seq""#;
    let params: [&dyn Param; 3] = [&reader.thread, &followed, &kinds];
    let vault = reader.services.db.vault();
    let mut events = Vec::new();
    for row in tx.rows(sql, &params).await? {
        let id: String = row.try_get(0)?;
        let at = RowRef {
            id: &id,
            owner: reader.thread,
            space_id: Some(reader.space),
        };
        let payload = vault.open_json(&EVENT, &at, "payload", row.try_get(3)?);
        events.push(live::Event {
            seq: row.try_get(1)?,
            kind: row.try_get(2)?,
            payload: payload.await?.into(),
            bot: row.try_get(4)?,
            run: row.try_get(5)?,
            created: row.try_get(6)?,
        });
    }
    let running = runs.iter().filter(|run| run.status == "running");
    let running: HashSet<&str> = running.map(|run| run.id.as_str()).collect();
    let is_running = |run: &str| running.contains(run);
    let live = live::messages(reader.thread, events, is_running, &messages);
    messages.extend(live);
    Ok(messages)
}

/// What a bot's chat itself is doing: a run that waits for someone to take over, then one that works.
fn primary(runs: &[Run]) -> Option<&Run> {
    let first = |status: &str| runs.iter().find(|run| run.status == status);
    let run = first("waiting_takeover").or_else(|| first("running"));
    run.or_else(|| first("leased")).or(runs.first())
}

fn all(runs: &[Run]) -> Value {
    let runs = runs.iter().map(|run| Value::from(run.shown()));
    runs.collect::<Vec<_>>().into()
}

async fn of_bot(
    tx: &Transaction,
    reader: &Reader<'_>,
    bot: &Bot,
    page: Page,
) -> Result<Object, Error> {
    let mut runs = active(tx, reader.thread, Some(&bot.id)).await?;
    // Only the newest run that ended tells of a failure, or an old one would come back.
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "runs" AS run WHERE run."botId" = $1 AND run."threadId" = $2
            AND run."trigger" <> 'tickets' AND run."status" IN ('failed', 'completed', 'cancelled')
        ORDER BY run."createdAt" DESC, run."id" DESC LIMIT 1"#
    );
    let ended = tx.first(&sql, &[&bot.id, &reader.thread]).await?;
    let ended = ended.map(|row| Run::read(&row, false)).transpose()?;
    let failure = ended.filter(|run| run.status == "failed");
    let now = primary(&runs);
    // A question can wait for days, and must not hide a later reply's failure. Its run may be older
    // than the question, so what counts is when it began to wait.
    let is_newer = |failure: &&Run| {
        now.is_none_or(|run| {
            let failed = failure.completed.unwrap_or(failure.created);
            run.status == "waiting_input" && failed > run.updated
        })
    };
    let run = match failure.as_ref().filter(is_newer).or(now) {
        Some(run) => run.ended(tx, reader).await?.into(),
        None => Value::Null,
    };
    let computer = match bot.private {
        true => Computer::of_member(tx, &bot.id, reader.viewer).await?,
        false => Computer::of_bot(tx, &bot.id).await?,
    };
    let computer = computer.as_ref();
    let work = status::work(tx, computer, &bot.id).await?;
    let shared = !bot.private && is_shared(tx, reader.space).await?;
    let asking = helpers(tx, reader.thread, &page.messages, &runs).await?;
    let of_people = |run: &Run| run.trigger != "bot_message";
    let messages = with_live(tx, reader, page.messages, &runs, of_people).await?;
    runs.extend(asking);
    let services = reader.services;
    let named = (bot.id.as_str(), bot.name.as_str());
    let computer = status::shown(services, named, computer, &work, shared, reader.viewer);
    Ok(present([
        ("botId", bot.id.as_str().into()),
        ("messages", messages.into()),
        ("olderCursor", page.older.into()),
        ("run", run),
        ("activeRuns", all(&runs)),
        ("computer", computer.into()),
    ]))
}

async fn of_group(
    tx: &Transaction,
    reader: &Reader<'_>,
    (id, name): (&str, &str),
    members: &[Member],
    page: Page,
) -> Result<Object, Error> {
    let mut runs = active(tx, reader.thread, None).await?;
    // A late write must not change which run ended last. Older cancellations have no time of their
    // end, so they count from when they began.
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "runs" AS run
        WHERE run."threadId" = $1 AND run."trigger" NOT IN ('bot_message', 'tickets')
            AND run."status" IN ('failed', 'completed', 'cancelled')
        ORDER BY COALESCE(run."completedAt", run."createdAt") DESC, run."createdAt" DESC, run."id" DESC LIMIT 1"#
    );
    let ended = tx.first(&sql, &[&reader.thread]).await?;
    let ended = ended.map(|row| Run::read(&row, false)).transpose()?;
    let latest = ended.as_ref().map(|run| {
        let completed = run.completed.map(|at| at.iso());
        present([
            ("id", run.id.as_str().into()),
            ("createdAt", run.created.iso().into()),
            ("completedAt", completed.into()),
        ])
    });
    let retried = |failure: &Run| {
        let mut retries = runs.iter().filter_map(|run| run.retry_of.as_deref());
        retries.any(|id| id == failure.id)
    };
    let failure = ended.filter(|run| run.status == "failed" && !retried(run));
    // The last failure shows until a newer run ends, then one that waits for a person before one
    // that works, newest first.
    let headline = || {
        let place = |run: &&Run| (run.waits(), run.created, run.id.clone());
        runs.iter().max_by_key(place)
    };
    let run = match &failure {
        Some(run) if members.iter().any(|member| member.bot == run.bot) => {
            run.ended(tx, reader).await?.into()
        }
        Some(run) => run.shown().into(),
        None => headline().map(Run::shown).map_or(Value::Null, Value::from),
    };
    let bots: Vec<_> = members.iter().map(|member| member.bot.clone()).collect();
    let busy = active_runs(tx, &bots, None).await?;
    let asking = helpers(tx, reader.thread, &page.messages, &runs).await?;
    let messages = with_live(tx, reader, page.messages, &runs, |_| true).await?;
    runs.extend(asking);
    Ok(present([
        ("groupId", id.into()),
        ("groupName", name.into()),
        ("members", shown_members(members, &busy)),
        ("messages", messages.into()),
        ("olderCursor", page.older.into()),
        ("run", run),
        (
            "latestTerminal",
            latest.map_or(Value::Undefined, Value::from),
        ),
        ("activeRuns", all(&runs)),
    ]))
}

async fn is_shared(tx: &Transaction, space: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 LIMIT 2"#;
    Ok(tx.rows(sql, &[&space]).await?.len() > 1)
}

/// The chat, read at one moment. Its row is locked, because a reader passes over every event up to
/// the answer's cursor: a field read before the lock could stay stale.
pub async fn read(call: &Call, target: &Target) -> Result<Object, Error> {
    let options = Options {
        budget: BUDGET,
        ..Options::default()
    };
    let tx = call.db.begin(options).await?;
    let sql = r#"SELECT "id" FROM "threads" WHERE "id" = $1 FOR SHARE"#;
    tx.execute(sql, &[&target.thread]).await?;
    let reader = Reader {
        services: &call.services,
        space: &call.actor.space_id,
        thread: &target.thread,
        viewer: &call.actor.user_id,
    };
    let cursor = target.head(&tx).await?;
    let page = pages::load(&tx, &reader, Asked::default(), SIZE).await?;
    let mut snapshot = match &target.chat {
        Chat::Bot(bot) => of_bot(&tx, &reader, bot, page).await?,
        Chat::Group { id, name, members } => {
            of_group(&tx, &reader, (id, name), members, page).await?
        }
    };
    tx.commit().await?;
    snapshot.insert("threadId", target.thread.as_str());
    snapshot.insert("cursor", cursor);
    Ok(snapshot)
}
