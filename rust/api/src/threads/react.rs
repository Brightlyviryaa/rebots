//! Emoji a person answers a message with. Mirrors `apps/api/src/threads/thread-reactions.ts`.

use rakazo_contract::value::Value;
use rakazo_db::columns::Columns;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::answer::{Answer, commit};
use super::asks::question;
use super::blocks::{present, reaction};
use super::messages::{COLUMNS, Message, Reader, author};
use super::target::{Chat, Target};
use super::write::{New, link};
use super::{Event, append, group, hold, locking};
use crate::bots::teaching;
use crate::models::setup::{Setup, has_own};
use crate::roster::ACTIVE;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, HOLDING, HOLDS_CHAT, Queued, superseded};

/// How long after a turn that an emoji started another one starts none.
const PAUSE_MS: i64 = 30_000;
/// Emoji that may follow a message which another one can still wake its bot with.
const FOLLOWING: i64 = 50;

pub struct Given<'a> {
    pub message: &'a str,
    pub emoji: &'a str,
    pub nonce: &'a str,
}

/// The message a person reacts to.
struct Parent {
    id: String,
    seq: i32,
    role: String,
    bot: Option<String>,
    run: Option<String>,
}

/// Whether a message to the bot of the message could start a run: a model is there for it, and
/// nobody teaches it.
async fn may_start(call: &Call, target: &Target, message: &str) -> Result<bool, Error> {
    let first = target.first_bot()?;
    if Setup::of(call).await?.missing(call) {
        let mut bot = first.to_owned();
        if let Chat::Group { .. } = &target.chat {
            let sql = r#"SELECT "botId" FROM "messages" WHERE "id" = $1 AND "threadId" = $2"#;
            let row = call.db.first(sql, &[&message, &target.thread]).await?;
            let of_message: Option<String> = match row {
                Some(row) => row.try_get(0)?,
                None => None,
            };
            bot = of_message.unwrap_or(bot);
        }
        if !has_own(call, &bot).await? {
            return Ok(false);
        }
    }
    Ok(match &target.chat {
        Chat::Bot(bot) => !teaching::holds_chat(&call.db, &call.actor, &bot.id).await?,
        Chat::Group { .. } => true,
    })
}

/// The bot that wrote the chat's newest message, when the emoji is for that one.
async fn woken<'a>(
    tx: &Transaction,
    reader: &Reader<'_>,
    bots: &[String],
    parent: &'a Parent,
) -> Result<Option<&'a str>, Error> {
    let bot = parent.bot.as_ref().filter(|bot| bots.contains(bot));
    let Some(bot) = bot.filter(|_| parent.role == "bot") else {
        return Ok(None);
    };
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m
        WHERE m."threadId" = $1 AND m."seq" > $2 ORDER BY m."seq" LIMIT $3"#
    );
    let params: [&dyn Param; 3] = [&reader.thread, &parent.seq, &(FOLLOWING + 1)];
    let newer = Message::all(tx, reader, &sql, &params).await?;
    // Any other message means the conversation moved on.
    let is_reaction = |message: &Message| {
        let replies = message.reply_to.as_ref().is_some_and(|id| !id.is_empty());
        let blocks = &message.blocks;
        let emoji = reaction(&message.role, replies, &blocks.all, &Value::Undefined);
        blocks.intact && emoji.is_some()
    };
    let is_latest = newer.len() as i64 <= FOLLOWING && newer.iter().all(is_reaction);
    Ok(is_latest.then_some(bot))
}

/// A run of the bot in the chat that has not ended.
struct Active {
    id: String,
    status: String,
    own: bool,
    holds: bool,
}

/// Has the bot go on with the emoji, and answers the run that does.
async fn turn(
    call: &Call,
    tx: &Transaction,
    reader: &Reader<'_>,
    bot: &str,
    parent: &Parent,
    (message, given): (&str, &Given<'_>),
) -> Result<Option<String>, Error> {
    let sql = format!(
        r#"SELECT run."id", run."status", run."userId" = $3, run."status" IN {HOLDING} AND {HOLDS_CHAT}
        FROM "runs" AS run WHERE run."threadId" = $1 AND run."botId" = $2 AND run."status" IN {ACTIVE}"#
    );
    let params: [&dyn Param; 3] = [&reader.thread, &bot, &reader.viewer];
    let rows = tx.rows(&sql, &params).await?;
    let active = rows.iter().map(|row| {
        Ok(Active {
            id: row.try_get(0)?,
            status: row.try_get(1)?,
            own: row.try_get(2)?,
            holds: row.try_get(3)?,
        })
    });
    let active = active.collect::<Result<Vec<_>, Error>>()?;
    let of_parent = |run: &&Active| Some(&run.id) == parent.run.as_ref();
    let asking = active.iter().find(of_parent).filter(|run| run.own);
    let mut holding = active.iter().filter(|run| run.holds);
    if let Some(run) = asking {
        let alone = active
            .iter()
            .all(|other| !other.holds || other.id == run.id);
        if run.status == "waiting_takeover" && given.emoji == "👍" && alone {
            // The person is done at the screen, which only the TypeScript API can take back.
            return Err(Error::Elsewhere);
        }
        let answer = match given.emoji {
            "👍" => Some("yes"),
            "👎" => Some("no"),
            _ => None,
        };
        if let Some(text) = answer.filter(|_| run.status == "waiting_input") {
            let asked = question(tx, reader, &run.id).await?;
            // What needs a decision or a secret is only answered on its card.
            if asked.as_ref() != Some(&parent.id) {
                return Ok(None);
            }
            let answer = Answer {
                run: &run.id,
                card: &parent.id,
                text,
                message: None,
            };
            let goes_on = commit(call, tx, reader, &answer).await?;
            if goes_on {
                link(tx, message, &run.id).await?;
            }
            return Ok(goes_on.then(|| run.id.clone()));
        }
    }
    if holding.next().is_some() {
        return Ok(None);
    }
    let sql = r#"SELECT 1 FROM "runs" WHERE "threadId" = $1 AND "botId" = $2 AND "trigger" = 'reaction'
        AND "status" <> 'cancelled' AND "createdAt" >= $3 LIMIT 1"#;
    let since = Timestamp(Timestamp::now().0 - PAUSE_MS);
    let params: [&dyn Param; 3] = [&reader.thread, &bot, &since];
    if tx.first(sql, &params).await?.is_some() {
        return Ok(None);
    }
    let queued = Queued {
        bot,
        thread: reader.thread,
        user: reader.viewer,
        trigger: "reaction",
    };
    let prompt = given.emoji.to_owned();
    let task = queued.task(call, tx, prompt, &Columns::default()).await?;
    let mut more = Columns::default();
    more.set("clientNonce", format!("send:{message}"));
    more.set("sourceMessageId", message.to_owned());
    let run = queued.run(call, tx, &task, &more).await?;
    link(tx, message, &run).await?;
    let kept = std::slice::from_ref(&run);
    superseded::cancel(call, tx, reader.thread, &[bot.to_owned()], kept).await?;
    Ok(Some(run))
}

/// Adds an emoji under a message once for its nonce, and answers the run that takes it up. One to
/// the bot's latest message can wake it, and a thumb answers a question that waits.
pub async fn add(call: &Call, target: &Target, given: &Given<'_>) -> Result<Option<String>, Error> {
    let may_start = may_start(call, target, given.message).await?;
    let reader = Reader::of(call, &target.thread);
    let tx = call.db.begin(locking()).await?;
    let bots = match &target.chat {
        Chat::Bot(bot) => vec![bot.id.clone()],
        Chat::Group { id, .. } => group::members(&tx, &reader, id).await?,
    };
    hold(&tx, reader.thread).await?;
    let sql = r#"SELECT "id", "seq", "role", "botId", "runId" FROM "messages" WHERE "id" = $1 AND "threadId" = $2"#;
    let row = tx.first(sql, &[&given.message, &reader.thread]).await?;
    let row = row.ok_or(Error::Missing)?;
    let parent = Parent {
        id: row.try_get(0)?,
        seq: row.try_get(1)?,
        role: row.try_get(2)?,
        bot: row.try_get(3)?,
        run: row.try_get(4)?,
    };
    let sql = r#"SELECT EXISTS (SELECT 1 FROM "steering_messages" AS kept JOIN "runs" AS run ON run."id" = kept."runId"
            WHERE kept."messageId" = m."id" AND kept."claimedAt" IS NULL AND run."status" = 'waiting_takeover')
        FROM "messages" AS m WHERE m."threadId" = $1 AND m."clientNonce" = $2"#;
    if let Some(row) = tx.first(sql, &[&reader.thread, &given.nonce]).await? {
        return match row.try_get(0)? {
            // The screen was not taken back after this emoji was saved.
            true => Err(Error::Elsewhere),
            false => Ok(None),
        };
    }
    let woken = match may_start {
        true => woken(&tx, &reader, &bots, &parent).await?,
        false => None,
    };
    let first = bots.first().map(String::as_str);
    let bot = woken.or(first).ok_or(Error::Missing)?;
    let block = present([("kind", "text".into()), ("text", given.emoji.into())]);
    let blocks = vec![Value::from(block)];
    let mut more = Columns::default();
    more.set("replyToMessageId", parent.id.clone());
    more.set("clientNonce", given.nonce.to_owned());
    let new = New {
        blocks: blocks.clone(),
        quotes: None,
        more,
    };
    let author = author(&tx, &reader).await?;
    let message = new.add(&tx, &reader).await?;
    let run = match woken {
        Some(bot) => turn(call, &tx, &reader, bot, &parent, (&message, given)).await?,
        None => None,
    };
    if let Chat::Group { id, .. } = &target.chat {
        group::touch(&tx, id).await?;
    }
    let runs = run.as_ref().map(|run| vec![Value::from(run.as_str())]);
    let payload = present([
        ("messageId", message.as_str().into()),
        ("role", "user".into()),
        ("blocks", blocks.into()),
        ("author", author),
        ("replyToMessageId", parent.id.as_str().into()),
        ("runIds", runs.map_or(Value::Undefined, Value::from)),
    ]);
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: bot,
        run_id: run.as_deref(),
        kind: "thread.message.created",
        payload,
    };
    let seq = append(&call.services.db, &tx, event).await?;
    tx.commit().await?;
    if let Some(run) = &run {
        runs::wake(call, run).await;
    }
    call.services.signals.thread_changed(reader.thread, seq);
    Ok(run)
}
