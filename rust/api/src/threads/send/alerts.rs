//! Tells a Space's members of a message in a chat they share. Mirrors `notifyMemberMessage` in
//! `packages/adapters/src/runs/lifecycle/run-notifications.ts`.

use std::sync::Arc;

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::js::{prefix, trim};
use rakazo_core::logging::inherit;
use rakazo_core::markdown::plain_text;
use rakazo_core::names::shown_name;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;

use super::{Given, Said, call_id};
use crate::push::{self, Notice, Sender};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};
use crate::threads::blocks::reaction;
use crate::threads::messages::Reader;

/// How much of a message an alert shows.
const SHOWN: usize = 180;

/// Whether another member it may alert has a Mac that gets notifications, which only the TypeScript
/// API sends.
pub async fn reach_desktops(
    call: &Call,
    reader: &Reader<'_>,
    given: &Given,
) -> Result<bool, Error> {
    let says = !trim(&given.text).is_empty() || given.quotes.is_some();
    if !call.services.site.apns || !says || call_id(given).is_some() {
        return Ok(false);
    }
    let sql = r#"SELECT 1 FROM "threads" AS thread
        JOIN "space_members" AS member ON member."spaceId" = thread."spaceId" AND member."userId" <> $3
        WHERE thread."id" = $1 AND thread."spaceId" = $2 AND thread."memberUserId" IS NULL
            AND ($4 OR member."userId" = ANY($5))
            AND EXISTS (SELECT 1 FROM "desktop_push_devices" WHERE "userId" = member."userId") LIMIT 1"#;
    let everyone = given.people.is_empty();
    let params: [&dyn Param; 5] = [
        &reader.thread,
        &reader.space,
        &reader.viewer,
        &everyone,
        &given.people,
    ];
    let system = call.services.db.system("find devices a message reaches");
    Ok(system.first(sql, &params).await?.is_some())
}

/// A message that others are told of.
struct News {
    services: Arc<Services>,
    space: String,
    thread: String,
    message: String,
    author: String,
    /// Whom it names, where it names anybody.
    people: Option<Vec<String>>,
    text: String,
}

/// Tells the open apps and the phones of whom the message is for. The sender does not wait for that.
pub fn tell(call: &Call, reader: &Reader<'_>, given: &Given, said: &Said) {
    let speaks = |block: &Value| {
        block
            .at("text")
            .as_str()
            .is_some_and(|text| !trim(text).is_empty())
    };
    let is_reaction = reaction("user", said.is_reply, &said.blocks, &Value::Undefined).is_some();
    if call_id(given).is_some() || is_reaction || !said.blocks.iter().any(speaks) {
        return;
    }
    let news = News {
        services: Arc::clone(&call.services),
        space: reader.space.to_owned(),
        thread: reader.thread.to_owned(),
        message: said.message.id.clone(),
        author: reader.viewer.to_owned(),
        people: said.people.clone(),
        text: said.text.clone(),
    };
    call.services.signals.tasks.spawn(inherit(async move {
        let log = news.services.log.clone();
        let told = async { news.tell().await.map_err(Error::into_failure) };
        log.best_effort("member message notification", told).await;
    }));
}

impl News {
    async fn tell(&self) -> Result<(), Error> {
        // A member's own chat has nobody else in it.
        let sql = r#"SELECT coalesce(bot."id", (SELECT member."botId" FROM "chat_group_members" AS member
                    WHERE member."groupId" = chat."id" ORDER BY member."createdAt", member."botId" LIMIT 1)),
                coalesce(chat."name", bot."name"), chat."id",
                chat."id" IS NULL AND NOT coalesce(bot."notifyOnFinish", true),
                (SELECT "name" FROM "user" WHERE "id" = $3), bot."id", bot."name", bot."color", bot."avatarSet"
            FROM "threads" AS thread LEFT JOIN "bots" AS bot ON bot."id" = thread."botId"
            LEFT JOIN "chat_groups" AS chat ON chat."id" = thread."groupId"
            WHERE thread."id" = $1 AND thread."spaceId" = $2 AND thread."externalConversationId" IS NULL
                AND thread."memberUserId" IS NULL"#;
        let system = self.services.db.system("tell members of a message");
        let params: [&dyn Param; 3] = [&self.thread, &self.space, &self.author];
        let Some(row) = system.first(sql, &params).await? else {
            return Ok(());
        };
        let Some(bot): Option<String> = row.try_get(0)? else {
            return Ok(());
        };
        let (name, group): (Option<String>, Option<String>) = (row.try_get(1)?, row.try_get(2)?);
        let (is_muted, author): (bool, Option<String>) = (row.try_get(3)?, row.try_get(4)?);
        let shown: Option<String> = row.try_get(5)?;
        let sender = match shown.filter(|_| group.is_none()) {
            Some(id) => Some(Sender {
                id,
                name: row.try_get(6)?,
                color: row.try_get(7)?,
                set: Some(row.try_get(8)?),
            }),
            None => None,
        };
        // A chat that somebody snoozed or muted keeps its news from them.
        let sql = r#"SELECT member."userId" FROM "space_members" AS member
            LEFT JOIN "bots" AS bot ON bot."id" = (SELECT "botId" FROM "threads" WHERE "id" = $1)
            LEFT JOIN "thread_reads" AS held ON held."threadId" = $1 AND held."userId" = member."userId"
            WHERE member."spaceId" = $2 AND member."userId" <> $3 AND ($4 OR member."userId" = ANY($5))
                AND (bot."access" IS DISTINCT FROM 'selected' OR member."role" = 'owner'
                    OR member."userId" = bot."userId" OR EXISTS (SELECT 1 FROM "bot_members" AS seat
                        WHERE seat."spaceId" = $2 AND seat."botId" = bot."id" AND seat."userId" = member."userId"))
                AND NOT coalesce(held."snoozedUntil" > $6, false) AND NOT coalesce(held."muted", $7)"#;
        let everyone = self.people.is_none();
        let people = self.people.clone().unwrap_or_default();
        let now = Timestamp::now();
        let params: [&dyn Param; 7] = [
            &self.thread,
            &self.space,
            &self.author,
            &everyone,
            &people,
            &now,
            &is_muted,
        ];
        let rows = system.rows(sql, &params).await?;
        let people = rows.iter().map(|row| Ok(row.try_get(0)?));
        let people: Vec<String> = people.collect::<Result<_, Error>>()?;
        if people.is_empty() {
            return Ok(());
        }
        let title = shown_name(name.as_deref().unwrap_or_default(), "Chat")?.to_owned();
        let author = shown_name(author.as_deref().unwrap_or_default(), "Someone")?;
        let text = format!("{author}: {}", self.text);
        // Laying out Markdown can take a while, so it keeps no call waiting.
        let failed = |_| Failure::new("A message could not be shortened");
        let text = tokio::task::spawn_blocking(move || plain_text(&text));
        let text = text.await.map_err(failed)?;
        let body = prefix(&text, SHOWN);
        let mut alert = json!({
            "kind": "completion",
            "title": prefix(&title, SHOWN),
            "body": body,
            "spaceId": self.space,
            "botId": bot,
            "threadId": self.thread,
        });
        if let (Some(alert), Some(group)) = (alert.as_object_mut(), &group) {
            alert.insert("groupId".to_owned(), group.as_str().into());
        }
        for user in &people {
            let publish = self.services.signals.alert(user, &alert);
            let publish = async { publish.await.map_err(Failure::from) };
            let log = &self.services.log;
            log.best_effort("chat alert publish", publish).await;
        }
        let notice = Notice {
            space: &self.space,
            thread: &self.thread,
            bot: &bot,
            message: Some(&self.message),
            group: group.as_deref(),
            title: &title,
            body,
            sender: sender.as_ref(),
        };
        push::deliver(&self.services, &notice, &people).await
    }
}
