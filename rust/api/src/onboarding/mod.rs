//! A new person's first bot, and the question it opens with. Mirrors
//! `apps/api/src/account/onboarding.ts`.

pub mod connected;
pub mod first_bot;

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::{Queries, Transaction};

use crate::integrations;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::messages::Reader;
use crate::threads::target::{Chat, Target};
use crate::threads::write::Row;
use crate::threads::{Event, Note, append, blocks::kind, hold, locking, note};

/// The answer of a question that was put away.
const DISMISSED: &str = "_dismissed";
const OPTIONS: [(&str, &str, &str, &str); 4] = [
    ("day", "A", "Day-to-day work", "Slack, calendar, and email"),
    ("inbox", "B", "Inbox & email", "Email and calendar"),
    (
        "research",
        "C",
        "Research & writing",
        "The web, notes, and docs",
    ),
    (
        "everything",
        "D",
        "A bit of everything",
        "Slack, calendar, and email",
    ),
];

/// The bot an input names, archived or not, and the member's chat with it.
pub async fn opened(call: &Call, input: &Value) -> Result<(String, String), Error> {
    let Target { thread, chat } = Target::get_any(call, input).await?;
    match chat {
        Chat::Bot(bot) => Ok((bot.id, thread)),
        Chat::Group { .. } => Err(Error::Missing),
    }
}

fn message_event<'a>(
    call: &'a Call,
    thread: &'a str,
    bot: &'a str,
    kind: &'a str,
    (message, blocks): (&str, Vec<Value>),
) -> Event<'a> {
    let payload: Object = [
        ("messageId", Value::from(message)),
        ("role", "bot".into()),
        ("blocks", blocks.into()),
    ]
    .into_iter()
    .collect();
    Event {
        space_id: &call.actor.space_id,
        thread_id: thread,
        bot_id: bot,
        run_id: None,
        kind,
        payload,
    }
}

/// Adds a message in the bot's name, and answers its event's place in the chat.
async fn add(
    call: &Call,
    tx: &Transaction,
    (bot, thread): (&str, &str),
    block: Object,
    unread: bool,
) -> Result<i32, Error> {
    let blocks = vec![Value::from(block)];
    let db = &call.services.db;
    let said = Note {
        thread_id: thread,
        bot_id: None,
        role: "bot",
        unread,
        blocks: blocks.clone().into(),
    };
    let message = note(db, tx, said).await?;
    let kind = "thread.message.created";
    let event = message_event(call, thread, bot, kind, (&message, blocks));
    append(db, tx, event).await
}

/// Says something in the bot's name.
async fn post(call: &Call, chat: (&str, &str), text: &str, unread: bool) -> Result<(), Error> {
    let block = [("kind", "text"), ("text", text)].into_iter().collect();
    let tx = call.db.begin(Default::default()).await?;
    let seq = add(call, &tx, chat, block, unread).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(chat.1, seq);
    Ok(())
}

/// Asks what the bot is wanted for first, unless the chat went on already.
pub async fn prompt_focus(call: &Call, input: &Value) -> Result<(), Error> {
    let (bot, thread) = opened(call, input).await?;
    let options = OPTIONS.map(|(id, letter, label, _)| {
        let option = [("id", id), ("letter", letter), ("label", label)];
        Value::from(option.into_iter().collect::<Object>())
    });
    let block: Object = [
        ("kind", Value::from("choice")),
        ("question", "What do you want me on first?".into()),
        ("options", options.to_vec().into()),
    ]
    .into_iter()
    .collect();
    let tx = call.db.begin(locking()).await?;
    hold(&tx, &thread).await?;
    // The chat asks something already, or the bot's greeting is about to.
    let sql = r#"SELECT EXISTS (SELECT 1 FROM "messages" WHERE "threadId" = $1 AND ("role" = 'user'
            OR "blocks" @> '[{"kind": "choice"}]' OR "blocks" @> '[{"kind": "ask"}]'))
        OR EXISTS (SELECT 1 FROM "runs" WHERE "threadId" = $1 AND "trigger" = 'created'
            AND "status" NOT IN ('failed', 'cancelled'))"#;
    let row = tx.first(sql, &[&thread]).await?.ok_or(Error::Missing)?;
    if row.try_get(0)? {
        return Ok(());
    }
    let seq = add(call, &tx, (&bot, &thread), block, false).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(&thread, seq);
    Ok(())
}

fn asks(block: &Value) -> bool {
    kind(block) == Some("choice") && !block.at("answerId").is_truthy()
}

/// Answers the first question of the chat that has no answer yet. `every` also gives the answer to
/// the message's other questions. Answers whether there was one.
async fn answer(
    call: &Call,
    (bot, thread): (&str, &str),
    answer: &str,
    every: bool,
) -> Result<bool, Error> {
    let reader = Reader::of(call, thread);
    let tx = call.db.begin(locking()).await?;
    hold(&tx, thread).await?;
    let choices = r#"m."blocks" @> '[{"kind": "choice"}]' ORDER BY m."createdAt""#;
    let rows = Row::all(&tx, &reader, choices, &[]).await?;
    let pending = rows
        .into_iter()
        .find(|row| row.blocks(&reader).all.iter().any(asks));
    let Some(row) = pending else {
        return Ok(false);
    };
    let id = row.id.clone();
    let answered = row.change(&tx, &reader, |_, block| {
        let is_meant = asks(block) || every && kind(block) == Some("choice");
        let mut block = block.as_object().filter(|_| is_meant)?.clone();
        block.insert("answerId", answer);
        Some(block.into())
    });
    let Some(blocks) = answered.await? else {
        return Ok(false);
    };
    let kind = "thread.message.updated";
    let event = message_event(call, thread, bot, kind, (&id, blocks));
    let seq = append(&call.services.db, &tx, event).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(thread, seq);
    Ok(true)
}

pub async fn dismiss_focus(call: &Call, input: &Value) -> Result<(), Error> {
    let (bot, thread) = opened(call, input).await?;
    answer(call, (&bot, &thread), DISMISSED, false).await?;
    Ok(())
}

/// Answers the question and says how the bot goes on. Where apps can be connected through a
/// provider the TypeScript API answers, as it also suggests those.
pub async fn choose_focus(call: &Call, input: &Value, option: &str) -> Result<(), Error> {
    let chosen = OPTIONS.iter().find(|(id, ..)| *id == option);
    let (.., summary) = chosen.ok_or(Error::Missing)?;
    let (bot, thread) = opened(call, input).await?;
    if integrations::offers_apps(call).await? {
        return Err(Error::Elsewhere);
    }
    let chat = (bot.as_str(), thread.as_str());
    if !answer(call, chat, option, true).await? {
        return Ok(());
    }
    let text = format!(
        "Got it. {summary}. I’ll see what’s already connected so I don’t make you set something up twice."
    );
    post(call, chat, &text, false).await?;
    post(call, chat, "What would you like to work on first?", true).await
}

/// Whether the bot is the Space's oldest one.
pub async fn start(call: &Call, input: &Value) -> Result<bool, Error> {
    let (bot, _) = opened(call, input).await?;
    let sql = r#"SELECT "id" FROM "bots" WHERE "spaceId" = $1 AND "archivedAt" IS NULL
        ORDER BY "createdAt", "id" LIMIT 1"#;
    let first = call.db.first(sql, &[&call.actor.space_id]).await?;
    let first: Option<String> = first.map(|row| row.try_get(0)).transpose()?;
    Ok(first.is_some_and(|first| first == bot))
}
