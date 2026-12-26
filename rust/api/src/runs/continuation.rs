//! The run that answers what people said while their bot was busy. Mirrors
//! `createPendingSteeringRun` in `packages/db/src/threads/thread-steering.ts`.

use std::borrow::Cow;

use rakazo_db::columns::Columns;
use rakazo_db::content::RowRef;
use rakazo_db::query::{Queries, Transaction};

use super::{HOLDING, HOLDS_CHAT, Queued};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::is_paused;
use crate::threads::blocks::{Blocks, has, kind};
use crate::threads::history_prompt;

const PROMPT: &str = "Respond to the user's steering context.";
/// What comes from the app, or from the owner's own line to the bot.
const PRIVATE: &str = "private";

/// A message that waits.
struct Waiting {
    id: String,
    user: String,
    message: String,
    blocks: Blocks,
    /// What brought it, unless a person wrote it in the app.
    trigger: Option<String>,
    model: [Option<String>; 3],
}

impl Waiting {
    async fn all(
        call: &Call,
        tx: &Transaction,
        thread: &str,
        bot: &str,
    ) -> Result<Vec<Self>, Error> {
        let sql = r#"SELECT told."id", told."userId", told."messageId", message."blocks", told."originTrigger",
                told."modelProvider", told."modelId", told."thinkingLevel"
            FROM "steering_messages" AS told JOIN "messages" AS message ON message."id" = told."messageId"
            WHERE told."botId" = $1 AND told."runId" IS NULL AND message."threadId" = $2
            ORDER BY message."seq", told."id""#;
        let rows = tx.rows(sql, &[&bot, &thread]).await?;
        let mut all = Vec::with_capacity(rows.len());
        for row in &rows {
            let message: String = row.try_get(2)?;
            let at = RowRef {
                id: &message,
                owner: thread,
                space_id: Some(&call.actor.space_id),
            };
            all.push(Self {
                id: row.try_get(0)?,
                user: row.try_get(1)?,
                blocks: Blocks::open(&call.services, &at, row.try_get(3)?).await?,
                message,
                trigger: row.try_get(4)?,
                model: [row.try_get(5)?, row.try_get(6)?, row.try_get(7)?],
            });
        }
        Ok(all)
    }

    /// Where it came from. A run answers one such place, so that a group in another app is never
    /// told what the owner said in private.
    fn origin(&self) -> Cow<'_, str> {
        match self.trigger.as_deref() {
            Some(automatic @ ("webhook" | "routine")) => return automatic.into(),
            Some("messaging") => {}
            _ => return PRIVATE.into(),
        }
        let mut all = self.blocks.all.iter();
        let channel = all.find(|block| kind(block) == Some("channel_message"));
        let channel = channel.and_then(|block| block.at("channelId").as_str());
        match channel.filter(|channel| !channel.is_empty()) {
            Some(channel) => format!("channel:{channel}").into(),
            None if self.blocks.intact => PRIVATE.into(),
            // It may have come from a group.
            None => "channel:unknown".into(),
        }
    }

    /// Whether it was written in the app, as far as its row tells.
    fn is_of_app(&self) -> bool {
        let blocks = &self.blocks;
        self.trigger.is_none() && blocks.intact && !has(&blocks.all, &["channel_message"])
    }
}

/// Whether other work of the bot goes first. Work that starts by itself and has not begun lets
/// what a person said go ahead of it.
async fn is_held(
    tx: &Transaction,
    thread: &str,
    bot: &str,
    of_person: bool,
) -> Result<bool, Error> {
    let sql = format!(
        r#"SELECT 1 FROM "runs" AS run WHERE run."threadId" = $1 AND run."botId" = $2
            AND run."status" IN {HOLDING} AND {HOLDS_CHAT} AND NOT ($3 AND run."status" = 'queued'
                AND run."startedAt" IS NULL AND run."trigger" IN ('routine', 'bot_message')) LIMIT 1"#
    );
    let held = tx.first(&sql, &[&thread, &bot, &of_person]).await?;
    Ok(held.is_some())
}

/// Queues a run for what waits for this bot in this chat, unless something else goes first. It
/// answers one person, as whom it works; the others get theirs afterwards. The run starts once
/// this is committed and [`super::wake`] is told.
pub async fn queue(
    call: &Call,
    tx: &Transaction,
    thread: &str,
    bot: &str,
) -> Result<Option<String>, Error> {
    if is_paused(tx, &call.actor.space_id).await? {
        return Ok(None);
    }
    let waiting = Waiting::all(call, tx, thread, bot).await?;
    let origins: Vec<_> = waiting.iter().map(Waiting::origin).collect();
    let private = origins.iter().find(|origin| *origin == PRIVATE);
    let Some(mut origin) = private.or(origins.first()) else {
        return Ok(None);
    };
    let mut automatic = matches!(&**origin, "webhook" | "routine");
    if is_held(tx, thread, bot, !automatic).await? {
        // Nobody in a group waits because of what started by itself.
        let mut others = origins.iter().filter(|_| automatic);
        let channel = others.find(|origin| origin.starts_with("channel:"));
        match channel {
            Some(channel) if !is_held(tx, thread, bot, true).await? => origin = channel,
            _ => return Ok(None),
        }
        automatic = false;
    }
    let of_origin = waiting
        .iter()
        .zip(&origins)
        .filter(|(_, from)| *from == origin);
    let mut batch: Vec<_> = of_origin.map(|(waiting, _)| waiting).collect();
    let user = batch.first().map(|first| first.user.as_str());
    batch.retain(|waiting| Some(waiting.user.as_str()) == user);
    let (Some(first), Some(last)) = (batch.first(), batch.last()) else {
        return Ok(None);
    };
    let of_app = *origin == PRIVATE && batch.iter().all(|waiting| waiting.is_of_app());
    let queued = Queued {
        bot,
        thread,
        user: &first.user,
        trigger: match &**origin {
            origin if automatic => origin,
            _ if of_app => "follow_up",
            _ => "messaging",
        },
    };
    let prompt = if automatic {
        history_prompt::text(&last.blocks.all)
    } else {
        PROMPT.into()
    };
    let mut more = Columns::default();
    more.set("sourceMessageId", last.message.clone());
    // The model they all asked for.
    let [provider, model, thinking] = &first.model;
    let is_named = [provider, model].iter().all(|name| {
        let name = name.as_deref();
        name.is_some_and(|name| !name.is_empty())
    });
    if is_named && batch.iter().all(|waiting| waiting.model == first.model) {
        more.set("modelProvider", provider.clone());
        more.set("modelId", model.clone());
        more.set("thinkingLevel", thinking.clone());
        more.set("modelPinned", true);
    }
    let task = queued.task(call, tx, prompt, &Columns::default()).await?;
    let run = queued.run(call, tx, &task, &more).await?;
    let ids: Vec<String> = batch.iter().map(|waiting| waiting.id.clone()).collect();
    let sql = r#"UPDATE "steering_messages" SET "runId" = $2, "claimedAt" = NULL
        WHERE "id" = ANY($1) AND "runId" IS NULL"#;
    tx.execute(sql, &[&ids, &run]).await?;
    Ok(Some(run))
}
