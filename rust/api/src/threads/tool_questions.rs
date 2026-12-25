//! What a tool asks a person in the middle of a call. Mirrors
//! `packages/db/src/threads/tool-questions.ts` and `checkToolQuestionValues` in
//! `packages/contracts/src/integrations/tool-question.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::{instant, is_day};
use rakazo_core::js::{is_space, json_text, length};
use rakazo_core::sealed_box;
use rakazo_db::content::models::MESSAGE;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Scoped, Transaction};
use rakazo_db::value::{Param, Timestamp};
use url::Url;

use super::blocks::{self, Blocks, checked, kind, present};
use super::messages::Reader;
use super::{Event, append, locking};
use crate::rpc::error::Error;

const KIND: &str = "tool_question";

fn closed() -> Error {
    ClientError::new(Kind::Conflict, "This question is no longer open").into()
}

/// Whether the text names a moment. `24:00` is the end of its day.
fn is_moment(text: &str) -> bool {
    let late = text.get(11..13) == Some("24");
    let Some((day, minutes)) = text.get(..10).zip(text.get(13..)).filter(|_| late) else {
        return instant(text).is_some();
    };
    let zone = minutes.find(|at: char| !at.is_ascii_digit() && !":.".contains(at));
    let zone = zone.and_then(|at| minutes.get(at..)).unwrap_or_default();
    let start = instant(&format!("{day}T00:00{zone}"));
    start.is_some() && start == instant(&format!("{day}T00{minutes}"))
}

/// Whether the text is what the form asked for, as the tool's server will read it.
fn has_format(text: &str, format: &str) -> bool {
    match format {
        "email" => {
            let ends = text.split_once('@');
            ends.is_some_and(|(name, host)| {
                !name.is_empty() && !host.is_empty() && !host.contains('@')
            }) && !text.contains(is_space)
        }
        "uri" => Url::parse(text).is_ok(),
        "date" => text.len() == 10 && is_day(text),
        "date-time" => {
            let written = |byte: u8| byte.is_ascii_digit() || b"-:.+TtZz".contains(&byte);
            let zone = text.ends_with(['Z', 'z']) || text.bytes().rev().nth(2) == Some(b':');
            zone && text.bytes().all(written) && is_moment(text)
        }
        _ => true,
    }
}

fn problem(field: &Value, value: &Value) -> Option<String> {
    let number = |name: &str| field.at(name).as_number();
    let problem = match field.at("type").as_str() {
        Some("text") => {
            let Some(text) = value.as_str() else {
                return Some("expected text".into());
            };
            let format = field.at("format").as_str();
            let size = length(text) as f64;
            if number("maxLength").is_some_and(|most| size > most) {
                "too long"
            } else if number("minLength").is_some_and(|least| size < least) {
                "too short"
            } else {
                let format = format.filter(|format| !has_format(text, format));
                return format.map(|format| format!("not a valid {format}"));
            }
        }
        Some("number") => {
            let Some(value) = value.as_number().filter(|value| value.is_finite()) else {
                return Some("expected a number".into());
            };
            if field.at("integer").is_truthy() && value.fract() != 0.0 {
                "expected a whole number"
            } else if number("minimum").is_some_and(|least| value < least) {
                "too small"
            } else if number("maximum").is_some_and(|most| value > most) {
                "too large"
            } else {
                return None;
            }
        }
        Some("boolean") if !matches!(value, Value::Bool(_)) => "expected yes or no",
        Some("choice") => {
            let mut options = field.at("options").as_array().unwrap_or_default().iter();
            match value.as_str() {
                Some(value) if options.any(|option| option.at("value").as_str() == Some(value)) => {
                    return None;
                }
                _ => "not one of the options",
            }
        }
        _ => return None,
    };
    Some(problem.to_owned())
}

/// The values to send, or why the answer is refused: every required field is there, each fits its
/// field, and nothing is there that the form did not ask for.
fn values_for(fields: &[Value], values: &Value) -> Result<Object, String> {
    let name = |field: &Value| field.at("name").as_str().unwrap_or_default().to_owned();
    let known: Vec<_> = fields.iter().map(name).collect();
    let given = values.as_object();
    let mut keys = given.into_iter().flat_map(Object::keys);
    if let Some(unknown) = keys.find(|key| !known.iter().any(|name| name == key)) {
        return Err(format!("Unknown field {unknown}"));
    }
    let mut kept = Object::new();
    for (field, name) in fields.iter().zip(known) {
        let label = field.at("label").as_str().filter(|label| !label.is_empty());
        let label = label.unwrap_or(&name);
        let value = values.at(&name);
        if value.is_nullish() || value.as_str() == Some("") {
            if field.at("required").is_truthy() {
                return Err(format!("{label} is required"));
            }
            continue;
        }
        if let Some(problem) = problem(field, value) {
            return Err(format!("{label}: {problem}"));
        }
        kept.insert(name, value.clone());
    }
    Ok(kept)
}

/// The card and the message it is on, whose run the reader started.
struct Asked {
    /// The column as it is stored, opened.
    stored: Vec<Value>,
    block: Object,
    bot: Option<String>,
    run: String,
}

/// The card while it waits for this person. The answer goes to the run's own tool call, so only
/// that run's user gives it.
async fn open(tx: &Transaction, reader: &Reader<'_>, message: &str) -> Result<Asked, Error> {
    let sql = r#"SELECT "blocks", "botId", "runId" FROM "messages"
        WHERE "id" = $1 AND "threadId" = $2 AND "role" = 'bot' AND "runId" IS NOT NULL"#;
    let row = tx.first(sql, &[&message, &reader.thread]).await?;
    let row = row.ok_or_else(closed)?;
    let services = reader.services;
    let at = place(reader, message);
    let stored = blocks::open(services.db.vault(), &at, "blocks", row.try_get(0)?).await?;
    let blocks = Blocks::of(services, message, stored.clone()).all;
    let card = blocks.iter().find(|block| kind(block) == Some(KIND));
    let card = card.and_then(|card| checked(services, std::slice::from_ref(card)));
    let card = card.and_then(|cards| cards.into_iter().next());
    let (Some(Value::Object(block)), Value::Array(stored)) = (card, stored) else {
        return Err(closed());
    };
    let run: String = row.try_get(2)?;
    let sql = r#"SELECT 1 FROM "runs"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "status" = 'running'"#;
    let params: [&dyn Param; 3] = [&run, &reader.space, &reader.viewer];
    let is_own = tx.first(sql, &params).await?.is_some();
    let text = |name| block.get(name).and_then(Value::as_str);
    let ends = text("expiresAt").and_then(instant);
    let waits = text("status") == Some("pending");
    if !is_own || !waits || ends.is_some_and(|ends| ends <= Timestamp::now().0) {
        return Err(closed());
    }
    Ok(Asked {
        stored,
        block,
        bot: row.try_get(1)?,
        run,
    })
}

fn place<'a>(reader: &Reader<'a>, message: &'a str) -> RowRef<'a> {
    RowRef {
        id: message,
        owner: reader.thread,
        space_id: Some(reader.space),
    }
}

/// Closes a tool's question with the person's answer: `values` accept it, and nothing declines.
/// They are sealed to the waiting call's own key before they are written, so the row, its events
/// and every reader of the chat hold only a box that call alone opens. Answers the event to tell
/// of.
pub async fn answer(
    db: &Scoped,
    reader: &Reader<'_>,
    message: &str,
    values: Option<&Value>,
) -> Result<Option<i32>, Error> {
    let tx = db.begin(locking()).await?;
    let sql = r#"SELECT "id" FROM "threads" WHERE "id" = $1 FOR UPDATE"#;
    tx.execute(sql, &[&reader.thread]).await?;
    let asked = open(&tx, reader, message).await?;
    let mut block = asked.block;
    let status = match values {
        None => "declined",
        Some(values) => {
            let fields = block.get("question").map(|question| question.at("fields"));
            let fields = fields.and_then(Value::as_array).unwrap_or_default();
            let kept = values_for(fields, values)
                .map_err(|reason| ClientError::new(Kind::BadRequest, reason))?;
            let key = block.get("publicKey").and_then(Value::as_str);
            let sealed = sealed_box::seal(key.unwrap_or_default(), &json_text(&Value::from(kept)))?;
            block.insert("sealedValues", sealed);
            "accepted"
        }
    };
    block.insert("status", status);
    let Some(bot) = asked.bot else {
        return Ok(None);
    };
    let is_card = |block: &Value| kind(block) == Some(KIND);
    let stored = asked.stored.into_iter().map(|entry| match is_card(&entry) {
        true => block.clone().into(),
        false => entry,
    });
    let stored: Vec<Value> = stored.collect();
    let content = [("blocks", Content::Json(Value::from(stored.clone()).into()))];
    let vault = reader.services.db.vault();
    let at = place(reader, message);
    let sealed = vault.seal(&MESSAGE, &at, Write::Update, &content).await?;
    let [(_, plain)] = content;
    let written = sealed.values.into_iter().next().unwrap_or(plain);
    let sql = r#"UPDATE "messages" SET "blocks" = $2, "searchTokens" = COALESCE($3, "searchTokens") WHERE "id" = $1"#;
    tx.execute(sql, &[&message, &written, &sealed.search_tokens])
        .await?;
    // The event log keeps no copy of the sealed answer, so taking it off the row removes it.
    let shown = stored.into_iter().filter(|block| kind(block).is_some());
    let shown = shown.map(|mut entry| {
        if let Value::Object(block) = &mut entry
            && block.get("kind").and_then(Value::as_str) == Some(KIND)
        {
            block.insert("sealedValues", Value::Undefined);
        }
        entry
    });
    let shown: Vec<Value> = shown.collect();
    let payload = present([
        ("messageId", message.into()),
        ("role", "bot".into()),
        ("blocks", shown.into()),
    ]);
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: &bot,
        run_id: Some(&asked.run),
        kind: "thread.message.updated",
        payload,
    };
    let seq = append(&reader.services.db, &tx, event).await?;
    tx.commit().await?;
    Ok(Some(seq))
}
