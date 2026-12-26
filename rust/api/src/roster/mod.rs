//! Bots and groups as a member's chat list shows them. Mirrors `readBotViews` in
//! `packages/db/src/bots/bot-repository.ts`, `spaces/groups.ts`, `threads/thread-listing.ts` and
//! `bots/bot-previews.ts`.

pub mod bots;
pub mod elsewhere;
pub mod group_changes;
pub mod groups;
mod previews;

use std::collections::HashMap;

use rakazo_db::Row;
use rakazo_db::query::Queries;

use crate::rpc::error::Error;

/// Runs that go on, and those that wait for a person.
pub const ACTIVE: &str = "('queued', 'leased', 'running', 'waiting_input', 'waiting_takeover')";
/// A list with a bot that has no chat is refused as a whole.
const NO_THREAD: Error = Error::NotFound("Bot is missing its thread");
pub const AVATARS: [&str; 5] = ["organic", "graphic", "matte", "birds", "rakazo"];

/// The avatar style, or the default for one this release does not know.
pub fn avatar_set(stored: &str) -> &'static str {
    let known = AVATARS.into_iter().find(|set| *set == stored);
    known.unwrap_or(AVATARS[0])
}

pub struct Run {
    status: String,
    thread: String,
}

/// Each bot's runs that show it as busy, newest first. Background work leaves its bot free.
/// `viewer` leaves out runs in the private chats of anyone else.
pub async fn active_runs(
    db: &impl Queries,
    bots: &[String],
    viewer: Option<&str>,
) -> Result<HashMap<String, Vec<Run>>, Error> {
    let sql = format!(
        r#"SELECT run."botId", run."status", run."threadId" FROM "runs" AS run
        JOIN "threads" AS thread ON thread."id" = run."threadId"
        WHERE run."botId" = ANY($1) AND run."status" IN {ACTIVE} AND run."trigger" NOT IN ('tickets', 'helper')
            AND ($2::text IS NULL OR thread."memberUserId" IS NULL OR thread."memberUserId" = $2)
        ORDER BY run."createdAt" DESC"#
    );
    let mut runs: HashMap<String, Vec<Run>> = HashMap::new();
    for row in db.rows(&sql, &[&bots, &viewer]).await? {
        let run = Run {
            status: row.try_get(1)?,
            thread: row.try_get(2)?,
        };
        runs.entry(row.try_get(0)?).or_default().push(run);
    }
    Ok(runs)
}

/// What a bot is doing: work that waits for a person, then what runs, wins over queued work.
fn busy<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Option<&'a str> {
    let runs: Vec<_> = runs.into_iter().map(|run| run.status.as_str()).collect();
    let waits = |status: &&&str| matches!(**status, "waiting_takeover" | "waiting_input");
    let run = runs.iter().find(waits);
    let run = run.or_else(|| runs.iter().find(|status| **status == "running"));
    let run = run.or_else(|| runs.iter().find(|status| **status == "leased"));
    run.or(runs.first()).copied()
}

/// Whether a member who neither made the bot nor owns the Space may change it, unless it is private.
fn may_edit(selected: bool, open: bool, role: Option<&str>) -> bool {
    if selected {
        role == Some("editor")
    } else {
        open
    }
}

/// One person's own state on a chat, from the columns `STATE` names.
struct State {
    unread: bool,
    snoozed_until: rakazo_contract::value::Value,
    muted: Option<bool>,
}

const STATE: &str = r#"coalesce(state."unread", false), state."snoozedUntil", state."muted""#;

impl State {
    fn read(row: &Row, at: usize) -> Result<Self, Error> {
        Ok(Self {
            unread: row.try_get(at)?,
            snoozed_until: crate::routes::moment(row, at + 1)?,
            muted: row.try_get(at + 2)?,
        })
    }
}
