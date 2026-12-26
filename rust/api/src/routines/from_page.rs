//! Runs a routine from a page of its bot, once the member confirmed what it does. Mirrors
//! `apps/api/src/content/page-routine-action.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{json_text, number_text};
use rakazo_core::sealed::digest;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::press::{Instructions, Target};
use super::{COLUMNS, Routine, bad};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Which routine to run, from which page.
pub struct Asked<'a> {
    page: &'a str,
    version: i32,
    routine: &'a str,
    /// What the member confirmed, where they did.
    revision: &'a str,
}

fn conflict(message: &str) -> Error {
    ClientError::new(Kind::Conflict, message).into()
}

impl<'a> Asked<'a> {
    pub fn read(input: &'a Value) -> Self {
        let version = input.at("version").as_number().unwrap_or_default();
        Self {
            page: given(input, "pageId"),
            // No page has as many versions as would not fit.
            version: i32::try_from(version as i64).unwrap_or(-1),
            routine: given(input, "routineId"),
            revision: given(input, "revision"),
        }
    }
}

/// The routine that a page may run: one of the page's owner, in the bot chat the page is from. A
/// repeated request finds the run it started whatever became of the page.
pub async fn target(call: &Call, asked: &Asked<'_>, repeated: bool) -> Result<Target, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let sql = r#"SELECT "botId", "memberUserId", "currentVersion" FROM "pages"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "groupId" IS NULL
            AND "visibility" = 'private' AND "botId" <> ''"#;
    let page = call.db.first(sql, &[&asked.page, space, user]).await?;
    let page = page.ok_or(Error::Missing)?;
    let (bot, member): (String, Option<String>) = (page.try_get(0)?, page.try_get(1)?);
    if !repeated && page.try_get::<_, i32>(2)? != asked.version {
        return Err(conflict(
            "The page changed. Reopen it before running a routine.",
        ));
    }
    let sql = r#"SELECT 1 FROM "routines"
        WHERE "id" = $1 AND "botId" = $2 AND "spaceId" = $3 AND "userId" = $4"#;
    let params: [&dyn Param; 4] = [&asked.routine, &bot, space, user];
    call.db.first(sql, &params).await?.ok_or(Error::Missing)?;
    let target = Target::of(call, asked.routine).await?;
    let routine = &target.routine;
    let is_of_page = routine.member_user_id.is_none() || routine.member_user_id == member;
    if target.bot != bot || routine.user_id != *user || !is_of_page {
        return Err(Error::Missing);
    }
    let sql = r#"SELECT 1 FROM "threads" WHERE "id" = $1 AND "spaceId" = $2 AND "groupId" IS NULL
        AND ("botId" = $3 OR "memberBotId" = $3) AND "memberUserId" IS NOT DISTINCT FROM $4"#;
    let params: [&dyn Param; 4] = [&target.thread, space, &bot, &member];
    call.db.first(sql, &params).await?.ok_or(Error::Missing)?;
    if routine
        .computer_prompt
        .as_ref()
        .is_some_and(|hash| !hash.is_empty())
    {
        return Err(bad("Open Routines to run this on your computer."));
    }
    Ok(target)
}

/// JSON with the names of each object in order.
fn stable(value: &Value, written: &mut String) {
    let between = |written: &mut String, index: usize| {
        if index > 0 {
            written.push(',');
        }
    };
    match value {
        Value::Array(all) => {
            written.push('[');
            for (index, one) in all.iter().enumerate() {
                between(written, index);
                stable(one, written);
            }
            written.push(']');
        }
        Value::Object(object) => {
            let mut fields: Vec<_> = object.iter().collect();
            fields.sort_by(|(one, _), (two, _)| one.encode_utf16().cmp(two.encode_utf16()));
            written.push('{');
            for (index, (name, one)) in fields.into_iter().enumerate() {
                between(written, index);
                written.push_str(&json_text(&name));
                written.push(':');
                stable(one, written);
            }
            written.push('}');
        }
        Value::String(text) => written.push_str(&json_text(&&**text)),
        Value::Number(number) => written.push_str(&number_text(*number)),
        Value::Bool(value) => written.push_str(if *value { "true" } else { "false" }),
        Value::Undefined | Value::Null | Value::Other(_) => written.push_str("null"),
    }
}

/// What a member confirms: everything that tells what the run does. `prompt` is what it is told,
/// with the skills it names written in.
fn revision(routine: &Routine, thread: &str, prompt: &str) -> String {
    let text = |text: &Option<String>| Value::from(text.as_deref());
    let crons = routine.crons.iter().map(|cron| Value::from(cron.as_str()));
    let ends = routine.ends.map(Timestamp::iso);
    let all: Value = [
        thread.into(),
        prompt.into(),
        routine.name.as_str().into(),
        routine.prompt.as_str().into(),
        text(&routine.thread_id),
        text(&routine.member_user_id),
        crons.collect::<Vec<_>>().into(),
        routine.timezone.as_str().into(),
        routine.active.into(),
        routine.notify.into(),
        routine.in_chat.into(),
        routine.remembers.into(),
        text(&routine.computer_prompt),
        routine.webhook.into(),
        routine.git.into(),
        text(&routine.chat),
        text(&routine.senders),
        routine.filters.clone(),
        text(&routine.provider),
        text(&routine.model),
        text(&routine.thinking),
        routine.watch.clone(),
        text(&ends),
    ]
    .into_iter()
    .collect::<Vec<Value>>()
    .into();
    let mut written = String::new();
    stable(&all, &mut written);
    digest(written.as_bytes())
}

/// What the member is asked to confirm.
pub async fn preview(call: &Call, input: &Value) -> Result<Value, Error> {
    let target = target(call, &Asked::read(input), false).await?;
    let told = Instructions::of(call, &target).await?;
    let revision = revision(&target.routine, &target.thread, &told.prompt);
    let name = target.routine.name;
    let shown = Object::from_iter([("name", Value::from(name)), ("revision", revision.into())]);
    Ok(shown.into())
}

/// Refuses a run when its page or its routine is not what the member confirmed, and keeps both from
/// changing until it is recorded.
pub async fn lock(
    tx: &Transaction,
    call: &Call,
    asked: &Asked<'_>,
    target: &Target,
    prompt: &str,
) -> Result<(), Error> {
    let Target {
        routine,
        bot,
        thread,
        ..
    } = target;
    if revision(routine, thread, prompt) != asked.revision {
        return Err(conflict(
            "The routine changed. Review it again before running.",
        ));
    }
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    // A bot that switches chats locks its thread and then itself, and one that is deleted the other
    // way around. So nothing waits for the bot while it holds the thread.
    let sql = r#"SELECT 1 FROM "threads" WHERE "id" = $1 AND "spaceId" = $2 FOR KEY SHARE"#;
    let row = tx.first(sql, &[thread, space]).await?;
    row.ok_or(Error::Missing)?;
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 AND "spaceId" = $2 AND "archivedAt" IS NULL
        FOR SHARE SKIP LOCKED"#;
    let row = tx.first(sql, &[bot, space]).await?;
    row.ok_or(Error::Conflict("The bot is changing. Try again."))?;
    let sql = r#"SELECT 1 FROM "pages" AS page
        JOIN "routines" AS routine ON routine."botId" = page."botId" AND routine."spaceId" = page."spaceId"
        JOIN "threads" AS thread ON thread."id" = $1 AND thread."spaceId" = page."spaceId"
            AND COALESCE(thread."memberBotId", thread."botId") = page."botId"
        WHERE page."id" = $2 AND page."spaceId" = $3 AND page."userId" = $4 AND page."groupId" IS NULL
            AND page."visibility" = 'private' AND page."botId" = $5 AND page."currentVersion" = $6
            AND routine."id" = $7 AND routine."userId" = $4
            AND (routine."memberUserId" IS NULL OR routine."memberUserId" = page."memberUserId")
            AND thread."groupId" IS NULL AND thread."memberUserId" IS NOT DISTINCT FROM page."memberUserId"
        FOR SHARE OF page, routine"#;
    let params: [&dyn Param; 7] = [
        thread,
        &asked.page,
        space,
        user,
        bot,
        &asked.version,
        &routine.id,
    ];
    if tx.first(sql, &params).await?.is_some() {
        let sql = format!(r#"SELECT {COLUMNS} FROM "routines" AS routine WHERE routine."id" = $1"#);
        let row = tx.first(&sql, &[&routine.id]).await?;
        let current = row.as_ref().map(Routine::read).transpose()?;
        let is_confirmed = |current: Routine| revision(&current, thread, prompt) == asked.revision;
        if current.is_some_and(is_confirmed) {
            return Ok(());
        }
    }
    Err(conflict(
        "The page or routine changed. Review it again before running.",
    ))
}
