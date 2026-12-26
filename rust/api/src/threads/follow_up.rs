//! What a person adds while a bot may be at work. Mirrors the `followUp` procedure in
//! `apps/api/src/routes/threads.ts` and `sendUserMessage` in `packages/db/src/threads/events.ts`.

use rakazo_contract::value::Value;
use rakazo_db::columns::Columns;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::blocks::present;
use super::messages::{Reader, author, call_of};
use super::target::{Chat, Target};
use super::write::{New, link};
use super::{Event, append, group, locking};
use crate::bots::{self, teaching};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, APART, HOLDING, HOLDS_CHAT, Queued};
use crate::spaces::assert_works;

/// What the message leads to.
enum Next {
    /// A run of its own.
    Starts(String),
    /// The run under way takes it, being the same person's.
    Joins(String),
    /// It waits for the run under way to end.
    After(String),
}

struct Words<'a> {
    text: &'a str,
    nonce: Option<&'a str>,
}

impl Words<'_> {
    fn blocks(&self) -> Vec<Value> {
        let block = present([("kind", "text".into()), ("text", self.text.into())]);
        vec![block.into()]
    }

    async fn add(&self, tx: &Transaction, reader: &Reader<'_>) -> Result<String, Error> {
        let mut more = Columns::default();
        more.set_given("clientNonce", self.nonce.map(str::to_owned));
        let new = New {
            blocks: self.blocks(),
            quotes: None,
            more,
        };
        Ok(new.add(tx, reader).await?.id)
    }

    /// Records the run that answers the message.
    async fn start(
        &self,
        call: &Call,
        tx: &Transaction,
        queued: &Queued<'_>,
        message: &str,
        nonce: Option<String>,
    ) -> Result<Next, Error> {
        let mut more = Columns::default();
        let task = queued.task(call, tx, self.text.to_owned(), &more).await?;
        more.set_given("clientNonce", nonce);
        more.set("sourceMessageId", message.to_owned());
        Ok(Next::Starts(queued.run(call, tx, &task, &more).await?))
    }

    async fn tell(
        &self,
        tx: &Transaction,
        reader: &Reader<'_>,
        bot: &str,
        message: &str,
        run: Option<&str>,
        call: Option<String>,
    ) -> Result<i32, Error> {
        let payload = present([
            ("messageId", message.into()),
            ("role", "user".into()),
            ("blocks", self.blocks().into()),
            ("author", author(tx, reader).await?),
            ("callId", call.map_or(Value::Undefined, Value::from)),
        ]);
        let event = Event {
            space_id: reader.space,
            thread_id: reader.thread,
            bot_id: bot,
            run_id: run,
            kind: "thread.message.created",
            payload,
        };
        append(&reader.services.db, tx, event).await
    }
}

/// Keeps a message for a run under way, or for the one after it.
pub async fn steer(
    tx: &Transaction,
    reader: &Reader<'_>,
    message: &str,
    bot: &str,
    run: Option<&str>,
) -> Result<(), Error> {
    let sql = r#"INSERT INTO "steering_messages" ("id", "messageId", "botId", "userId", "runId", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6)"#;
    let (id, now) = (row_id::create()?, Timestamp::now());
    let params: [&dyn Param; 6] = [&id, &message, &bot, &reader.viewer, &run, &now];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// Whether the message is there already, and the run it started.
async fn replayed(
    db: &impl Queries,
    reader: &Reader<'_>,
    nonce: Option<&str>,
) -> Result<Option<Option<String>>, Error> {
    let Some(nonce) = nonce else {
        return Ok(None);
    };
    let sql = r#"SELECT (SELECT run."id" FROM "runs" AS run WHERE run."sourceMessageId" = m."id"
                ORDER BY run."createdAt" LIMIT 1)
            FROM "messages" AS m WHERE m."threadId" = $1 AND m."clientNonce" = $2
        UNION ALL SELECT NULL FROM "pruned_message_nonces" WHERE "threadId" = $1 AND "clientNonce" = $2"#;
    let row = db.first(sql, &[&reader.thread, &nonce]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// Adds the message to a bot's chat, and answers its event and the run it started.
async fn to_bot(
    call: &Call,
    reader: &Reader<'_>,
    bot: &str,
    words: &Words<'_>,
) -> Result<(i32, Option<String>), Error> {
    let tx = call.db.begin(locking()).await?;
    assert_works(&tx, reader.space).await?;
    // The message first: it holds the chat, so clearing the chat finds all of this or nothing.
    let message = words.add(&tx, reader).await?;
    // One that greets the person takes no message, but no other run starts beside it. A run that
    // waits for a person at the screen holds up only their own messages.
    let sql = format!(
        r#"SELECT "id", steers FROM (SELECT run.*,
                run."userId" = $3 AND run."trigger" NOT IN {APART} AS steers FROM "runs" AS run
            WHERE run."threadId" = $1 AND run."botId" = $2 AND run."status" IN {HOLDING} AND {HOLDS_CHAT}) AS run
        WHERE steers OR "status" <> 'waiting_takeover'
        ORDER BY steers DESC, "trigger" NOT IN {APART} DESC LIMIT 1"#
    );
    let params: [&dyn Param; 3] = [&reader.thread, &bot, &reader.viewer];
    let next = match tx.first(&sql, &params).await? {
        Some(row) if row.try_get(1)? => Next::Joins(row.try_get(0)?),
        Some(row) => Next::After(row.try_get(0)?),
        None => {
            let nonce = words.nonce.map(|_| format!("send:{}", message));
            let queued = queued(reader, bot);
            words.start(call, &tx, &queued, &message, nonce).await?
        }
    };
    let run = match &next {
        Next::Starts(run) => run,
        Next::Joins(busy) | Next::After(busy) => {
            let joins = matches!(next, Next::Joins(_)).then_some(busy.as_str());
            steer(&tx, reader, &message, bot, joins).await?;
            link(&tx, &message, busy).await?;
            busy
        }
    };
    bots::chat_group(&tx, reader.thread).await?;
    let spoken = words.nonce.and_then(call_of);
    let told = words.tell(&tx, reader, bot, &message, Some(run), spoken);
    let seq = told.await?;
    tx.commit().await?;
    Ok((seq, started(next)))
}

/// Adds the message to a group's chat for its first bot. Nothing when it is there already.
async fn to_group(
    call: &Call,
    reader: &Reader<'_>,
    id: &str,
    words: &Words<'_>,
) -> Result<Option<(i32, Option<String>)>, Error> {
    let tx = call.db.begin(locking()).await?;
    // The same message at once waits here, and then finds the first one.
    group::lock(&tx, reader, id).await?;
    if let Some(nonce) = words.nonce {
        let sql = r#"SELECT 1 FROM "messages" WHERE "threadId" = $1 AND "clientNonce" = $2"#;
        if tx.first(sql, &[&reader.thread, &nonce]).await?.is_some() {
            return Ok(None);
        }
    }
    let sql = r#"SELECT member."botId" FROM "chat_groups" AS chat
        JOIN "threads" AS thread ON thread."groupId" = chat."id" AND thread."id" = $2
        JOIN "chat_group_members" AS member ON member."groupId" = chat."id"
        WHERE chat."id" = $1 AND chat."archivedAt" IS NULL ORDER BY member."createdAt", member."botId" LIMIT 1"#;
    let first = tx.first(sql, &[&id, &reader.thread]).await?;
    let bot: String = first.ok_or(Error::Missing)?.try_get(0)?;
    let message = words.add(&tx, reader).await?;
    // Another person's message waits for a run of its own, which acts with their accounts.
    let sql = format!(
        r#"SELECT "id", "userId" = $3 FROM "runs"
        WHERE "threadId" = $1 AND "botId" = $2 AND "status" IN {HOLDING} LIMIT 1"#
    );
    let params: [&dyn Param; 3] = [&reader.thread, &bot, &reader.viewer];
    let next = match tx.first(&sql, &params).await? {
        Some(row) if row.try_get(1)? => Next::Joins(row.try_get(0)?),
        Some(row) => Next::After(row.try_get(0)?),
        None => {
            let queued = queued(reader, &bot);
            words.start(call, &tx, &queued, &message, None).await?
        }
    };
    let run = match &next {
        Next::Starts(run) | Next::Joins(run) => Some(run.as_str()),
        Next::After(_) => None,
    };
    if !matches!(next, Next::Starts(_)) {
        steer(&tx, reader, &message, &bot, run).await?;
    }
    if let Some(run) = run {
        link(&tx, &message, run).await?;
    }
    let told = words.tell(&tx, reader, &bot, &message, run, None);
    let seq = told.await?;
    group::touch(&tx, id).await?;
    tx.commit().await?;
    Ok(Some((seq, started(next))))
}

fn queued<'a>(reader: &Reader<'a>, bot: &'a str) -> Queued<'a> {
    Queued {
        bot,
        thread: reader.thread,
        user: reader.viewer,
        trigger: "follow_up",
    }
}

fn started(next: Next) -> Option<String> {
    match next {
        Next::Starts(run) => Some(run),
        Next::Joins(_) | Next::After(_) => None,
    }
}

/// Adds the message once for its nonce, and has the bot take it up.
pub async fn send(
    call: &Call,
    target: &Target,
    text: &str,
    nonce: Option<&str>,
) -> Result<(), Error> {
    let reader = Reader::of(call, &target.thread);
    let words = Words { text, nonce };
    let signals = &call.services.signals;
    let run = match &target.chat {
        Chat::Bot(bot) => {
            teaching::assert_over(&call.db, &call.actor, &bot.id).await?;
            match replayed(&call.db, &reader, nonce).await? {
                Some(run) => run,
                None => match to_bot(call, &reader, &bot.id, &words).await {
                    Ok((seq, run)) => {
                        signals.thread_changed(reader.thread, seq);
                        if run.is_some() {
                            signals.space_changed(reader.space, "runs");
                        }
                        run
                    }
                    // The same message at once may have won.
                    Err(error) => replayed(&call.db, &reader, nonce).await?.ok_or(error)?,
                },
            }
        }
        Chat::Group { id, .. } => {
            let Some((seq, run)) = to_group(call, &reader, id, &words).await? else {
                return Ok(());
            };
            signals.thread_changed(reader.thread, seq);
            run
        }
    };
    if let Some(run) = run {
        runs::wake(call, &run).await;
    }
    Ok(())
}
