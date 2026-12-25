//! What a chat shows of runs that have not answered yet: the reply as it is written, the tools it
//! called and the helpers it started. Mirrors `projectMessages` in
//! `packages/core/src/messages/events.ts` for the events of runs that go on.

use rakazo_contract::value::Value;
use rakazo_core::js::{length, number_text, safe_integer, suffix, trim, trim_end};
use rakazo_db::value::Timestamp;

use super::blocks::{kind, present};

/// The kinds of events that are read for it.
pub const KINDS: [&str; 6] = [
    "thread.progress",
    "thread.subagent",
    "run.started",
    "run.waiting_input",
    "computer.takeover.requested",
    "agent.tool.called",
];
/// The latest moment a `Date` holds, in milliseconds.
const LATEST: i64 = 8_640_000_000_000_000;

pub struct Event {
    pub seq: i32,
    pub kind: String,
    pub payload: Value,
    pub bot: String,
    pub run: String,
    pub created: Timestamp,
}

/// A value as JavaScript writes it into a text.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number_text(*number),
        Value::Bool(value) => value.to_string(),
        Value::Array(all) => {
            let all = all.iter().map(text_of);
            all.collect::<Vec<_>>().join(",")
        }
        Value::Undefined | Value::Null => String::new(),
        Value::Object(_) | Value::Other(_) => "[object Object]".into(),
    }
}

fn is_on(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

struct Step {
    label: String,
    count: u32,
}

/// Text that is still being written, or a status in its place.
#[derive(Default)]
struct Line {
    text: String,
    /// Whether it says what the bot is doing, not what it replies.
    activity: bool,
    shown: bool,
    /// Tools called in the middle of the sentence, which show once it ends.
    pending: Vec<String>,
    retries: bool,
    quota_retry_at: Option<i64>,
}

enum Block {
    Thinking(String),
    Text(String),
    Steps(Vec<Step>),
    Progress(Line),
}

/// Whether the text can be followed by something else without cutting a clause.
fn ends_sentence(text: &str) -> bool {
    let closers = ['"', '\'', '”', '’', ')', ']'];
    let text = trim_end(text);
    trim(text).is_empty() || text.trim_end_matches(closers).ends_with(['.', '!', '?'])
}

/// A tool's name as steps show it.
fn label(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let lower = trim(&spaced).to_lowercase();
    let mut letters = lower.chars();
    match letters.next() {
        None => name.to_owned(),
        // JavaScript takes half of a character past the first 65,536, which has no capital.
        Some(first) if first.len_utf16() > 1 => lower,
        Some(first) => first.to_uppercase().chain(letters).collect(),
    }
}

fn push_text(blocks: &mut Vec<Block>, text: String) {
    match blocks.last_mut() {
        _ if text.is_empty() => {}
        Some(Block::Text(last)) => last.push_str(&text),
        _ => blocks.push(Block::Text(text)),
    }
}

fn push_tools(blocks: &mut Vec<Block>, names: Vec<String>) {
    let labels = names.iter().map(|name| label(name));
    let mut steps = match blocks.pop() {
        Some(Block::Steps(steps)) => steps,
        last => {
            blocks.extend(last);
            Vec::new()
        }
    };
    for label in labels {
        match steps.last_mut().filter(|last| last.label == label) {
            Some(last) => last.count += 1,
            None => steps.push(Step { label, count: 1 }),
        }
    }
    blocks.push(Block::Steps(steps));
}

fn pop_line(blocks: &mut Vec<Block>, wanted: impl Fn(&Line) -> bool) -> Option<Line> {
    match blocks.pop() {
        Some(Block::Progress(line)) if wanted(&line) => Some(line),
        last => {
            blocks.extend(last);
            None
        }
    }
}

fn think(blocks: &mut Vec<Block>, delta: &str) {
    match blocks.last_mut() {
        _ if delta.is_empty() => {}
        Some(Block::Thinking(text)) => text.push_str(delta),
        _ => blocks.push(Block::Thinking(delta.to_owned())),
    }
}

/// Adds what the run wrote or did.
fn progress(blocks: &mut Vec<Block>, payload: &Value) {
    // A status may sit above a sentence that is still being written. That one goes on with the
    // next update, with any steps that wait for its end.
    let overlay = pop_line(blocks, |line| line.activity);
    let tail = pop_line(blocks, |_| true);
    if let Some(delta) = payload.at("thinkingDelta").as_str() {
        think(blocks, delta);
        blocks.extend(tail.into_iter().chain(overlay).map(Block::Progress));
        return;
    }
    let activity = is_on(payload.at("activity"));
    let delta = payload.at("delta").as_str();
    let told = || delta.map_or_else(|| text_of(payload.at("text")), str::to_owned);
    // Starting over drops what was told, but the tools that waited on it are there.
    let mut previous = tail.unwrap_or_default();
    if is_on(payload.at("reset")) {
        blocks.retain(|block| !matches!(block, Block::Text(_) | Block::Progress(_)));
        if !previous.pending.is_empty() {
            push_tools(blocks, previous.pending);
        }
        previous = Line::default();
    } else if activity {
        // A status is a line of its own, and never holds or replaces the reply before it.
        if previous.activity || (!previous.pending.is_empty() && ends_sentence(&previous.text)) {
            if !previous.activity {
                push_text(blocks, previous.text);
            }
            if !previous.pending.is_empty() {
                push_tools(blocks, previous.pending);
            }
        } else if !previous.text.is_empty() {
            blocks.push(Block::Progress(previous));
        }
        let text = told();
        if !text.is_empty() {
            let retry = payload.at("quotaRetryAt").as_number();
            let retry = retry.and_then(safe_integer);
            blocks.push(Block::Progress(Line {
                text,
                activity,
                retries: is_on(payload.at("modelRetry")),
                quota_retry_at: retry.filter(|at| (1..=LATEST).contains(at)),
                ..Line::default()
            }));
        }
        return;
    }
    let mut text = previous.text;
    match delta {
        Some(delta) => text.push_str(delta),
        // The whole text, which includes what went before the steps.
        None => {
            let before = blocks.iter().map(|block| match block {
                Block::Text(text) => length(text),
                Block::Progress(line) => length(&line.text),
                Block::Thinking(_) | Block::Steps(_) => 0,
            });
            let before: usize = before.sum();
            let whole = told();
            text = suffix(&whole, length(&whole).saturating_sub(before)).to_owned();
        }
    }
    let shown = is_on(payload.at("shown"));
    settle(blocks, text, activity, shown, previous.pending);
}

/// Shows the text, and the tools once its sentence ends.
fn settle(
    blocks: &mut Vec<Block>,
    text: String,
    activity: bool,
    shown: bool,
    pending: Vec<String>,
) {
    if !pending.is_empty() && ends_sentence(&text) {
        if !activity {
            push_text(blocks, text);
        }
        push_tools(blocks, pending);
    } else if !text.is_empty() {
        blocks.push(Block::Progress(Line {
            text,
            activity,
            shown,
            pending,
            ..Line::default()
        }));
    }
}

fn tool(blocks: &mut Vec<Block>, name: String) {
    let overlay = pop_line(blocks, |line| line.activity);
    let mut line = pop_line(blocks, |_| true).unwrap_or_default();
    line.pending.push(name);
    settle(blocks, line.text, line.activity, line.shown, line.pending);
    blocks.extend(overlay.map(Block::Progress));
}

impl From<Block> for Value {
    fn from(block: Block) -> Self {
        let when = |holds: bool| if holds { true.into() } else { Value::Undefined };
        let shown = match block {
            Block::Thinking(text) => present([("kind", "thinking".into()), ("text", text.into())]),
            Block::Text(text) => present([("kind", "text".into()), ("text", text.into())]),
            Block::Steps(steps) => {
                let steps = steps.into_iter().map(|step| {
                    let step = [("label", step.label.into()), ("count", step.count.into())];
                    Value::from(present(step))
                });
                let steps: Vec<_> = steps.collect();
                present([("kind", "steps".into()), ("steps", steps.into())])
            }
            Block::Progress(line) => present([
                ("kind", "progress".into()),
                ("text", line.text.into()),
                ("activity", when(line.activity)),
                ("modelRetry", when(line.retries)),
                (
                    "quotaRetryAt",
                    line.quota_retry_at.map_or(Value::Undefined, Value::from),
                ),
                ("shown", when(line.shown)),
                (
                    "pendingToolNames",
                    match line.pending.is_empty() {
                        true => Value::Undefined,
                        false => line.pending.into(),
                    },
                ),
            ]),
        };
        shown.into()
    }
}

/// Where the newest event of a message was.
#[derive(Clone)]
struct Place {
    seq: i32,
    bot: String,
    run: String,
    created: Timestamp,
}

impl Place {
    fn message(self, thread: &str, id: String, blocks: Vec<Value>) -> Value {
        let message = present([
            ("id", id.into()),
            ("threadId", thread.into()),
            ("seq", self.seq.into()),
            ("role", "bot".into()),
            ("blocks", blocks.into()),
            ("botId", self.bot.into()),
            ("runId", self.run.into()),
            ("createdAt", self.created.iso().into()),
        ]);
        message.into()
    }
}

struct Helper {
    id: String,
    name: String,
    task: String,
    status: &'static str,
    progress: Value,
    result: Value,
    place: Place,
}

impl Helper {
    fn new(payload: &Value, place: Place) -> Self {
        let text = |name| text_of(payload.at(name));
        let given = |name| match payload.at(name).is_truthy() {
            true => text(name).into(),
            false => Value::Undefined,
        };
        Self {
            id: text("agentId"),
            name: text("name"),
            task: text("task"),
            status: match payload.at("status").as_str() {
                Some("completed") => "completed",
                Some("failed") => "failed",
                _ => "running",
            },
            progress: given("progress"),
            result: given("result"),
            place,
        }
    }

    /// A pause ends what a helper is doing, even when its run goes on later.
    fn stop(&mut self) {
        if self.status == "running" {
            self.status = "failed";
            self.result = "stopped".into();
        }
    }

    fn message(self, thread: &str) -> Value {
        let id = format!("subagent:{}", self.id);
        let block = present([
            ("kind", "subagent".into()),
            ("agentId", self.id.into()),
            ("name", self.name.into()),
            ("task", self.task.into()),
            ("status", self.status.into()),
            ("progress", self.progress),
            ("result", self.result),
        ]);
        self.place.message(thread, id, vec![block.into()])
    }
}

struct Reply {
    blocks: Vec<Block>,
    place: Place,
}

impl Reply {
    /// Drops the note that the run waits for its quota, and says whether nothing else is left.
    fn resumes_empty(&mut self) -> bool {
        let waits = |line: &Line| line.activity && line.quota_retry_at.is_some();
        self.blocks
            .retain(|block| !matches!(block, Block::Progress(line) if waits(line)));
        self.blocks.is_empty()
    }

    fn message(self, thread: &str) -> Value {
        let id = format!("progress:{}", self.place.run);
        let blocks = self.blocks.into_iter().map(Value::from).collect();
        self.place.message(thread, id, blocks)
    }
}

/// The messages that stand for these events, oldest first, beside the stored ones. `running` says
/// whether a run is working now.
pub fn messages(
    thread: &str,
    events: Vec<Event>,
    running: impl Fn(&str) -> bool,
    stored: &[Value],
) -> Vec<Value> {
    // Few runs go on at once, each with few helpers.
    let mut replies: Vec<Reply> = Vec::new();
    let mut helpers: Vec<Helper> = Vec::new();
    for event in events {
        let payload = event.payload;
        let place = Place {
            seq: event.seq,
            bot: event.bot,
            run: event.run,
            created: event.created,
        };
        let at = replies
            .iter()
            .position(|reply| reply.place.run == place.run);
        match event.kind.as_str() {
            "run.waiting_input" | "computer.takeover.requested" => {
                let of_run = |helper: &&mut Helper| helper.place.run == place.run;
                helpers.iter_mut().filter(of_run).for_each(Helper::stop);
                at.map(|at| replies.remove(at));
            }
            // The run no longer waits for its quota. What it had written stays.
            "run.started" => {
                if let Some(at) = at
                    && replies.get_mut(at).is_some_and(Reply::resumes_empty)
                {
                    replies.remove(at);
                }
            }
            "thread.subagent" => {
                let helper = Helper::new(&payload, place);
                match helpers.iter_mut().find(|known| known.id == helper.id) {
                    Some(known) => *known = helper,
                    None => helpers.push(helper),
                }
            }
            // A question is a card of its own, and its call can be recorded after the pause.
            "agent.tool.called" if payload.at("name").as_str() == Some("ask_user") => {}
            "agent.tool.called" | "thread.progress" => {
                let at = at.unwrap_or_else(|| {
                    replies.push(Reply {
                        blocks: Vec::new(),
                        place: place.clone(),
                    });
                    replies.len() - 1
                });
                if let Some(reply) = replies.get_mut(at) {
                    reply.place = place;
                    match event.kind.as_str() {
                        "thread.progress" => progress(&mut reply.blocks, &payload),
                        _ => tool(&mut reply.blocks, text_of(payload.at("name"))),
                    }
                }
            }
            _ => {}
        }
    }
    let ended = |helper: &&mut Helper| !running(&helper.place.run);
    helpers.iter_mut().filter(ended).for_each(Helper::stop);
    let shown = stored
        .iter()
        .flat_map(|message| message.at("blocks").as_array().unwrap_or_default())
        .filter(|block| kind(block) == Some("subagent"));
    let shown: Vec<_> = shown.map(|block| block.at("agentId").as_str()).collect();
    helpers.retain(|helper| !shown.contains(&Some(&helper.id)));
    let works = |reply: &Reply| {
        let mut blocks = reply.blocks.iter();
        blocks.any(|block| !matches!(block, Block::Text(_)))
    };
    let helpers = helpers.into_iter().map(|helper| helper.message(thread));
    let replies = replies.into_iter().filter(works);
    let replies = replies.map(|reply| reply.message(thread));
    helpers.chain(replies).collect()
}
