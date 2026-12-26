//! Answers a question a run waits on with what a person typed. Mirrors
//! `answerWaitingRunWithTextInTransaction` in `packages/db/src/threads/thread-ask.ts` and
//! `choice-ask.ts` beside it.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{parse_json, trim};
use rakazo_db::columns::Columns;
use rakazo_db::content::models::TASK;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::asks::pending;
use super::blocks::present;
use super::messages::Reader;
use super::write::Row;
use super::{Event, append};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::APART;
use crate::runs::ended::retire_intro;

/// How the key of a routine's run starts that only says hello.
const CHECK_IN: &str = "strategic-initiative:";

/// The offered choice that text names, by its id or its label.
fn choice<'a>(answer: &str, offered: &'a [Value]) -> Option<&'a Value> {
    let text = |choice: &'a Value, name| choice.at(name).as_str().unwrap_or_default();
    let mut by_id = offered.iter();
    let by_id = by_id.find(|choice| text(choice, "id") == answer);
    let lower = answer.to_lowercase();
    let mut offered = offered.iter();
    by_id.or_else(|| offered.find(|choice| trim(text(choice, "label")).to_lowercase() == lower))
}

/// What the bot called the choice, which the card can show in other words.
fn label(choice: &Value, checkpoint: Option<&str>) -> String {
    let offered = || {
        let kept: serde_json::Value = parse_json(checkpoint?).ok()?;
        let actions = kept.get("actions")?.as_array()?;
        let is_kept = kept.get("kind")? == "choice_ask_v1";
        let mut same = actions.iter().filter(|_| is_kept);
        let id = choice.at("id").as_str();
        let same = same.find(|action| action.get("id").and_then(|id| id.as_str()) == id)?;
        let label = same.get("label")?.as_str()?;
        (!label.is_empty()).then(|| label.to_owned())
    };
    let shown = || choice.at("label").as_str().unwrap_or_default().to_owned();
    offered().unwrap_or_else(shown)
}

/// The question to answer, and what answers it.
pub struct Answer<'a> {
    pub run: &'a str,
    /// The message with the card.
    pub card: &'a str,
    /// What the person typed, without space around it.
    pub text: &'a str,
    /// The message they typed it in.
    pub message: Option<&'a str>,
}

/// Has the run go on with the answer, and answers whether it did. The caller holds the chat and
/// found that the text can answer the card. In a Space of several people only the one the run works
/// for answers its cards.
pub async fn commit(
    call: &Call,
    tx: &Transaction,
    reader: &Reader<'_>,
    answer: &Answer<'_>,
) -> Result<bool, Error> {
    let sql = format!(
        r#"SELECT run."botId", run."checkpoint", run."trigger", run."clientNonce",
            task."id", task."spaceId", task."threadId", task."prompt", run."trigger" IN {APART}
        FROM "runs" AS run JOIN "tasks" AS task ON task."id" = run."taskId"
        WHERE run."id" = $1 AND run."spaceId" = $2 AND run."threadId" = $3 AND run."userId" = $4
            AND run."status" = 'waiting_input'"#
    );
    let Answer {
        run, card, text, ..
    } = answer;
    let place: [&dyn Param; 4] = [run, &reader.space, &reader.thread, &reader.viewer];
    let Some(row) = tx.first(&sql, &place).await? else {
        return Ok(false);
    };
    let further: [&dyn Param; 2] = [card, run];
    let condition = r#"m."id" = $2 AND m."runId" = $3 AND m."role" = 'bot'"#;
    let messages = Row::all(tx, reader, condition, &further).await?;
    let Some(message) = messages.into_iter().next() else {
        return Ok(false);
    };
    let Some((at, ask)) = pending(reader.services, &message.blocks(reader).all) else {
        return Ok(false);
    };
    let offered = ask.at("actions").as_array().unwrap_or_default();
    let chosen = choice(text, offered);

    // An answer to a bot's greeting starts a turn of the person who gave it.
    let trigger: String = row.try_get(2)?;
    let nonce: Option<String> = row.try_get(3)?;
    let greets = trigger == "created"
        || trigger == "routine" && nonce.is_some_and(|nonce| nonce.starts_with(CHECK_IN));
    let mut changes = Columns::default();
    if greets {
        changes.set("trigger", "user");
        changes.set_given("sourceMessageId", answer.message.map(str::to_owned));
    }
    if !offered.is_empty() {
        changes.set("checkpoint", None::<String>);
    }
    changes.set("updatedAt", Timestamp::now());
    let mut params: Vec<&dyn Param> = vec![run];
    params.extend(changes.params());
    let sql = format!(
        r#"UPDATE "runs" SET "status" = 'queued', {} WHERE "id" = $1 AND "status" = 'waiting_input'"#,
        changes.assigned(2)
    );
    if tx.execute(&sql, &params).await? != 1 {
        return Ok(false);
    }
    if trigger == "created" {
        retire_intro(call, tx, run).await?;
    }

    let checkpoint: Option<String> = row.try_get(1)?;
    let told = match chosen {
        Some(choice) => {
            let id = choice.at("id").as_str().unwrap_or_default();
            let label = label(choice, checkpoint.as_deref());
            format!("Selected choice {id}: {label}")
        }
        None => (*text).to_owned(),
    };
    let (task, space): (String, String) = (row.try_get(4)?, row.try_get(5)?);
    let at_task = RowRef {
        id: &task,
        owner: row.try_get(6)?,
        space_id: Some(&space),
    };
    let vault = call.services.db.vault();
    // What a run apart from the conversation is to do is in no message, so it is told again.
    let prompt = if !greets && row.try_get(8)? {
        let task = vault.open_text(&TASK, &at_task, "prompt", row.try_get(7)?);
        let task = task.await?;
        let question = trim(ask.at("text").as_str().unwrap_or_default());
        let answered = format!("{question}\nAnswer: {told}");
        match trim(&task) {
            "" => answered,
            task => format!("{task}\n\n{answered}"),
        }
    } else {
        told
    };
    let content = [("prompt", Content::Text(prompt))];
    let sealed = vault.seal(&TASK, &at_task, Write::Update, &content).await?;
    let [(_, plain)] = content;
    let prompt = sealed.values.into_iter().next().unwrap_or(plain);
    let sql = r#"UPDATE "tasks" SET "prompt" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
    tx.execute(sql, &[&task, &prompt, &Timestamp::now()])
        .await?;

    let recorded = chosen.and_then(|choice| choice.at("id").as_str());
    let recorded = recorded.unwrap_or(text);
    let answered =
        |index, block: &Value| (index == at).then(|| settled(block, recorded, answer.message))?;
    let message_id = message.id.clone();
    let Some(blocks) = message.change(tx, reader, answered).await? else {
        return Ok(false);
    };
    let bot: String = row.try_get(0)?;
    updated(tx, reader, &bot, run, &message_id, blocks).await?;
    Ok(true)
}

/// The card with its answer.
pub fn settled(card: &Value, answer: &str, message: Option<&str>) -> Option<Value> {
    let mut card: Object = card.as_object()?.clone();
    card.insert("status", "answered");
    card.insert("answer", answer);
    if let Some(message) = message {
        card.insert("answerMessageId", message);
    }
    Some(card.into())
}

/// Tells the chat of a bot's message that changed.
pub async fn updated(
    tx: &Transaction,
    reader: &Reader<'_>,
    bot: &str,
    run: &str,
    message: &str,
    blocks: Vec<Value>,
) -> Result<i32, Error> {
    let payload = present([
        ("messageId", message.into()),
        ("role", "bot".into()),
        ("blocks", blocks.into()),
    ]);
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: bot,
        run_id: Some(run),
        kind: "thread.message.updated",
        payload,
    };
    append(&reader.services.db, tx, event).await
}
