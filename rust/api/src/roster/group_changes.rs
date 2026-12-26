//! Changes to group chats. Mirrors `createGroupRepos` in `packages/db/src/spaces/groups.ts` and what
//! `apps/api/src/routes/bots.ts` does around it.

use std::collections::HashSet;

use rakazo_contract::value::Value;
use rakazo_core::js::trim;
use rakazo_core::names::is_readable;
use rakazo_db::query::{Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::{Name, Param, Timestamp};

use super::groups::{add_members, assert_open, get, lock_bots};
use crate::artifacts::discard;
use crate::bots::archive::bring_back;
use crate::bots::sharing;
use crate::inbox::GROUP_MIN;
use crate::routes::{given, texts};
use crate::routines::resume::resume;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::stop::{
    Which, assert_off_computers, end, forget_progress, ids, of_chats, release_computers,
};
use crate::threads::hold;

/// Keeps others from changing the group until the transaction ends. Before its chat, as everywhere.
async fn lock(call: &Call, tx: &Transaction, group: &str) -> Result<(), Error> {
    let sql =
        r#"SELECT "id" FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2 FOR NO KEY UPDATE"#;
    let row = tx.first(sql, &[&group, &call.actor.space_id]).await?;
    row.map(|_| ()).ok_or(Error::Missing)
}

/// Ends what these bots, or all of them, do for the group. A computer that is on is the TypeScript
/// API's to stop.
async fn stop(
    call: &Call,
    tx: &Transaction,
    thread: &str,
    bots: Option<&[String]>,
) -> Result<Vec<String>, Error> {
    let chats = [thread.to_owned()];
    let work = Which {
        chats: Some(&chats),
        bots,
        ..Which::default()
    };
    let ended = ids(&end(call, tx, work, Timestamp::now()).await?);
    assert_off_computers(tx, &ended).await?;
    Ok(ended)
}

/// Once the runs are over for good.
async fn stopped(call: &Call, runs: &[String]) -> Result<(), Error> {
    if !runs.is_empty() {
        let signals = &call.services.signals;
        signals.space_changed(&call.actor.space_id, "runs");
    }
    release_computers(&call.db, runs).await
}

/// Renames the group, pins it, files it, or replaces its bots, whose work for it ends when they
/// leave.
pub async fn update(call: &Call, input: &Value) -> Result<Value, Error> {
    let (group, space) = (given(input, "groupId"), &call.actor.space_id);
    let section = input.at("sectionId");
    if let Some(section) = section.as_str() {
        let sql = r#"SELECT 1 FROM "bot_sections" WHERE "id" = $1 AND "spaceId" = $2"#;
        let found = call.db.first(sql, &[&section, space]).await?;
        found.ok_or(Error::Missing)?;
    }
    let listed = |name| {
        let list = input.at(name);
        (!list.is_undefined()).then(|| texts(list, |bot| bot))
    };
    let bots = listed("botIds");
    if let Some(bots) = &bots {
        assert_open(call, bots).await?;
    }
    let tx = call.db.begin(Options::default()).await?;
    lock(call, &tx, group).await?;
    let sql = r#"SELECT thread."id" FROM "chat_groups" AS chat JOIN "threads" AS thread ON thread."groupId" = chat."id"
        WHERE chat."id" = $1 AND chat."archivedAt" IS NULL"#;
    let thread = tx.first(sql, &[&group]).await?.ok_or(Error::Missing)?;
    let thread: String = thread.try_get(0)?;
    let sql = r#"SELECT member."botId", bot."archivedAt" IS NULL FROM "chat_group_members" AS member
        JOIN "bots" AS bot ON bot."id" = member."botId" WHERE member."groupId" = $1"#;
    let mut members: Vec<(String, bool)> = Vec::new();
    for row in tx.rows(sql, &[&group]).await? {
        members.push((row.try_get(0)?, row.try_get(1)?));
    }
    hold(&tx, &thread).await?;
    if let Some(bots) = &bots {
        lock_bots(&tx, &call.actor, bots).await?;
    }
    let active = || members.iter().filter(|(_, active)| *active);
    if let Some(expected) = listed("expectedBotIds") {
        let expected: HashSet<String> = expected.into_iter().collect();
        if expected.len() != active().count() || active().any(|(bot, _)| !expected.contains(bot)) {
            let message = "Group members changed. Refresh and try again.";
            return Err(Error::NotFound(message));
        }
    }
    let is_enough = i64::try_from(active().count()).is_ok_and(|count| count >= GROUP_MIN);
    if bots.is_none() && !is_enough {
        return Err(Error::Missing);
    }
    let mut ended = Vec::new();
    if let Some(bots) = &bots {
        let leaving = members.iter().map(|(bot, _)| bot);
        let leaving = leaving.filter(|bot| !bots.contains(bot));
        let leaving: Vec<String> = leaving.cloned().collect();
        if !leaving.is_empty() {
            ended = stop(call, &tx, &thread, Some(&leaving)).await?;
        }
        let sql = r#"DELETE FROM "chat_group_members" WHERE "groupId" = $1"#;
        tx.execute(sql, &[&group]).await?;
        add_members(&tx, group, bots).await?;
    }
    let name = match input.at("name").as_str().map(trim) {
        Some(name) if is_readable(name)? => Some(name),
        name => name.map(|_| ""),
    };
    let sql = r#"UPDATE "chat_groups" SET "updatedAt" = $2, "name" = COALESCE($3, "name"),
            "pinned" = COALESCE($4, "pinned"), "sectionId" = CASE WHEN $5 THEN $6 ELSE "sectionId" END
        WHERE "id" = $1"#;
    let pinned = match input.at("pinned") {
        Value::Bool(pinned) => Some(*pinned),
        _ => None,
    };
    let params: [&dyn Param; 6] = [
        &group,
        &Timestamp::now(),
        &name.map(Name),
        &pinned,
        &!section.is_undefined(),
        &section.as_str(),
    ];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    let shown = get(call, group).await?;
    stopped(call, &ended).await?;
    Ok(shown)
}

/// Ends the group's work and takes it out of everyone's lists. Once more finishes what an earlier
/// attempt left.
pub async fn archive(call: &Call, group: &str) -> Result<(), Error> {
    let tx = call.db.begin(Options::default()).await?;
    lock(call, &tx, group).await?;
    let sql = r#"SELECT thread."id", chat."archivedAt" IS NOT NULL FROM "chat_groups" AS chat
        JOIN "threads" AS thread ON thread."groupId" = chat."id" WHERE chat."id" = $1"#;
    let chat = tx.first(sql, &[&group]).await?.ok_or(Error::Missing)?;
    let thread: String = chat.try_get(0)?;
    hold(&tx, &thread).await?;
    let ended = if chat.try_get(1)? {
        let left = left_behind(&tx, &thread).await?;
        assert_off_computers(&tx, &left).await?;
        left
    } else {
        let ended = stop(call, &tx, &thread, None).await?;
        forget_progress(&tx, &ended).await?;
        let sql = r#"UPDATE "chat_groups" SET "archivedAt" = $2, "pinned" = false, "updatedAt" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[&group, &Timestamp::now()]).await?;
        ended
    };
    tx.commit().await?;
    stopped(call, &ended).await
}

/// The runs of an archived group that still have a computer.
async fn left_behind(tx: &Transaction, thread: &str) -> Result<Vec<String>, Error> {
    let sql = format!(
        r#"SELECT DISTINCT lease."runId" FROM "computer_execution_leases" AS lease
        JOIN "runs" AS run ON run."id" = lease."runId"
        WHERE run."status" = 'cancelled' AND lease."expiresAt" > $2 AND {}"#,
        of_chats("$1")
    );
    let mut runs = Vec::new();
    let chats = [thread.to_owned()];
    for row in tx.rows(&sql, &[&chats.as_slice(), &Timestamp(0)]).await? {
        runs.push(row.try_get(0)?);
    }
    match runs.is_empty() {
        true => Err(Error::Missing),
        false => Ok(runs),
    }
}

/// Brings the group back with its bots, without which it does not open. Where one of their
/// computers is too many, all stay as they are.
pub async fn restore(call: &Call, group: &str) -> Result<(), Error> {
    retry_conflicts(async || {
        let tx = call.db.begin(Options::default()).await?;
        lock(call, &tx, group).await?;
        let sql = r#"SELECT bot."id" FROM "chat_group_members" AS member JOIN "bots" AS bot ON bot."id" = member."botId"
            WHERE member."groupId" = $1 AND bot."archivedAt" IS NOT NULL ORDER BY member."createdAt", member."botId""#;
        for bot in tx.rows(sql, &[&group]).await? {
            bring_back(call, &tx, bot.try_get(0)?).await?;
        }
        let sql =
            r#"UPDATE "chat_groups" SET "archivedAt" = NULL, "updatedAt" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[&group, &Timestamp::now()]).await?;
        Ok::<_, Error>(tx.commit().await?)
    })
    .await?;
    let sql = r#"SELECT member."botId" FROM "chat_group_members" AS member
        JOIN "chat_groups" AS chat ON chat."id" = member."groupId" WHERE chat."id" = $1 AND chat."spaceId" = $2"#;
    let mut bots: Vec<String> = Vec::new();
    for row in call.db.rows(sql, &[&group, &call.actor.space_id]).await? {
        bots.push(row.try_get(0)?);
    }
    resume(call, &bots, false).await?;
    sharing::tell_of(call, &bots).await
}

/// Deletes the group with its chat, its files and its pages.
pub async fn remove(call: &Call, group: &str) -> Result<(), Error> {
    let space = &call.actor.space_id;
    let tx = call.db.begin(Options::default()).await?;
    lock(call, &tx, group).await?;
    // Whoever writes to the chat is waited for before the group is held alone: what they write
    // refers to it.
    let sql = r#"SELECT "id" FROM "threads" WHERE "groupId" = $1"#;
    let thread = tx.first(sql, &[&group]).await?;
    let thread: Option<String> = thread.map(|row| row.try_get(0)).transpose()?;
    if let Some(thread) = &thread {
        hold(&tx, thread).await?;
    }
    let sql = r#"SELECT "id" FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2 FOR UPDATE"#;
    let alone = tx.first(sql, &[&group, space]).await?;
    alone.ok_or(Error::Missing)?;
    let sql = r#"SELECT 1 FROM "chat_group_members" WHERE "groupId" = $1 LIMIT 1"#;
    let member = tx.first(sql, &[&group]).await?;
    member.ok_or(Error::Missing)?;
    // They go with the group, but what they hold of a computer does not.
    let ended = match &thread {
        Some(thread) => stop(call, &tx, thread, None).await?,
        None => Vec::new(),
    };
    // Held, so that no link to one of its pages is made any more.
    let sql = r#"SELECT "id" FROM "pages" WHERE "groupId" = $1 FOR UPDATE"#;
    tx.execute(sql, &[&group]).await?;
    let sql = r#"DELETE FROM "secrets" AS secret USING "pages" AS page
        WHERE page."groupId" = $1 AND secret."id" = page."shareSecretId""#;
    tx.execute(sql, &[&group]).await?;
    let sql = r#"SELECT "storageKey" FROM "artifacts" WHERE "groupId" = $1 UNION ALL
        SELECT image."storageKey" FROM "page_images" AS image JOIN "pages" AS page ON page."id" = image."pageId"
        WHERE page."groupId" = $1"#;
    let mut files: Vec<String> = Vec::new();
    for row in tx.rows(sql, &[&group]).await? {
        files.push(row.try_get(0)?);
    }
    let sql = r#"DELETE FROM "chat_groups" WHERE "id" = $1"#;
    tx.execute(sql, &[&group]).await?;
    tx.commit().await?;
    let stopped = stopped(call, &ended).await;
    // Nothing leads to them any more, so this is the time to delete them.
    for file in &files {
        if let Err(failure) = discard(call, file).await {
            let log = &call.services.log;
            log.error("group artifact cleanup", &failure, &[]);
        }
    }
    stopped
}
