//! Sends words to a helper at work. Mirrors `apps/api/src/threads/helper-reply.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::columns::Columns;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::{Done, Post, Run, no_model};
use crate::rpc::error::Error;
use crate::threads::blocks::present;
use crate::threads::follow_up::steer;
use crate::threads::target::{Chat, Target};
use crate::threads::{group, hold};

/// The bot's helper that works on what a message began, whose place are `$1` to `$4`.
const AT_WORK: &str = r#"FROM "runs" AS run JOIN "messages" AS source ON source."id" = run."sourceMessageId"
    WHERE run."spaceId" = $1 AND run."botId" = $2 AND run."sourceMessageId" = $3 AND source."threadId" = $4
        AND run."trigger" = 'helper' AND run."status" IN ('queued', 'leased', 'running')
        AND run."botOutcomeReturnedAt" IS NULL"#;

fn refused(kind: Kind, message: &str) -> Error {
    ClientError::new(kind, message).into()
}

fn over() -> Error {
    let message = "This helper is no longer working. Check the chat for updates.";
    refused(Kind::Conflict, message)
}

/// Adds the words to the chat that started the helper, and keeps them for it.
pub async fn send(post: &Post<'_>, target: &Target) -> Result<Done, Error> {
    let Post {
        tx, reader, given, ..
    } = post;
    let text = trim(&given.text);
    let is_plain = !given.has_files()
        && !given.mentions_any
        && post.routines.is_none()
        && given.quotes.is_none()
        && given.quote.is_none()
        && !given.from_page
        && !given.is_transcript;
    if text.is_empty() || !is_plain {
        let message = "Send text only when replying to a running helper.";
        return Err(refused(Kind::BadRequest, message));
    }
    if post.lacks_model {
        return Err(no_model());
    }
    let bots = match &target.chat {
        Chat::Bot(bot) => vec![bot.id.clone()],
        Chat::Group { id, .. } => group::bots(tx, reader, id).await?,
    };
    let reply = &post.words.reply;
    let (Some(message), Some(bot)) = (&reply.to, &reply.bot) else {
        return Err(over());
    };
    if !bots.contains(bot) {
        return Err(over());
    }
    // The chat before the helper's own, and then once more what may have ended meanwhile.
    hold(tx, reader.thread).await?;
    let place: [&dyn Param; 4] = [&reader.space, bot, message, &reader.thread];
    let sql = format!(r#"SELECT run."id", run."threadId" {AT_WORK} LIMIT 1"#);
    let row = tx.first(&sql, &place).await?.ok_or_else(over)?;
    let (id, thread): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    hold(tx, &thread).await?;
    let sql = format!(
        r#"SELECT run."taskId", run."status", run."userId" = $6, EXISTS (SELECT 1 FROM "runs" AS parent
            WHERE parent."id" = run."delegatedFromRunId" AND parent."threadId" = $4 AND parent."botId" = $2
                AND parent."userId" = $6 AND parent."trigger" IN ('user', 'follow_up', 'reaction'))
        {AT_WORK} AND run."id" = $5"#
    );
    let mut params = place.to_vec();
    let further: [&dyn Param; 2] = [&id, &reader.viewer];
    params.extend(further);
    let helper = tx.first(&sql, &params).await?.ok_or_else(over)?;
    if !helper.try_get::<_, bool>(2)? {
        let message = "Only the person who started this helper can reply.";
        return Err(refused(Kind::Forbidden, message));
    }
    // What a messaging app started could answer outside of this one.
    if !helper.try_get::<_, bool>(3)? {
        let message = "You can only reply to helpers started in this chat.";
        return Err(refused(Kind::Conflict, message));
    }
    let block = present([("kind", "text".into()), ("text", text.into())]);
    let said = post.add(vec![Value::from(block)], None, Columns::default());
    let said = said.await?;
    steer(tx, reader, &said.message.id, bot, Some(&id)).await?;
    if let Chat::Group { id, .. } = &target.chat {
        group::touch(tx, id).await?;
    }
    let runs = vec![Run {
        id,
        task: helper.try_get(0)?,
        is_due: helper.try_get::<_, &str>(1)? == "queued",
    }];
    let event = post.tell(&said, bot, None, Some(&runs)).await?;
    Ok(Done {
        said,
        event,
        runs,
        routines: Vec::new(),
        stopped: None,
    })
}
