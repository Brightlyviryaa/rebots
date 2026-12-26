//! A new person's first bot, and the question it opens with. Mirrors
//! `apps/api/src/account/onboarding.ts`.

pub mod connected;
pub mod first_bot;

use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::{Queries, Transaction};
use tokio::time::Instant;

use crate::integrations::apps::{called, card};
use crate::integrations::connections::catalog::of_all;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::messages::Reader;
use crate::threads::target::{Chat, Target};
use crate::threads::write::Row;
use crate::threads::{Event, Note, append, blocks::kind, hold, locking, note};

/// The answer of a question that was put away.
const DISMISSED: &str = "_dismissed";

/// How long providers may take to list their apps.
pub const LISTING: Duration = Duration::from_secs(15);

/// What a bot can be wanted for.
struct Focus {
    id: &'static str,
    letter: &'static str,
    label: &'static str,
    summary: &'static str,
    apps: [&'static str; 3],
}

const FOCUSES: [Focus; 4] = [
    Focus {
        id: "day",
        letter: "A",
        label: "Day-to-day work",
        summary: "Slack, calendar, and email",
        apps: ["slack", "gmail", "googlecalendar"],
    },
    Focus {
        id: "inbox",
        letter: "B",
        label: "Inbox & email",
        summary: "Email and calendar",
        apps: ["gmail", "googlecalendar", "slack"],
    },
    Focus {
        id: "research",
        letter: "C",
        label: "Research & writing",
        summary: "The web, notes, and docs",
        apps: ["hackernews", "notion", "googledocs"],
    },
    Focus {
        id: "everything",
        letter: "D",
        label: "A bit of everything",
        summary: "Slack, calendar, and email",
        apps: ["slack", "gmail", "googlecalendar"],
    },
];

/// The bot an input names, archived or not, and the member's chat with it.
pub async fn opened(call: &Call, input: &Value) -> Result<(String, String), Error> {
    let Target { thread, chat } = Target::get_any(call, input).await?;
    match chat {
        Chat::Bot(bot) => Ok((bot.id, thread)),
        Chat::Group { .. } => Err(Error::Missing),
    }
}

/// Adds a message in the bot's name, and answers its event's place in the chat.
async fn add(
    call: &Call,
    tx: &Transaction,
    (bot, thread): (&str, &str),
    blocks: Vec<Value>,
    unread: bool,
) -> Result<i32, Error> {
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
    let chat = (call.actor.space_id.as_str(), thread, bot);
    let event = Event::of_message(chat, kind, (&message, blocks));
    append(db, tx, event).await
}

async fn post(
    call: &Call,
    chat: (&str, &str),
    blocks: Vec<Value>,
    unread: bool,
) -> Result<(), Error> {
    let tx = call.db.begin(Default::default()).await?;
    let seq = add(call, &tx, chat, blocks, unread).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(chat.1, seq);
    Ok(())
}

/// Says something in the bot's name.
async fn say(call: &Call, chat: (&str, &str), text: &str, unread: bool) -> Result<(), Error> {
    let block = Object::from_iter([("kind", "text"), ("text", text)]);
    post(call, chat, vec![block.into()], unread).await
}

/// Asks what the bot is wanted for first, unless the chat went on already.
pub async fn prompt_focus(call: &Call, input: &Value) -> Result<(), Error> {
    let (bot, thread) = opened(call, input).await?;
    let options = FOCUSES.map(|focus| {
        let option = [
            ("id", focus.id),
            ("letter", focus.letter),
            ("label", focus.label),
        ];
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
    let blocks = vec![block.into()];
    let seq = add(call, &tx, (&bot, &thread), blocks, false).await?;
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
    let chat = (call.actor.space_id.as_str(), thread, bot);
    let event = Event::of_message(chat, kind, (&id, blocks));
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

/// Answers the question and says how the bot goes on: with the apps that help it most, where
/// there are any to connect.
pub async fn choose_focus(call: &Call, input: &Value, option: &str) -> Result<(), Error> {
    let focus = FOCUSES.iter().find(|focus| focus.id == option);
    let Focus { summary, apps, .. } = focus.ok_or(Error::Missing)?;
    let (bot, thread) = opened(call, input).await?;
    let chat = (bot.as_str(), thread.as_str());
    if !answer(call, chat, option, true).await? {
        return Ok(());
    }
    let text = format!(
        "Got it. {summary}. I’ll see what’s already connected so I don’t make you set something up twice."
    );
    say(call, chat, &text, false).await?;
    let offered = of_all(call, Instant::now() + LISTING).await;
    let found = apps.iter().filter_map(|name| {
        let found = called(&offered, name, |(_, app)| (&app.slug, &app.name));
        found.map(|(id, app)| (app.name.as_str(), Value::from(card(id.name(), app))))
    });
    let (names, cards): (Vec<&str>, Vec<Value>) = found.unzip();
    let count = match cards.len() {
        0 => return say(call, chat, "What would you like to work on first?", true).await,
        1 => "one",
        2 => "two",
        _ => "three",
    };
    let named = match names.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{}, and {last}", first.join(", ")),
        names => names.concat(),
    };
    let text = format!(
        "{named} are a good place to start. Connect them here and I’ll use what you already have."
    );
    say(call, chat, &text, true).await?;
    post(call, chat, cards, true).await?;
    let text = format!("Hit those {count} and I’ll start pulling the picture.");
    say(call, chat, &text, true).await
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
