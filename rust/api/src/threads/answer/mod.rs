//! Answers a card a run waits on, on the card itself or with what a person typed next. Mirrors
//! `answerRunInput` and `answerWaitingRunWithTextInTransaction` in
//! `packages/db/src/threads/thread-ask.ts` and `choice-ask.ts` beside it.

mod approval;
mod draft;
mod secret;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{parse_json, trim};
use rakazo_db::columns::Columns;
use rakazo_db::content::models::TASK;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Queries, Transaction, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use self::approval::{Asking, Decision};
use super::asks::{asks_approval, pending};
use super::blocks::{asks_secret, is_question, present};
use super::messages::{Reader, author, call_of};
use super::write::{New, Row};
use super::{Event, append, hold, locking};
use crate::auth::audit;
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};
use crate::runs::ended::retire_intro;
use crate::runs::{APART, wake};

/// How the key of a routine's run starts that only says hello.
const CHECK_IN: &str = "strategic-initiative:";
/// The choice that opens an import instead of being picked.
const IMPORT: &str = "agent-import";

/// The question to answer, and what answers it.
#[derive(Clone, Copy)]
pub struct Answer<'a> {
    pub run: &'a str,
    /// The message with the card.
    pub card: &'a str,
    pub text: &'a str,
    /// The message the person typed the answer in.
    pub message: Option<&'a str>,
    /// The action the person saw the card ask about.
    pub effect: Option<&'a str>,
    /// The options they picked of a card that takes several.
    pub picked: Option<&'a [Value]>,
    /// Names the voice call they said it in.
    pub nonce: Option<&'a str>,
    /// What they filled in on a card that asks for a login.
    pub fields: &'a Value,
    pub username: Option<&'a str>,
    /// The login is for this run alone.
    pub forget: bool,
    /// They turn down a request for a secret.
    pub dismiss: bool,
}

impl<'a> Answer<'a> {
    /// What a person typed in a message of the chat, without space around it.
    pub fn typed(run: &'a str, card: &'a str, text: &'a str, message: Option<&'a str>) -> Self {
        Self {
            run,
            card,
            text,
            message,
            effect: None,
            picked: None,
            nonce: None,
            fields: &Value::Undefined,
            username: None,
            forget: false,
            dismiss: false,
        }
    }

    /// What a person did on the card.
    pub fn given(input: &'a Value) -> Self {
        let text = |name| input.at(name).as_str();
        let answer = input.at("answer");
        let picked = answer.at("selectedIds").as_array();
        let typed = match picked {
            Some(_) => answer.at("otherAnswer"),
            None => answer,
        };
        Self {
            effect: text("approvalEffectId").filter(|effect| !effect.is_empty()),
            picked,
            nonce: text("clientNonce"),
            fields: input.at("fields"),
            username: text("username"),
            forget: input.at("remember") == &Value::Bool(false),
            dismiss: input.at("dismiss").is_truthy(),
            ..Self::typed(
                text("runId").unwrap_or_default(),
                text("messageId").unwrap_or_default(),
                typed.as_str().unwrap_or_default(),
                None,
            )
        }
    }
}

/// The card of a run that waits for the person who answers it.
struct Card {
    bot: String,
    ask: Value,
    /// Where it is among the blocks of its message.
    at: usize,
    message: Row,
    trigger: String,
    /// Whether what the run is to do is in no message of a conversation.
    apart: bool,
    checkpoint: Option<String>,
    /// The run is a bot's greeting, so that answering it starts a turn of the person.
    greets: bool,
    task: Task,
}

struct Task {
    id: String,
    space: String,
    thread: String,
    /// What the run is to do, as it is stored.
    prompt: String,
}

impl Card {
    /// Finds what the answer is for. An answer goes on with the run's own credentials and rules, so
    /// in a Space of several people only the one the run works for answers its cards.
    async fn find(
        db: &impl Queries,
        reader: &Reader<'_>,
        answer: &Answer<'_>,
    ) -> Result<Option<Self>, Error> {
        // A helper in the background asks under the message that started it.
        let sql = format!(
            r#"SELECT run."botId", run."checkpoint", run."trigger", run."clientNonce",
                run."trigger" IN {APART}, task."id", task."spaceId", task."threadId", task."prompt"
            FROM "runs" AS run JOIN "tasks" AS task ON task."id" = run."taskId"
            WHERE run."id" = $1 AND run."spaceId" = $2 AND run."userId" = $4 AND run."status" = 'waiting_input'
                AND (run."threadId" = $3 OR run."trigger" = 'helper' AND EXISTS (
                    SELECT 1 FROM "messages" AS source JOIN "threads" AS thread ON thread."id" = source."threadId"
                    WHERE source."id" = run."sourceMessageId" AND thread."id" = $3 AND thread."spaceId" = $2))"#
        );
        let Answer { run, card, .. } = answer;
        let place: [&dyn Param; 4] = [run, &reader.space, &reader.thread, &reader.viewer];
        let Some(row) = db.first(&sql, &place).await? else {
            return Ok(None);
        };
        let further: [&dyn Param; 2] = [card, run];
        let condition = r#"m."id" = $2 AND m."runId" = $3 AND m."role" = 'bot'"#;
        let messages = Row::all(db, reader, condition, &further).await?;
        let Some(message) = messages.into_iter().next() else {
            return Ok(None);
        };
        let Some((at, ask)) = pending(reader.services, &message.blocks(reader).all) else {
            return Ok(None);
        };
        let trigger: String = row.try_get(2)?;
        let nonce: Option<String> = row.try_get(3)?;
        let checks_in = nonce.is_some_and(|nonce| nonce.starts_with(CHECK_IN));
        Ok(Some(Self {
            bot: row.try_get(0)?,
            ask,
            at,
            message,
            greets: trigger == "created" || trigger == "routine" && checks_in,
            trigger,
            apart: row.try_get(4)?,
            checkpoint: row.try_get(1)?,
            task: Task {
                id: row.try_get(5)?,
                space: row.try_get(6)?,
                thread: row.try_get(7)?,
                prompt: row.try_get(8)?,
            },
        }))
    }

    fn actions(&self) -> &[Value] {
        self.ask.at("actions").as_array().unwrap_or_default()
    }
}

/// What a card asks for, with what the person made of it.
enum Meant {
    Permission(Box<Decision>),
    Secret,
    /// They turned the request for a secret down.
    Dismissed,
    Reply(Reply),
}

/// An answer to a question of the conversation.
struct Reply {
    /// The options it names, by their id and what the bot called them.
    chosen: Vec<(String, String)>,
    /// What the card shows as the answer.
    recorded: String,
    /// The options picked and what was written beside them, on a card that takes several.
    several: Option<String>,
}

/// The offered choice that text names, by its id or its label.
fn choice<'a>(answer: &str, offered: &'a [Value]) -> Option<&'a Value> {
    let answer = trim(answer);
    let text = |choice: &'a Value, name| choice.at(name).as_str().unwrap_or_default();
    let mut by_id = offered.iter();
    let by_id = by_id.find(|choice| text(choice, "id") == answer);
    let lower = answer.to_lowercase();
    let mut offered = offered.iter();
    by_id.or_else(|| offered.find(|choice| trim(text(choice, "label")).to_lowercase() == lower))
}

/// A choice's id, and what the bot called it, which the card can show in other words.
fn named(choice: &Value, checkpoint: Option<&str>) -> (String, String) {
    let id = choice.at("id").as_str();
    let offered = || {
        let kept: serde_json::Value = parse_json(checkpoint?).ok()?;
        let actions = kept.get("actions")?.as_array()?;
        let is_kept = kept.get("kind")? == "choice_ask_v1";
        let mut same = actions.iter().filter(|_| is_kept);
        let same = same.find(|action| action.get("id").and_then(|id| id.as_str()) == id)?;
        let label = same.get("label")?.as_str()?;
        (!label.is_empty()).then(|| label.to_owned())
    };
    let shown = || choice.at("label").as_str().unwrap_or_default().to_owned();
    let label = offered().unwrap_or_else(shown);
    (id.unwrap_or_default().to_owned(), label)
}

/// The options picked of a card that takes several.
fn several(card: &Card, answer: &Answer<'_>, picked: &[Value]) -> Result<Reply, Error> {
    let wrote = trim(answer.text);
    let chosen = card.actions().iter().filter(|action| {
        let id = action.at("id");
        id.as_str() != Some(IMPORT) && picked.contains(id)
    });
    let chosen: Vec<_> = chosen.collect();
    let takes = card.ask.at("multiple").is_truthy() && is_question(&card.ask);
    let fits = chosen.len() == picked.len() && !(chosen.is_empty() && wrote.is_empty());
    if !takes || !fits || answer.nonce.is_some() || card.ask.at("actions").is_undefined() {
        let message = "Select one or more of the offered options.";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    let labels = chosen
        .iter()
        .filter_map(|action| action.at("label").as_str());
    let labels: Vec<_> = labels.chain((!wrote.is_empty()).then_some(wrote)).collect();
    let checkpoint = card.checkpoint.as_deref();
    Ok(Reply {
        recorded: labels.join(", "),
        chosen: chosen
            .into_iter()
            .map(|one| named(one, checkpoint))
            .collect(),
        several: Some(wrote.to_owned()),
    })
}

impl Reply {
    fn read(card: &Card, answer: &Answer<'_>) -> Self {
        let chosen = choice(answer.text, card.actions());
        let id = chosen.and_then(|choice| choice.at("id").as_str());
        let checkpoint = card.checkpoint.as_deref();
        Self {
            recorded: id.unwrap_or(answer.text).to_owned(),
            chosen: chosen.iter().map(|one| named(one, checkpoint)).collect(),
            several: None,
        }
    }

    /// What the bot is told.
    fn told(&self, answer: &Answer<'_>) -> String {
        if self.several.is_none() && self.chosen.is_empty() {
            return answer.text.to_owned();
        }
        let chosen = self.chosen.iter();
        let chosen = chosen.map(|(id, label)| format!("Selected choice {id}: {label}"));
        let wrote = self.several.as_ref().filter(|wrote| !wrote.is_empty());
        let wrote = wrote.map(|wrote| format!("Other: {wrote}"));
        chosen.chain(wrote).collect::<Vec<_>>().join("\n")
    }
}

/// Reads the answer for its card. Nothing when it does not fit it.
async fn read(
    call: &Call,
    tx: &Transaction,
    card: &Card,
    answer: &Answer<'_>,
) -> Result<Option<Meant>, Error> {
    let ask = &card.ask;
    let (approval, asks_secret) = (asks_approval(ask), asks_secret(ask));
    // Another device may have answered the question before while this answer was spoken.
    let spoken = answer.nonce.and_then(call_of).is_some();
    if spoken && (approval || asks_secret) {
        return Ok(None);
    }
    let effect = ask.at("approvalEffectId").as_str();
    if answer.effect.is_some() && (!approval || answer.effect != effect) {
        return Ok(None);
    }
    let several = answer.picked.map(|picked| several(card, answer, picked));
    let several = several.transpose()?;
    if answer.dismiss {
        let turns_down = asks_secret && answer.text.is_empty();
        if !turns_down || !secret::is_awaited(call, tx, answer.run).await? {
            return Ok(None);
        }
    }
    let gives_login = asks_secret && !answer.dismiss && secret::is_login(ask);
    let fills_in = !answer.fields.is_undefined() || answer.username.is_some() || answer.forget;
    if fills_in && !gives_login {
        return Ok(None);
    }
    if answer.dismiss {
        return Ok(Some(Meant::Dismissed));
    }
    if asks_secret {
        let value = secret::value(&call.services.contract, ask, answer)?;
        return Ok(value.map(|_| Meant::Secret));
    }
    if approval {
        let of = Asking {
            run: answer.run,
            bot: &card.bot,
        };
        let decision = Decision::read(call, tx, &of, ask, answer.text).await?;
        return Ok(decision.map(|decision| Meant::Permission(Box::new(decision))));
    }
    let reply = several.unwrap_or_else(|| Reply::read(card, answer));
    Ok(Some(Meant::Reply(reply)))
}

/// An answer that a run goes on with.
pub struct Committed {
    seq: i32,
    decision: Option<Box<Decision>>,
}

/// Has the run go on with the answer, unless its card no longer waits for it. The caller holds the
/// chat.
pub async fn commit(
    call: &Call,
    tx: &Transaction,
    reader: &Reader<'_>,
    answer: &Answer<'_>,
    prepared: Option<&secret::Prepared>,
) -> Result<Option<Committed>, Error> {
    let Some(card) = Card::find(tx, reader, answer).await? else {
        return Ok(None);
    };
    let Some(meant) = read(call, tx, &card, answer).await? else {
        return Ok(None);
    };
    // An answer to a bot's greeting starts a turn of the person who gave it.
    let starts = card.greets && matches!(meant, Meant::Reply(_));
    if !go_on(tx, &card, answer, &meant, starts).await? {
        return Ok(None);
    }
    if starts && card.trigger == "created" {
        retire_intro(call, tx, answer.run).await?;
    }
    if !matches!(meant, Meant::Secret | Meant::Dismissed) {
        say(tx, reader, &card, answer).await?;
    }
    match &meant {
        Meant::Permission(decision) => {
            let of = Asking {
                run: answer.run,
                bot: &card.bot,
            };
            decision.settle(call, tx, &of).await?;
        }
        Meant::Secret => secret::keep(call, tx, prepared, &card, answer.run).await?,
        Meant::Dismissed => {
            secret::turn_down(call, tx, answer.run).await?;
            let told = "The user dismissed this request.";
            card.tell(call, tx, told, card.apart).await?;
        }
        Meant::Reply(reply) => {
            let told = reply.told(answer);
            card.tell(call, tx, &told, card.apart && !starts).await?;
        }
    }

    let Card {
        bot,
        ask,
        at,
        message,
        ..
    } = card;
    let id = message.id.clone();
    let shown = |index, block: &Value| {
        let mut shown = block.as_object().filter(|_| index == at)?.clone();
        shown.insert("status", "answered");
        meant.show(answer, &ask, &mut shown);
        Some(shown.into())
    };
    let Some(blocks) = message.change(tx, reader, shown).await? else {
        return Ok(None);
    };
    let seq = updated(tx, reader, &bot, answer.run, &id, blocks).await?;
    let decision = match meant {
        Meant::Permission(decision) => Some(decision),
        _ => None,
    };
    Ok(Some(Committed { seq, decision }))
}

impl Meant {
    /// Puts the answer on its card.
    fn show(&self, answer: &Answer<'_>, asked: &Value, card: &mut Object) {
        let recorded = match self {
            Self::Permission(decision) => decision.choice,
            Self::Secret | Self::Dismissed => "",
            Self::Reply(reply) => &reply.recorded,
        };
        card.insert("answer", recorded);
        let message = answer.message.filter(|_| !matches!(self, Self::Secret));
        if let Some(message) = message {
            card.insert("answerMessageId", message);
        }
        match self {
            Self::Permission(decision) => decision.show(asked, card),
            Self::Dismissed => card.insert("dismissed", true),
            Self::Secret if answer.forget => card.insert("remembered", false),
            Self::Secret => {}
            Self::Reply(reply) => {
                let Some(wrote) = &reply.several else {
                    return;
                };
                if !wrote.is_empty() {
                    card.insert("otherAnswer", wrote.as_str());
                }
                let ids = reply.chosen.iter().map(|(id, _)| id.clone());
                card.insert("selectedIds", ids.collect::<Vec<_>>());
            }
        }
    }
}

/// Lets the run be worked on again, and answers whether it still waited.
async fn go_on(
    tx: &Transaction,
    card: &Card,
    answer: &Answer<'_>,
    meant: &Meant,
    starts: bool,
) -> Result<bool, Error> {
    let mut changes = Columns::default();
    if starts {
        changes.set("trigger", "user");
        changes.set_given("sourceMessageId", answer.message.map(str::to_owned));
    }
    if matches!(meant, Meant::Reply(_)) && !card.actions().is_empty() {
        changes.set("checkpoint", None::<String>);
    }
    changes.set("updatedAt", Timestamp::now());
    let mut params: Vec<&dyn Param> = vec![&answer.run];
    params.extend(changes.params());
    let sql = format!(
        r#"UPDATE "runs" SET "status" = 'queued', {} WHERE "id" = $1 AND "status" = 'waiting_input'"#,
        changes.assigned(2)
    );
    Ok(tx.execute(&sql, &params).await? == 1)
}

impl Card {
    /// Tells the run what was answered. What a run apart from the conversation is to do is in no
    /// message, so that is told again.
    async fn tell(
        &self,
        call: &Call,
        tx: &Transaction,
        told: &str,
        again: bool,
    ) -> Result<(), Error> {
        let task = &self.task;
        let at = RowRef {
            id: &task.id,
            owner: &task.thread,
            space_id: Some(&task.space),
        };
        let vault = call.services.db.vault();
        let prompt = if again {
            let before = vault.open_text(&TASK, &at, "prompt", task.prompt.clone());
            let before = before.await?;
            let question = trim(self.ask.at("text").as_str().unwrap_or_default());
            let answered = format!("{question}\nAnswer: {told}");
            match trim(&before) {
                "" => answered,
                before => format!("{before}\n\n{answered}"),
            }
        } else {
            told.to_owned()
        };
        let content = [("prompt", Content::Text(prompt))];
        let sealed = vault.seal(&TASK, &at, Write::Update, &content).await?;
        let [(_, plain)] = content;
        let prompt = sealed.values.into_iter().next().unwrap_or(plain);
        let sql = r#"UPDATE "tasks" SET "prompt" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
        tx.execute(sql, &[&task.id, &prompt, &Timestamp::now()])
            .await?;
        Ok(())
    }
}

/// Keeps an answer that was spoken in a call as a message, like everything else said there.
async fn say(
    tx: &Transaction,
    reader: &Reader<'_>,
    card: &Card,
    answer: &Answer<'_>,
) -> Result<(), Error> {
    let Some(voice_call) = answer.nonce.and_then(call_of) else {
        return Ok(());
    };
    let said = present([("kind", "text".into()), ("text", answer.text.into())]);
    let mut more = Columns::default();
    more.set("botId", card.bot.clone());
    more.set("runId", answer.run.to_owned());
    more.set_given("clientNonce", answer.nonce.map(str::to_owned));
    let new = New {
        blocks: vec![said.clone().into()],
        quotes: None,
        more,
    };
    let message = new.add(tx, reader).await?;
    let payload = present([
        ("messageId", message.id.into()),
        ("role", "user".into()),
        ("blocks", vec![Value::from(said)].into()),
        ("callId", voice_call.into()),
        ("author", author(tx, reader).await?),
    ]);
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: &card.bot,
        run_id: Some(answer.run),
        kind: "thread.message.created",
        payload,
    };
    append(&reader.services.db, tx, event).await?;
    Ok(())
}

/// Answers a card for the person who has it before them, and answers whether it still waited.
pub async fn give(call: &Call, thread: &str, answer: &Answer<'_>) -> Result<bool, Error> {
    let services = &call.services;
    let reader = Reader::of(call, thread);
    services.db.vault().load_keys(&call.actor.space_id).await;
    let committed = retry_conflicts(|| async {
        let card = match answer.dismiss {
            true => None,
            false => Card::find(&call.db, &reader, answer).await?,
        };
        let card = card.filter(|card| asks_secret(&card.ask));
        let prepared = match card {
            Some(card) => secret::prepare(call, card, answer).await?,
            None => None,
        };
        let tx = call.db.begin(locking()).await?;
        hold(&tx, thread).await?;
        let committed = commit(call, &tx, &reader, answer, prepared.as_ref()).await?;
        if committed.is_some() {
            tx.commit().await?;
        }
        Ok::<_, Error>(committed)
    });
    let Some(Committed { seq, decision }) = committed.await? else {
        return Ok(false);
    };
    let Services {
        db, log, signals, ..
    } = &**services;
    if let Some(decision) = &decision {
        let metadata = [
            ("decision", decision.told),
            ("effectKind", &decision.kind),
            ("effectId", &decision.effect),
            ("runId", answer.run),
        ];
        let metadata = metadata.map(|(name, value)| (name.to_owned(), value.into()));
        let event = audit::Event {
            name: "approval.decided",
            metadata: metadata.into_iter().collect(),
        };
        audit::record(db, log, &call.actor, &call.caller, &event).await;
    }
    signals.thread_changed(thread, seq);
    let space = &call.actor.space_id;
    if decision.is_some_and(|decision| decision.allows_recipients()) {
        signals.space_changed(space, "mail");
    }
    signals.space_changed(space, "runs");
    wake(call, answer.run).await;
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
