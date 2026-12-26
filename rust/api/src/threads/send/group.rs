//! Sends a message into a group's chat, to the bots it is for.

use std::cmp::Reverse;

use rakazo_core::js::compare;
use rakazo_core::messages::mentions::{Chosen, Named, Recipients, recipients};
use rakazo_db::columns::Columns;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::bot::Active;
use super::files::{Files, Place};
use super::{Done, Given, Post, Run, Said, no_model};
use crate::roster::ACTIVE;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::stop::{Part, stop};
use crate::runs::superseded;
use crate::threads::asks::question;
use crate::threads::target::Target;
use crate::threads::write::link;
use crate::threads::{group, hold};

/// Whom the message is for, among a group's bots and the people of its Space.
async fn resolve(
    db: &impl Queries,
    space: &str,
    given: &Given,
    members: &[(&str, &str)],
    replied: Option<&str>,
) -> Result<Recipients, Error> {
    let mut people: Vec<(String, String)> = Vec::new();
    if given.text.contains('@') || !given.people.is_empty() {
        let sql = r#"SELECT "userId", (SELECT "name" FROM "user" WHERE "id" = member."userId")
            FROM "space_members" AS member WHERE "spaceId" = $1"#;
        for row in db.rows(sql, &[&space]).await? {
            people.push((row.try_get(0)?, row.try_get(1)?));
        }
    }
    let is_there = |id: &String| people.iter().any(|(person, _)| person == id);
    if !given.people.iter().all(is_there) {
        return Err(Error::Missing);
    }
    let bots = members.iter().map(|(id, name)| Named { id, name });
    let people = people.iter().map(|(id, name)| Named { id, name });
    let chosen = Chosen {
        bots: &given.bots,
        people: &given.people,
    };
    let (bots, people): (Vec<_>, Vec<_>) = (bots.collect(), people.collect());
    Ok(recipients(&given.text, &bots, &people, &chosen, replied))
}

/// The bots a message is for, before the group is locked.
pub async fn recipients_of(
    call: &Call,
    target: &Target,
    given: &Given,
    members: &[(&str, &str)],
) -> Result<Vec<String>, Error> {
    let picked = given.quotes.as_ref().and_then(|quotes| quotes.first());
    let picked = picked.map(|quote| &quote.message);
    let mut replied: Option<String> = None;
    if let Some(message) = given.reply.as_ref().or(picked) {
        let sql = r#"SELECT "botId" FROM "messages" WHERE "id" = $1 AND "threadId" = $2 AND "role" = 'bot'"#;
        if let Some(row) = call.db.first(sql, &[message, &target.thread]).await? {
            replied = row.try_get(0)?;
        }
    }
    let space = &call.actor.space_id;
    let found = resolve(&call.db, space, given, members, replied.as_deref()).await?;
    Ok(found.bots)
}

/// A run of one of the group's bots, or of a helper one started, that is under way, and its bot.
async fn at_work(post: &Post<'_>, bots: &[String]) -> Result<Option<(Run, String)>, Error> {
    let sql = format!(
        r#"SELECT run."id", run."taskId", run."botId" FROM "runs" AS run WHERE run."status" IN {ACTIVE}
            AND (run."threadId" = $1 AND run."botId" = ANY($2) OR run."trigger" = 'helper'
                AND EXISTS (SELECT 1 FROM "messages" AS source
                    WHERE source."id" = run."sourceMessageId" AND source."threadId" = $1))
        ORDER BY run."createdAt", run."id" LIMIT 1"#
    );
    let params: [&dyn Param; 2] = [&post.reader.thread, &bots];
    let Some(row) = post.tx.first(&sql, &params).await? else {
        return Ok(None);
    };
    let run = Run {
        id: row.try_get(0)?,
        task: row.try_get(1)?,
        is_due: false,
    };
    Ok(Some((run, row.try_get(2)?)))
}

/// The sender's latest run that waits for words. A message to nobody answers only that one.
async fn asking<'a>(post: &Post<'_>, active: &'a [Active]) -> Result<Option<&'a Active>, Error> {
    let mut asking: Vec<_> = active.iter().filter(|run| run.asks()).collect();
    asking.sort_by(|one, two| {
        let later = two.updated.0.cmp(&one.updated.0);
        later.then_with(|| compare(&two.id, &one.id))
    });
    for run in asking {
        // One that waits for a click keeps waiting.
        if question(post.tx, post.reader, &run.id).await?.is_some() {
            return Ok(Some(run));
        }
    }
    Ok(None)
}

/// Says that runs were spoken to, so they no longer may stay silent.
async fn expect_reply(post: &Post<'_>, runs: &[String]) -> Result<(), Error> {
    let sql =
        r#"UPDATE "runs" SET "groupReplyOptional" = false, "updatedAt" = $2 WHERE "id" = ANY($1)"#;
    post.tx.execute(sql, &[&runs, &Timestamp::now()]).await?;
    Ok(())
}

pub async fn send(post: &Post<'_>, id: &str) -> Result<Option<Done>, Error> {
    let Post {
        call,
        tx,
        reader,
        given,
        ..
    } = post;
    let members = group::members(tx, reader, id).await?;
    let bots: Vec<_> = members.iter().map(|(bot, _)| bot.clone()).collect();
    let named: Vec<_> = members
        .iter()
        .map(|(bot, name)| (bot.as_str(), name.as_str()))
        .collect();
    let replied = post.words.reply.bot.as_deref();
    let Recipients {
        bots: mut targets,
        people,
        names_nobody: mut is_for_all,
    } = resolve(*tx, reader.space, given, &named, replied).await?;
    let place = Place::Group { id, bots: &bots };
    let files = Files::of(call, tx, given, &place).await?;
    // The group is locked before its chat, as everywhere.
    hold(tx, reader.thread).await?;
    let Some(routines) = post.record_routines().await? else {
        return Ok(None);
    };
    let mut active = Active::all(post, &targets).await?;
    if is_for_all && let Some(run) = asking(post, &active).await? {
        targets = vec![run.bot.clone()];
        is_for_all = false;
        active.retain(|run| targets.contains(&run.bot));
    }
    let said = post
        .add(post.blocks(&files), people, Columns::default())
        .await?;
    if routines.is_empty()
        && given.quotes.is_none()
        && given.stops()
        && let Some((run, bot)) = at_work(post, &bots).await?
    {
        // As the button does, for everyone.
        group::touch(tx, id).await?;
        let said = Said {
            people: None,
            ..said
        };
        let runs = vec![run];
        let event = post.tell(&said, &bot, None, Some(&runs)).await?;
        let stopped = stop(call, tx, reader.thread, Part::All(&bots, Some(&bot))).await?;
        return Ok(Some(Done {
            said,
            event,
            runs,
            routines,
            stopped: Some(stopped),
        }));
    }
    if post.lacks_model {
        return Err(no_model());
    }

    let asked = post.asked(&active);
    let mut answered: Vec<&Active> = Vec::new();
    for run in active.iter().filter(|run| run.asks()) {
        let is_meant = asked.is_none_or(|asked| asked == run.id);
        if is_meant && post.answer(&said, run).await? {
            answered.push(run);
        }
    }
    let (mut runs, mut own, mut first) = (Vec::new(), None, None);
    let mut started: Vec<(String, String)> = Vec::new();
    for bot in &targets {
        let mut taken: Vec<&Active> = Vec::new();
        taken.extend(answered.iter().filter(|run| run.bot == *bot));
        if !taken.is_empty() {
            for run in &taken {
                post.steer_answered(&said, run, !files.is_empty()).await?;
            }
            let ids: Vec<_> = taken.iter().map(|run| run.id.clone()).collect();
            expect_reply(post, &ids).await?;
        } else {
            let busy = active
                .iter()
                .filter(|run| run.bot == *bot && run.holds)
                .filter(|run| run.status != "waiting_takeover" || run.talks);
            // The first of those that suit best.
            if let Some(run) = busy.min_by_key(|run| Reverse((run.joins(), run.talks))) {
                if !is_for_all && run.talks {
                    expect_reply(post, std::slice::from_ref(&run.id)).await?;
                }
                post.steer(&said, run).await?;
                taken.push(run);
            }
        }
        if taken.is_empty() {
            let mut more = Columns::default();
            more.set("groupReplyOptional", is_for_all);
            let nonce = given.nonce.as_ref();
            let nonce = nonce.map(|_| format!("send:{}:{bot}", said.message.id));
            let prompt = files.prompt(&post.words.own);
            let run = post.start(&said, bot, prompt, nonce, more).await?;
            first.get_or_insert_with(|| bot.clone());
            own.get_or_insert_with(|| (run.id.clone(), bot.clone()));
            started.push((bot.clone(), run.id.clone()));
            runs.push(run);
            continue;
        }
        for run in taken {
            first.get_or_insert_with(|| bot.clone());
            if run.is_own {
                own.get_or_insert_with(|| (run.id.clone(), bot.clone()));
            }
            let is_answered = answered.iter().any(|answered| answered.id == run.id);
            runs.push(run.taken(is_answered));
        }
    }
    // The message is part of the sender's run, never of one that works for somebody else.
    if let Some((run, _)) = &own {
        link(tx, &said.message.id, run).await?;
    }
    if !started.is_empty() {
        let (bots, kept): (Vec<_>, Vec<_>) = started.into_iter().unzip();
        superseded::cancel(call, tx, reader.thread, &bots, &kept).await?;
    }
    group::touch(tx, id).await?;
    // The event names the bot of the run it is of.
    let (run, of_run) = own.unzip();
    let bot = of_run.or(first).or_else(|| targets.first().cloned());
    let bot = bot
        .or_else(|| bots.first().cloned())
        .ok_or(Error::Missing)?;
    let event = post.tell(&said, &bot, run.as_deref(), Some(&runs)).await?;
    Ok(Some(Done {
        said,
        event,
        runs,
        routines,
        stopped: None,
    }))
}
