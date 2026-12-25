//! What a Space's bots are doing and lately did. Mirrors `apps/api/src/threads/runs.ts` and
//! `waitingCardMessages` in `packages/db/src/threads/thread-ask-batch.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, one_line, prefix, trim};
use rakazo_core::markdown::plain_text;
use rakazo_core::names::is_readable;
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::TASK;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{space_owner, text};
use crate::bots::visible;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::blocks::{self, Blocks, checked, kind, present};

pub const PROCEDURES: [(&str, Handler); 1] = procedures!["runs/list" => list];

const ACTIVE: [&str; 5] = [
    "queued",
    "leased",
    "running",
    "waiting_input",
    "waiting_takeover",
];
const ENDED: [&str; 3] = ["completed", "failed", "cancelled"];
const WAITING: [&str; 2] = ["waiting_input", "waiting_takeover"];
/// Recent runs shown, each the last of its chat, so that a busy chat leaves room for the others.
const RECENT: i64 = 20;
/// A run's newest messages that may hold the card it waits on.
const SCANNED: i64 = 50;
const SNIPPET: usize = 120;

/// Runs the member may see, whose id, Space and ownership are `$1` to `$3`, in the statuses `$4`
/// and the bots `$5` and groups `$6`, where they are given. Work on tickets belongs on the board,
/// and a helper's shows on its card. Nobody sees another member's private chat, nor a chat the
/// bot's mode now hides.
const SHOWN: &str = r#"run."spaceId" = $2 AND bot."archivedAt" IS NULL
    AND run."trigger" NOT IN ('tickets', 'helper', 'helper_result') AND run."status" = ANY($4)
    AND (thread."memberUserId" IS NULL OR thread."memberUserId" = $1)
    AND (thread."groupId" IS NOT NULL
        OR thread."memberUserId" IS NULL AND bot."conversationMode" <> 'private'
        OR thread."memberUserId" = $1 AND bot."conversationMode" = 'private')
    AND ($5::text[] IS NULL OR thread."groupId" IS NULL AND run."botId" = ANY($5)
        OR thread."groupId" = ANY($6))"#;
const FROM: &str = r#"FROM "runs" AS run JOIN "bots" AS bot ON bot."id" = run."botId"
    JOIN "threads" AS thread ON thread."id" = run."threadId""#;

struct Run {
    id: String,
    bot: String,
    thread: String,
    group: Option<String>,
    status: String,
    trigger: String,
    is_own: bool,
    is_external: bool,
    /// Up to where the member read the chat, where something in it is new to them.
    unread_after: Option<i32>,
}

impl Run {
    fn waits(&self) -> bool {
        WAITING.contains(&self.status.as_str())
    }

    /// Whether open apps alert the member of this run, as the server pushes: only the person whose
    /// run it is hears of a question or a failure, even in a chat they muted. Until they choose, a
    /// chat that is silent by default stays so, unless the routine was told to speak.
    fn alerts(&self, row: &Row) -> Result<bool, Error> {
        let muted: Option<bool> = row.try_get(14)?;
        let muted_by_default = self.group.is_none() && !row.try_get::<_, bool>(15)?;
        if !self.waits() && self.status != "failed" {
            return Ok(!muted.unwrap_or(muted_by_default));
        }
        let routine: Option<bool> = row.try_get(16)?;
        let routine = routine.filter(|_| self.status == "failed");
        let hears = muted.is_some() || !muted_by_default || routine.is_some();
        Ok(self.is_own && routine != Some(false) && hears)
    }
}

fn snippet(text: &str) -> String {
    let line = one_line(text);
    match length(&line) {
        0..=SNIPPET => line,
        _ => format!("{}…", prefix(&line, SNIPPET - 1)),
    }
}

/// What another bot said to start the run, as the first words of it.
fn said(blocks: Option<Vec<Value>>) -> Result<(String, Object), Failure> {
    let blocks = blocks.unwrap_or_default();
    let mut blocks = blocks.iter();
    let Some(message) = blocks.find(|block| kind(block) == Some("bot_message_received")) else {
        let unknown = present([("kind", "unknown".into())]);
        return Ok(("Message from another agent".to_owned(), unknown));
    };
    let name = trim(message.at("fromBotName").as_str().unwrap_or_default());
    let name = if is_readable(name)? { name } else { "" };
    let shown = if name.is_empty() {
        "Another agent"
    } else {
        name
    };
    let intent = message.at("intent").as_str();
    let (kind, label) = match intent {
        Some("result" | "status" | "fyi") => ("update", format!("Update from {shown}")),
        _ => ("request", format!("{shown} asked")),
    };
    // A bot writes Markdown. Its preview is one plain line.
    let words = plain_text(message.at("text").as_str().unwrap_or_default());
    let line = match trim(&words) {
        "" => label,
        _ => format!("{label}: {words}"),
    };
    let message = present([
        ("fromBotName", name.into()),
        ("kind", kind.into()),
        ("text", snippet(&words).into()),
    ]);
    Ok((snippet(&line), message))
}

/// The message with the card each waiting run needs answered, by run.
async fn cards(call: &Call, runs: &[&Run]) -> Result<HashMap<String, (String, i32)>, Error> {
    let mut cards = HashMap::new();
    if runs.is_empty() {
        return Ok(cards);
    }
    let takeovers: HashMap<_, _> = runs
        .iter()
        .map(|run| (run.id.as_str(), run.status == "waiting_takeover"))
        .collect();
    let (ids, threads): (Vec<_>, Vec<_>) = runs
        .iter()
        .map(|run| (run.id.clone(), run.thread.clone()))
        .unzip();
    let sql = r#"SELECT said."id", said."seq", said."runId", said."threadId", said."blocks"
        FROM unnest($1::text[], $2::text[]) AS asked("run", "thread")
        CROSS JOIN LATERAL (
            SELECT * FROM "messages"
            WHERE "threadId" = asked."thread" AND "runId" = asked."run" AND "role" = 'bot'
            ORDER BY "seq" DESC LIMIT $3
        ) AS said ORDER BY said."seq" DESC"#;
    for row in call.db.rows(sql, &[&ids, &threads, &SCANNED]).await? {
        let (id, run, thread): (String, String, String) =
            (row.try_get(0)?, row.try_get(2)?, row.try_get(3)?);
        if cards.contains_key(&run) {
            continue;
        }
        let at = RowRef {
            id: &id,
            owner: &thread,
            space_id: Some(&call.actor.space_id),
        };
        let blocks = Blocks::open(&call.services, &at, row.try_get(4)?).await?;
        let is_takeover = takeovers.get(run.as_str()) == Some(&true);
        let waits = blocks.all.iter().any(|block| match kind(block) {
            Some("computer") => is_takeover && block.at("state").as_str() == Some("Needs you"),
            Some("ask") => {
                !is_takeover
                    && block.at("status").as_str() != Some("answered")
                    && checked(&call.services, std::slice::from_ref(block)).is_some()
            }
            _ => false,
        });
        if waits {
            cards.insert(run, (id, row.try_get(1)?));
        }
    }
    Ok(cards)
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let is_recent = input.at("filter").as_str() == Some("recent");
    let statuses = if is_recent { &ENDED[..] } else { &ACTIVE[..] };
    let only = input.at("status").as_str();
    let statuses = statuses
        .iter()
        .filter(|status| only.is_none_or(|only| only == **status));
    let statuses: Vec<_> = statuses.map(|status| (*status).to_owned()).collect();
    let answer = |runs: Vec<Value>| Ok(present([("runs", runs.into())]).into());
    if statuses.is_empty() {
        return answer(Vec::new());
    }
    let owner = space_owner(&call).await?;
    let ids = |name: &str| {
        let ids = input.at("chats").at(name).as_array()?;
        let ids = ids.iter().filter_map(|id| Some(id.as_str()?.to_owned()));
        Some(ids.collect::<Vec<_>>())
    };
    let seen = format!("({SHOWN} AND ($3 OR {}))", visible("bot", "$1"));
    let (which, order) = if is_recent {
        let latest = format!(
            r#"run."id" IN (SELECT "id" FROM (
                SELECT DISTINCT ON (coalesce('group:' || thread."groupId", 'bot:' || run."botId"))
                    run."id", run."completedAt", run."updatedAt" {FROM} WHERE {seen}
                ORDER BY coalesce('group:' || thread."groupId", 'bot:' || run."botId"),
                    run."completedAt" DESC, run."updatedAt" DESC, run."id" DESC
            ) AS latest ORDER BY "completedAt" DESC, "updatedAt" DESC, "id" DESC LIMIT {RECENT})"#
        );
        (latest, r#"run."completedAt" DESC, "#)
    } else {
        (seen, "")
    };
    // A mute of the bot covers its connected conversations too. A private bot keeps each
    // member's mute on their own chat.
    let sql = format!(
        r#"SELECT run."id", run."botId", run."threadId", thread."groupId", run."status",
            run."trigger", run."userId" = $1, thread."externalConversationId" IS NOT NULL,
            CASE WHEN read."unread" THEN read."lastReadSeq" END, bot."name", held."name",
            run."browserEgressRoute", run."completedAt", run."updatedAt",
            coalesce(read."muted", CASE WHEN thread."externalConversationId" IS NOT NULL THEN (
                SELECT own."muted" FROM "thread_reads" AS own
                JOIN "threads" AS chat ON chat."id" = own."threadId"
                WHERE own."userId" = $1 AND CASE WHEN bot."conversationMode" = 'private'
                    THEN chat."memberBotId" = bot."id" AND chat."memberUserId" = $1
                    ELSE chat."botId" = bot."id" END) END),
            bot."notifyOnFinish", routine."notify",
            task."id", task."threadId", task."prompt", source."id", source."threadId", source."blocks"
        {FROM} JOIN "tasks" AS task ON task."id" = run."taskId"
        LEFT JOIN "chat_groups" AS held ON held."id" = thread."groupId"
        LEFT JOIN "routines" AS routine ON routine."id" = run."routineId"
        LEFT JOIN "messages" AS source ON source."id" = run."sourceMessageId"
        LEFT JOIN "thread_reads" AS read ON read."threadId" = thread."id" AND read."userId" = $1
        WHERE {which} ORDER BY {order}run."updatedAt" DESC, run."id" DESC"#
    );
    let (user, space) = (&call.actor.user_id, &call.actor.space_id);
    let (bots, groups) = (ids("bots"), ids("groups"));
    let params: [&dyn Param; 6] = [user, space, &owner, &statuses, &bots, &groups];
    let rows = call.db.rows(&sql, &params).await?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(Run {
            id: row.try_get(0)?,
            bot: row.try_get(1)?,
            thread: row.try_get(2)?,
            group: row.try_get(3)?,
            status: row.try_get(4)?,
            trigger: row.try_get(5)?,
            is_own: row.try_get(6)?,
            is_external: row.try_get(7)?,
            unread_after: row.try_get(8)?,
        });
    }
    let asking = runs.iter().filter(|run| run.waits() && !run.is_external);
    let asking: Vec<_> = asking.filter(|run| run.unread_after.is_some()).collect();
    let cards = cards(&call, &asking).await?;
    let mut shown = Vec::with_capacity(runs.len());
    for (run, row) in runs.iter().zip(&rows) {
        let card = cards.get(&run.id);
        // Later replies must not bring a question the member already read back to the top.
        let is_new = card
            .zip(run.unread_after)
            .is_some_and(|((_, seq), read)| *seq > read);
        if run.waits() && !is_new {
            continue;
        }
        shown.push(of_run(&call, run, row, card.map(|(id, _)| id.as_str()), is_recent).await?);
    }
    answer(shown)
}

async fn of_run(
    call: &Call,
    run: &Run,
    row: &Row,
    card: Option<&str>,
    is_recent: bool,
) -> Result<Value, Error> {
    let vault = call.services.db.vault();
    let space_id = Some(call.actor.space_id.as_str());
    let (line, message) = match run.trigger.as_str() {
        // The product wrote these prompts, not a person.
        "created" | "call_end" => (String::new(), Value::Null),
        "bot_message" => {
            let source: (Option<String>, Option<String>) = (row.try_get(20)?, row.try_get(21)?);
            let blocks = match source {
                (Some(id), Some(owner)) => {
                    let (id, owner) = (id.as_str(), owner.as_str());
                    let at = RowRef {
                        id,
                        owner,
                        space_id,
                    };
                    match blocks::open(vault, &at, "blocks", row.try_get(22)?).await? {
                        Value::Array(blocks) => checked(&call.services, &blocks),
                        _ => None,
                    }
                }
                _ => None,
            };
            let (line, message) = said(blocks)?;
            (line, message.into())
        }
        _ => {
            let (id, owner): (String, String) = (row.try_get(17)?, row.try_get(18)?);
            let at = RowRef {
                id: &id,
                owner: &owner,
                space_id,
            };
            let prompt = vault.open_text(&TASK, &at, "prompt", row.try_get(19)?);
            (snippet(&prompt.await?), Value::Null)
        }
    };
    let route: Option<String> = row.try_get(11)?;
    let route = route.filter(|route| run.is_own && matches!(route.as_str(), "desktop" | "cloud"));
    let ended: Option<Timestamp> = row.try_get(12)?;
    let updated = ended
        .filter(|_| is_recent)
        .map_or_else(|| row.try_get(13), Ok);
    let shown = present([
        (
            "waitingMessageId",
            card.map_or(Value::Undefined, Into::into),
        ),
        ("runId", run.id.as_str().into()),
        ("botId", run.bot.as_str().into()),
        ("botName", text(row, 9)?),
        ("groupId", text(row, 3)?),
        ("groupName", text(row, 10)?),
        ("threadId", run.thread.as_str().into()),
        ("status", run.status.as_str().into()),
        ("trigger", run.trigger.as_str().into()),
        (
            "browserEgressRoute",
            route.map_or(Value::Undefined, Into::into),
        ),
        ("notificationsEnabled", run.alerts(row)?.into()),
        ("promptSnippet", line.into()),
        ("agentMessage", message),
        ("updatedAt", updated?.iso().into()),
    ]);
    Ok(shown.into())
}
