//! What a person sends into a chat. Mirrors `apps/api/src/threads/thread-send.ts` and
//! `thread-dispatch.ts` beside it. Stopping work with a message, and handing the screen back with
//! one, are still the TypeScript API's.

mod alerts;
mod bot;
mod files;
mod group;
mod helper;
mod points;
mod receipt;
pub mod routines;
mod words;

use std::time::{Duration, Instant};

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{length, trim};
use rakazo_core::logging::Level;
use rakazo_core::messages::commands::is_stop;
use rakazo_db::columns::Columns;
use rakazo_db::content::history_text::framed_speech;
use rakazo_db::query::{Transaction, retry_conflicts};
use rakazo_db::value::Timestamp;
use serde_json::json;

use self::routines::Named;
use self::words::Words;
use super::blocks::present;
use super::messages::{Reader, author, call_of};
use super::target::{Chat, Target};
use super::write::{Added, New};
use super::{Event, append, locking};
use crate::bots::teaching;
use crate::models::setup::{Setup, has_own};
use crate::routes::given;
use crate::routes::native_device::device_of;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::runs;
use crate::runs::stop::Stopped;
use crate::spaces::assert_works;

/// How much text one message takes, in UTF-16 units.
const MOST: usize = 100_000;

/// A passage a person picked from a message, and what they say to it.
#[derive(Clone)]
struct Picked {
    message: String,
    text: String,
    comment: String,
}

/// What a person sends, as they wrote it.
pub struct Given {
    text: String,
    is_transcript: bool,
    files: Vec<String>,
    /// Whether pictures are sent as mere files.
    as_files: bool,
    bots: Vec<String>,
    people: Vec<String>,
    apps: Vec<String>,
    mentions_any: bool,
    /// Whether it is for the helper at work on the message it replies to.
    is_for_helper: bool,
    reply: Option<String>,
    quote: Option<String>,
    quotes: Option<Vec<Picked>>,
    from_page: bool,
    /// What was picked on the screen, as it came.
    points: Vec<Value>,
    nonce: Option<String>,
    /// The device it was written on, for what a run asks of that.
    device: Option<String>,
}

impl Given {
    pub fn read(call: &Call, input: &Value) -> Self {
        let named = |name| given(input, name).to_owned();
        let some = |name| Some(named(name)).filter(|text| !text.is_empty());
        let list = |name| input.at(name).as_array().unwrap_or_default();
        let mut sent = Self {
            text: named("text"),
            is_transcript: false,
            files: Vec::new(),
            as_files: given(input, "imageHandling") == "file",
            bots: Vec::new(),
            people: Vec::new(),
            apps: Vec::new(),
            mentions_any: !list("mentions").is_empty(),
            is_for_helper: input.at("helperReply").is_truthy(),
            reply: some("replyToMessageId"),
            quote: some("replyQuote"),
            quotes: None,
            from_page: input.at("fromPage").is_truthy(),
            points: list("pointSources").to_vec(),
            nonce: some("clientNonce"),
            device: some("nativeCalendarDeviceKey").and_then(|key| device_of(call, &key)),
        };
        let add = |ids: &mut Vec<String>, id: &str| {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        };
        for file in list("artifactIds").iter().filter_map(Value::as_str) {
            add(&mut sent.files, file);
        }
        for mention in list("mentions") {
            let id = mention.as_str().or_else(|| mention.at("id").as_str());
            let id = id.unwrap_or_default();
            match mention.at("kind").as_str() {
                None | Some("bot") => add(&mut sent.bots, id),
                Some("person") => add(&mut sent.people, id),
                Some("connector") => add(&mut sent.apps, id),
                Some(_) => {}
            }
        }
        if let Some(quotes) = input.at("replyQuotes").as_array() {
            let picked = quotes.iter().map(|quote| Picked {
                message: given(quote, "messageId").to_owned(),
                text: given(quote, "text").to_owned(),
                comment: given(quote, "comment").to_owned(),
            });
            sent.quotes = Some(picked.collect());
        }
        if let Some(speech) = some("meetingTranscript") {
            sent.text = framed_speech(&speech);
            sent.is_transcript = true;
        }
        sent
    }

    fn says_something(&self) -> bool {
        !trim(&self.text).is_empty() || self.has_files() || self.quotes.is_some()
    }

    fn has_files(&self) -> bool {
        !self.files.is_empty() || !self.points.is_empty()
    }

    /// Whether it only asks the bots to stop.
    fn stops(&self) -> bool {
        !self.has_files() && !self.is_transcript && is_stop(&self.text)
    }

    /// Whether a bot's own chat only tells people with it.
    fn passes(&self, bot: &str) -> bool {
        !self.people.is_empty() && !self.bots.iter().any(|named| named == bot)
    }
}

/// What a person is told of the message they sent.
pub struct Sent {
    seq: i32,
    /// The runs that take it up, with their tasks.
    runs: Vec<(String, String)>,
}

impl From<Sent> for Value {
    fn from(sent: Sent) -> Self {
        let first = sent.runs.first();
        let known =
            |text: Option<&String>| text.map_or(Self::Undefined, |text| text.as_str().into());
        let runs = sent.runs.iter().map(|(run, _)| Self::from(run.as_str()));
        let shown = present([
            ("taskId", known(first.map(|(_, task)| task))),
            ("runId", known(first.map(|(run, _)| run))),
            ("seq", sent.seq.into()),
            ("runIds", runs.collect::<Vec<_>>().into()),
        ]);
        shown.into()
    }
}

/// A run that takes a message up.
struct Run {
    id: String,
    task: String,
    /// Whether a worker has to be told.
    is_due: bool,
}

/// A message on its way into a chat.
struct Post<'a> {
    call: &'a Call,
    tx: &'a Transaction,
    reader: &'a Reader<'a>,
    given: &'a Given,
    words: Words,
    author: Value,
    /// What was picked on the screen, as the message keeps it.
    points: &'a [Value],
    /// Whether no model is there for a run that would start with it.
    lacks_model: bool,
    routines: Option<&'a Named>,
}

/// A message that is in the chat.
struct Said {
    message: Added,
    blocks: Vec<Value>,
    text: String,
    is_reply: bool,
    /// The people to alert, where the message names any.
    people: Option<Vec<String>>,
}

struct Done {
    said: Said,
    event: i32,
    runs: Vec<Run>,
    routines: Vec<String>,
    /// The work it stopped.
    stopped: Option<Stopped>,
}

fn no_model() -> Error {
    ClientError::new(Kind::BadRequest, "Connect a model to start a run.").into()
}

impl Post<'_> {
    async fn add(
        &self,
        blocks: Vec<Value>,
        people: Option<Vec<String>>,
        mut more: Columns,
    ) -> Result<Said, Error> {
        let reply = &self.words.reply;
        more.set_given("clientNonce", self.given.nonce.clone());
        more.set_given("replyToMessageId", reply.to.clone());
        more.set_given("replyQuote", reply.quote.clone());
        let new = New {
            blocks: blocks.clone(),
            quotes: self.words.quotes.clone().map(Value::from),
            more,
        };
        Ok(Said {
            message: new.add(self.tx, self.reader).await?,
            blocks,
            text: trim(&self.words.text).to_owned(),
            is_reply: reply.to.is_some(),
            people,
        })
    }

    /// Adds the message to what happened in the chat, as one of a run where that is the person's.
    async fn tell(
        &self,
        said: &Said,
        bot: &str,
        run: Option<&str>,
        runs: Option<&[Run]>,
    ) -> Result<i32, Error> {
        let ids = |ids: Vec<Value>| Value::from(ids);
        let known = |text: Option<&str>| text.map_or(Value::Undefined, Value::from);
        let (reply, quotes) = (&self.words.reply, self.words.quotes.clone());
        let people = said.people.as_ref();
        let people = people.map(|people| people.iter().map(|id| id.as_str().into()).collect());
        let runs = runs.map(|runs| runs.iter().map(|run| run.id.as_str().into()).collect());
        let spoken = call_id(self.given).filter(|_| !self.given.is_for_helper);
        let payload = present([
            ("messageId", said.message.id.as_str().into()),
            ("seq", said.message.seq.into()),
            ("role", "user".into()),
            ("blocks", said.blocks.clone().into()),
            ("author", self.author.clone()),
            ("callId", known(spoken.as_deref())),
            ("alertUserIds", people.map_or(Value::Undefined, ids)),
            ("replyToMessageId", known(reply.to.as_deref())),
            ("replyQuote", known(reply.quote.as_deref())),
            ("replyQuotes", quotes.map_or(Value::Undefined, ids)),
            ("replyPreview", reply.preview.clone()),
            ("runIds", runs.map_or(Value::Undefined, ids)),
        ]);
        let event = Event {
            space_id: self.reader.space,
            thread_id: self.reader.thread,
            bot_id: bot,
            run_id: run,
            kind: "thread.message.created",
            payload,
        };
        append(&self.call.services.db, self.tx, event).await
    }
}

/// The voice call it was spoken in.
fn call_id(given: &Given) -> Option<String> {
    given.nonce.as_deref().and_then(call_of)
}

/// Whether no model is there for the bots that a message goes to.
async fn lacks_model(call: &Call, target: &Target, given: &Given) -> Result<bool, Error> {
    let site = &call.services.site;
    if site.scripted || site.models.configured || !Setup::of(call).await?.missing(call) {
        return Ok(false);
    }
    let bots = match &target.chat {
        Chat::Bot(bot) if given.passes(&bot.id) => Vec::new(),
        Chat::Bot(bot) => vec![bot.id.clone()],
        Chat::Group { members, .. } => {
            let members: Vec<_> = members
                .iter()
                .map(|member| (member.bot.as_str(), member.name.as_str()))
                .collect();
            group::recipients_of(call, target, given, &members).await?
        }
    };
    for bot in bots {
        if !has_own(call, &bot).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What a message needs that is read before its chat is locked.
struct Ready<'a> {
    author: Value,
    points: Vec<Value>,
    lacks_model: bool,
    routines: Option<&'a Named>,
}

async fn commit(
    call: &Call,
    target: &Target,
    given: &Given,
    ready: &Ready<'_>,
) -> Result<Option<Done>, Error> {
    let reader = Reader::of(call, &target.thread);
    let tx = call.db.begin(locking()).await?;
    // The Space's lock goes before those of the group and the chat.
    assert_works(&tx, reader.space).await?;
    let post = Post {
        call,
        tx: &tx,
        reader: &reader,
        given,
        words: Words::read(&tx, &reader, given).await?,
        author: ready.author.clone(),
        points: &ready.points,
        lacks_model: ready.lacks_model,
        routines: ready.routines,
    };
    let done = match &target.chat {
        _ if given.is_for_helper => Some(helper::send(&post, target).await?),
        Chat::Bot(bot) => bot::send(&post, &bot.id).await?,
        Chat::Group { id, .. } => group::send(&post, id).await?,
    };
    if done.is_some() {
        tx.commit().await?;
    }
    Ok(done)
}

/// Sends the message into the chat that `input` names. Answers nothing when the routines that go
/// with it ran already for another message of the nonce.
pub async fn send(
    call: &Call,
    input: &Value,
    given: &Given,
    routines: Option<&Named>,
) -> Result<Option<Sent>, Error> {
    let (received, started) = (Timestamp::now(), Instant::now());
    let target = Target::get(call, input).await?;
    target.assert_shown(input)?;
    let resolved = started.elapsed();
    let lacks_model = lacks_model(call, &target, given).await?;
    if lacks_model && !given.stops() {
        return Err(no_model());
    }
    if let Chat::Bot(bot) = &target.chat
        && teaching::holds_chat(&call.db, &call.actor, &bot.id).await?
    {
        return Err(Refused::new("CONFLICT", 409, "Stop teaching first").into());
    }
    let admitted = started.elapsed();
    let sent = dispatch(call, &target, given, lacks_model, routines).await?;
    if let Some(sent) = &sent {
        let ms = |took: Duration| json!(took.as_millis() as u64);
        let mut timing = vec![
            ("run.received_unix_ms", json!(received.0)),
            ("run.send_resolve_ms", ms(resolved)),
            ("run.send_admission_ms", ms(admitted - resolved)),
            ("run.send_dispatch_ms", ms(started.elapsed() - admitted)),
        ];
        timing.extend(sent.runs.first().map(|(run, _)| ("run.id", json!(run))));
        let log = &call.services.log;
        log.emit(Level::Info, "run.send_timing", None, &timing);
    }
    Ok(sent)
}

/// Adds the message once for its nonce, and has the bots it is for take it up.
async fn dispatch(
    call: &Call,
    target: &Target,
    given: &Given,
    lacks_model: bool,
    routines: Option<&Named>,
) -> Result<Option<Sent>, Error> {
    let refused = |message| Err(ClientError::new(Kind::BadRequest, message).into());
    if given.is_transcript && length(&given.text) > MOST {
        return refused("The transcript is too long for one message.");
    }
    let reader = Reader::of(call, &target.thread);
    if let Some(sent) = receipt::replay(call, &reader, given).await? {
        return Ok(Some(sent));
    }
    if given.quote.is_some() && given.reply.is_none() {
        return refused("replyQuote requires replyToMessageId.");
    }
    if alerts::reach_desktops(call, &reader, given).await? {
        return Err(Error::Elsewhere);
    }
    let ready = Ready {
        points: points::blocks(&given.points)?,
        author: author(&call.db, &reader).await?,
        lacks_model,
        routines,
    };
    let attempt = || commit(call, target, given, &ready);
    let done = match retry_conflicts(attempt).await {
        Ok(Some(done)) => done,
        Ok(None) => return receipt::replay(call, &reader, given).await,
        Err(Error::Elsewhere) => return Err(Error::Elsewhere),
        // The same message at once may have won.
        Err(error) => {
            let sent = receipt::replay(call, &reader, given).await?;
            return sent.map(Some).ok_or(error);
        }
    };
    let sent = Sent {
        seq: done.said.message.seq,
        runs: (done.runs.iter())
            .map(|run| (run.id.clone(), run.task.clone()))
            .collect(),
    };
    if let Some(stopped) = done.stopped {
        stopped.finish(call).await?;
        return Ok(Some(sent));
    }
    let signals = &call.services.signals;
    signals.thread_changed(reader.thread, done.event);
    for run in &done.routines {
        runs::wake(call, run).await;
    }
    for run in done.runs.iter().filter(|run| run.is_due) {
        runs::wake(call, &run.id).await;
    }
    if !done.runs.is_empty() || !done.routines.is_empty() {
        signals.space_changed(reader.space, "runs");
    }
    alerts::tell(call, &reader, given, &done.said);
    Ok(Some(sent))
}
