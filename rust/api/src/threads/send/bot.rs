//! Sends a message into a chat with one bot.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::Row;
use rakazo_db::columns::Columns;
use rakazo_db::query::Queries;
use rakazo_db::text::stored;
use rakazo_db::value::{Param, Timestamp};

use super::files::{Files, Place};
use super::{Done, Post, Run, Said, no_model, points};
use crate::roster::ACTIVE;
use crate::rpc::error::Error;
use crate::runs::stop::{Part, stop};
use crate::runs::{APART, HOLDING, HOLDS_CHAT, Queued, superseded};
use crate::threads::answer::{Answer, commit};
use crate::threads::asks::{Typed, answered};
use crate::threads::blocks::present;
use crate::threads::follow_up::steer;
use crate::threads::hold;
use crate::threads::point::assert_own;
use crate::threads::retire::retire;
use crate::threads::write::link;

/// A run of the chat that has not ended.
pub struct Active {
    pub id: String,
    pub task: String,
    pub bot: String,
    pub status: String,
    pub updated: Timestamp,
    /// Whether it works for the sender. It acts with their accounts, so only their messages may
    /// go into it.
    pub is_own: bool,
    /// Whether it is part of the conversation.
    pub talks: bool,
    /// Whether it holds up what comes after it.
    pub holds: bool,
    /// Whether it knows of the chat's messages only what it is told.
    is_told: bool,
}

impl Active {
    pub async fn all(post: &Post<'_>, bots: &[String]) -> Result<Vec<Self>, Error> {
        let sql = format!(
            r#"SELECT run."id", run."taskId", run."botId", run."status", run."updatedAt", run."userId" = $3,
                run."trigger" NOT IN {APART}, run."status" IN {HOLDING} AND {HOLDS_CHAT},
                run."trigger" IN ('created', 'routine')
            FROM "runs" AS run
            WHERE run."threadId" = $1 AND run."botId" = ANY($2) AND run."status" IN {ACTIVE}"#
        );
        let reader = post.reader;
        let params: [&dyn Param; 3] = [&reader.thread, &bots, &reader.viewer];
        let rows = post.tx.rows(&sql, &params).await?;
        rows.iter().map(Self::read).collect()
    }

    fn read(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            task: row.try_get(1)?,
            bot: row.try_get(2)?,
            status: row.try_get(3)?,
            updated: row.try_get(4)?,
            is_own: row.try_get(5)?,
            talks: row.try_get(6)?,
            holds: row.try_get(7)?,
            is_told: row.try_get(8)?,
        })
    }

    /// Whether it waits for the sender to answer.
    pub fn asks(&self) -> bool {
        self.is_own && self.status == "waiting_input"
    }

    /// Whether messages can go into it.
    fn listens(&self) -> bool {
        self.talks && self.status != "waiting_input"
    }

    /// Whether the sender's message goes into it.
    pub fn joins(&self) -> bool {
        self.is_own && self.listens()
    }

    fn at_screen(&self) -> bool {
        self.status == "waiting_takeover"
    }

    /// The run as what takes the message up. One that goes on with an answer waits for a worker
    /// again.
    pub fn taken(&self, is_answered: bool) -> Run {
        Run {
            id: self.id.clone(),
            task: self.task.clone(),
            is_due: is_answered || self.at_screen() || self.status == "queued",
        }
    }
}

impl Post<'_> {
    /// The run the message answers by replying to its question.
    pub fn asked<'a>(&self, active: &'a [Active]) -> Option<&'a str> {
        let question = self.words.reply.question.as_ref()?;
        let mut asking = active.iter().filter(|run| run.asks());
        let asking = asking.find(|run| run.id == *question)?;
        Some(&asking.id)
    }

    /// Has the run go on with the message as its answer, and answers whether it did. One whose
    /// question the message passes over ends.
    pub async fn answer(&self, said: &Said, run: &Active) -> Result<bool, Error> {
        let text = trim(&self.words.text);
        if text.is_empty() {
            return Ok(false);
        }
        let (tx, reader, message) = (self.tx, self.reader, &said.message);
        let typed = Typed {
            before: Some(message.seq),
            replies_to: self.words.reply.to.as_deref(),
        };
        if let Some(card) = answered(tx, reader, &run.id, typed).await? {
            let answer = Answer::typed(&run.id, &card, text, Some(&message.id));
            let goes_on = commit(self.call, tx, reader, &answer, None).await?;
            if goes_on.is_some() {
                return Ok(true);
            }
        }
        retire(tx, reader, (&run.bot, &run.id), text, &message.id).await?;
        Ok(false)
    }

    /// Keeps what an answer brings along for a run that would not see it.
    pub async fn steer_answered(
        &self,
        said: &Said,
        run: &Active,
        brings: bool,
    ) -> Result<(), Error> {
        if brings && run.is_told {
            let message = &said.message.id;
            steer(self.tx, self.reader, message, &run.bot, Some(&run.id)).await?;
        }
        Ok(())
    }

    /// Keeps the message for a run under way.
    pub async fn steer(&self, said: &Said, run: &Active) -> Result<(), Error> {
        let joins = run.joins();
        if joins && run.at_screen() {
            // The person is done at the screen, which only the TypeScript API can take back.
            return Err(Error::Elsewhere);
        }
        let into = joins.then_some(run.id.as_str());
        steer(self.tx, self.reader, &said.message.id, &run.bot, into).await
    }

    /// Records a run of the bot for the message.
    pub async fn start(
        &self,
        said: &Said,
        bot: &str,
        prompt: String,
        nonce: Option<String>,
        mut more: Columns,
    ) -> Result<Run, Error> {
        let queued = Queued {
            bot,
            thread: self.reader.thread,
            user: self.reader.viewer,
            trigger: "user",
        };
        let (call, tx) = (self.call, self.tx);
        // Sealing hides from the database what it does not take, so that goes first.
        let prompt = stored(&prompt).into_owned();
        let task = queued.task(call, tx, prompt, &Columns::default()).await?;
        more.set_given("clientNonce", nonce);
        more.set("sourceMessageId", said.message.id.clone());
        Ok(Run {
            id: queued.run(call, tx, &task, &more).await?,
            task,
            is_due: true,
        })
    }

    /// The person's words and files as blocks.
    pub fn blocks(&self, files: &Files) -> Vec<Value> {
        let text = trim(&self.words.text);
        let text = (!text.is_empty()).then(|| {
            let block = present([("kind", "text".into()), ("text", text.into())]);
            Value::from(block)
        });
        let blocks = self.points.iter().cloned().chain(text);
        blocks.chain(files.blocks(self.given.as_files)).collect()
    }
}

/// The people a message alerts, who all have to read the bot's shared chat.
async fn assert_readers(
    post: &Post<'_>,
    bot: &str,
    member: Option<&str>,
    people: &[String],
) -> Result<(), Error> {
    let sql = r#"SELECT count(*) FROM "space_members" AS member JOIN "bots" AS bot ON bot."id" = $3
        WHERE member."spaceId" = $1 AND member."userId" = ANY($2) AND bot."access" <> 'selected'"#;
    let params: [&dyn Param; 3] = [&post.reader.space, &people, &bot];
    let row = post.tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    let known: i64 = row.try_get(0)?;
    match member.is_none() && known == people.len() as i64 {
        true => Ok(()),
        false => Err(Error::Missing),
    }
}

pub async fn send(post: &Post<'_>, bot: &str) -> Result<Option<Done>, Error> {
    let Post {
        call,
        tx,
        reader,
        given,
        ..
    } = post;
    let sql = r#"SELECT "memberUserId" FROM "threads" WHERE "id" = $1"#;
    let row = tx.first(sql, &[&reader.thread]).await?;
    let member: Option<String> = row.ok_or(Error::Missing)?.try_get(0)?;
    let member = member.as_deref();
    let people = (!given.people.is_empty()).then(|| given.people.clone());
    if let Some(people) = &people {
        assert_readers(post, bot, member, people).await?;
    }
    let files = Files::of(call, tx, given, &Place::Bot { id: bot, member }).await?;
    hold(tx, reader.thread).await?;
    if !post.points.is_empty() {
        assert_own(*tx, call, bot, reader.thread).await?;
        let mut images = post.points.iter().filter_map(points::image);
        if images.any(|image| !files.has_image(image)) {
            return Err(ClientError::new(Kind::BadRequest, "The picked image is missing.").into());
        }
    }
    let Some(routines) = post.record_routines().await? else {
        return Ok(None);
    };
    let bots = [bot.to_owned()];
    let active = Active::all(post, &bots).await?;
    let mut more = Columns::default();
    if let Some(device) = &given.device {
        more.set("nativeCalendarSessionId", call.session_id.clone());
        more.set("nativeCalendarDeviceDigest", device.clone());
    }
    let said = post.add(post.blocks(&files), people, more).await?;
    let is_free = routines.is_empty() && given.quotes.is_none();
    let done = |said, event, runs| {
        Ok(Some(Done {
            said,
            event,
            runs,
            routines,
            stopped: None,
        }))
    };
    if given.passes(bot) {
        let event = post.tell(&said, bot, None, Some(&[])).await?;
        return done(said, event, Vec::new());
    }
    if is_free
        && given.stops()
        && let Some(run) = active
            .iter()
            .min_by_key(|run| (!run.joins(), !run.listens()))
    {
        // As the button does. What was kept for a run goes with it, so the message is not.
        let own = run.is_own.then_some(run.id.as_str());
        if let Some(own) = own {
            link(tx, &said.message.id, own).await?;
        }
        let event = post.tell(&said, bot, own, None).await?;
        let stopped = stop(call, tx, reader.thread, Part::All(&bots, Some(bot))).await?;
        return Ok(Some(Done {
            said,
            event,
            runs: vec![run.taken(false)],
            routines: Vec::new(),
            stopped: Some(stopped),
        }));
    }
    if post.lacks_model {
        return Err(no_model());
    }

    // A question to somebody else stays on its card. What was recorded answers none.
    let asked = post.asked(&active);
    let mut runs = Vec::new();
    let brings = !files.is_empty() || !post.points.is_empty();
    for run in active.iter().filter(|run| run.asks()) {
        let is_meant = asked.is_none_or(|asked| asked == run.id) && !given.is_transcript;
        if is_meant && post.answer(&said, run).await? {
            post.steer_answered(&said, run, brings).await?;
            runs.push(run.taken(true));
        }
    }
    if let Some(first) = runs.first() {
        link(tx, &said.message.id, &first.id).await?;
        let told = post.tell(&said, bot, Some(&first.id), Some(&runs));
        let event = told.await?;
        return done(said, event, runs);
    }

    // A run that waits for its person at the screen holds up only what can go into it.
    let mut holding: Vec<_> = active
        .iter()
        .filter(|run| run.holds)
        .filter(|run| !run.at_screen() || run.talks && !given.is_transcript)
        .collect();
    holding.sort_by_key(|run| (!run.joins(), !run.talks));
    if let Some(run) = holding.first() {
        post.steer(&said, run).await?;
        // The message of somebody else waits for a run of its own, so it is never shown as part of
        // this one.
        let own = run.is_own.then_some(run.id.as_str());
        if let Some(own) = own {
            link(tx, &said.message.id, own).await?;
        }
        let event = post.tell(&said, bot, own, None).await?;
        return done(said, event, vec![run.taken(false)]);
    }

    let notes = post.points.iter().map(points::note);
    let words = notes.chain([post.words.own.clone()]);
    let words: Vec<_> = words.filter(|part| !part.is_empty()).collect();
    let prompt = files.prompt(&words.join("\n\n"));
    let nonce = given.nonce.as_ref();
    let nonce = nonce.map(|_| format!("send:{}", said.message.id));
    let run = post.start(&said, bot, prompt, nonce, Columns::default());
    let run = run.await?;
    link(tx, &said.message.id, &run.id).await?;
    let runs = vec![run];
    let own = runs.first().map(|run| run.id.clone());
    let told = post.tell(&said, bot, own.as_deref(), Some(&runs));
    let event = told.await?;
    if !active.is_empty() {
        let kept: Vec<_> = own.into_iter().collect();
        superseded::cancel(call, tx, reader.thread, &bots, &kept).await?;
    }
    done(said, event, runs)
}
