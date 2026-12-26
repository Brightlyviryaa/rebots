//! What a member sees of several Spaces at once: their bots and the chats people have with a bot in
//! another app. Mirrors `listSpaceBotsForSpaces` in `packages/db/src/bots/bot-repository.ts` and
//! `packages/db/src/spaces/external-conversations.ts`. Both read with the system scope, so every
//! query names the Spaces.

use std::collections::HashMap;

use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_db::Row;
use rakazo_db::query::{Queries, Scoped};
use rakazo_db::value::Param;

use super::{NO_THREAD, STATE, State, active_runs, avatar_set, busy, may_edit, previews};
use crate::bots::{add_member_threads, visible};
use crate::routes::{moment, text};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::Column;

const POLICIES: Column = Column {
    table: "external_conversations",
    name: "automatedSenderPolicies",
    procedure: "spaces/list",
    path: &[
        "current",
        "externalConversations",
        "automatedSenderPolicies",
    ],
};

/// Some of the Spaces a member belongs to.
pub struct Places<'a> {
    pub ids: &'a [String],
    /// Those the member owns, where nothing is hidden from them.
    pub owned: &'a [String],
}

struct Bot {
    row: Row,
    id: String,
    space: String,
    private: bool,
    thread: Option<String>,
}

async fn read(db: &Scoped, places: &Places<'_>, user: &str) -> Result<Vec<Bot>, Error> {
    let sql = format!(
        r#"SELECT bot."id", bot."spaceId", bot."conversationMode" = 'private', thread."id", bot."userId",
            bot."name", bot."color", bot."avatarSet", bot."notifyOnFinish", bot."pinned", bot."sectionId",
            bot."parentBotId", bot."updatedAt", bot."access" = 'selected',
            (SELECT "role" FROM "bot_members" WHERE "botId" = bot."id" AND "userId" = $2),
            CASE WHEN latest."status" = 'failed' THEN latest."id" END, {STATE}
        FROM "bots" AS bot
        LEFT JOIN LATERAL (
            SELECT "id" FROM "threads" WHERE bot."conversationMode" <> 'private' AND "botId" = bot."id"
            UNION ALL
            SELECT "id" FROM "threads"
            WHERE bot."conversationMode" = 'private' AND "memberBotId" = bot."id" AND "memberUserId" = $2
        ) AS thread ON true
        LEFT JOIN "thread_reads" AS state ON state."threadId" = thread."id" AND state."userId" = $2
        LEFT JOIN LATERAL (
            SELECT "id", "status" FROM "runs"
            WHERE "threadId" = thread."id" AND "trigger" NOT IN ('bot_message', 'tickets')
            ORDER BY "createdAt" DESC, "id" DESC LIMIT 1
        ) AS latest ON true
        WHERE bot."spaceId" = ANY($1) AND bot."archivedAt" IS NULL AND (bot."spaceId" = ANY($3) OR {})
        ORDER BY bot."pinned" DESC, bot."position", bot."createdAt""#,
        visible("bot", "$2")
    );
    let params: [&dyn Param; 3] = [&places.ids, &user, &places.owned];
    let rows = db.rows(&sql, &params).await?.into_iter();
    let bots = rows.map(|row| {
        Ok(Bot {
            id: row.try_get(0)?,
            space: row.try_get(1)?,
            private: row.try_get(2)?,
            thread: row.try_get(3)?,
            row,
        })
    });
    bots.collect()
}

/// The bots that are not archived, each with a chat for this member, in the order each Space gave
/// them.
pub async fn bots(call: &Call, db: &Scoped, places: &Places<'_>) -> Result<Vec<Value>, Error> {
    let user = call.actor.user_id.as_str();
    let mut bots = read(db, places, user).await?;
    let mut new: HashMap<&str, Vec<String>> = HashMap::new();
    for bot in &bots {
        if bot.private && bot.thread.is_none() {
            new.entry(&bot.space).or_default().push(bot.id.clone());
        }
    }
    if !new.is_empty() {
        for (space, bots) in new {
            add_member_threads(db, space, user, &bots).await?;
        }
        bots = read(db, places, user).await?;
    }
    let ids: Vec<_> = bots.iter().map(|bot| bot.id.clone()).collect();
    let threads: Vec<_> = bots.iter().filter_map(|bot| bot.thread.clone()).collect();
    let (runs, newest) = tokio::try_join!(
        active_runs(db, &ids, Some(user)),
        previews::newest(&call.services, db, &threads),
    )?;
    let shown = bots.iter().map(|bot| {
        let row = &bot.row;
        let thread = bot.thread.as_deref().ok_or(NO_THREAD)?;
        let runs = runs.get(&bot.id).map_or(&[][..], Vec::as_slice);
        let here = || busy(runs.iter().filter(|run| run.thread == thread));
        let status = if bot.private { here() } else { busy(runs) };
        let waits = matches!(status, Some("waiting_input" | "waiting_takeover"));
        let failed = if waits { Value::Null } else { text(row, 15)? };
        let manages = row.try_get::<_, &str>(4)? == user || places.owned.contains(&bot.space);
        let role: Option<&str> = row.try_get(14)?;
        // This list does not tell a bot only its maker changes; changing it does.
        let edits = !bot.private && may_edit(row.try_get(13)?, true, role);
        let state = State::read(row, 16)?;
        let muted = match state.muted {
            Some(muted) => muted,
            None => !row.try_get::<_, bool>(8)?,
        };
        let (preview, changed) = match newest.get(thread) {
            Some((text, at)) => (text.as_str(), at.iso().into()),
            None => ("", moment(row, 12)?),
        };
        let mode = if bot.private { "private" } else { "shared" };
        let shown = [
            ("id", Value::from(bot.id.as_str())),
            ("parentBotId", text(row, 11)?),
            ("spaceId", bot.space.as_str().into()),
            ("name", text(row, 5)?),
            ("title", "".into()),
            ("color", text(row, 6)?),
            ("avatarSet", avatar_set(row.try_get(7)?).into()),
            ("notifyOnFinish", (!muted).into()),
            ("pinned", row.try_get::<_, bool>(9)?.into()),
            ("sectionId", text(row, 10)?),
            ("unread", state.unread.into()),
            ("snoozedUntil", state.snoozed_until),
            ("muted", muted.into()),
            ("preview", preview.into()),
            ("status", status.unwrap_or("idle").into()),
            ("threadStatus", here().unwrap_or("idle").into()),
            ("runErrorId", failed),
            ("updatedAt", changed),
            ("conversationMode", mode.into()),
            ("canEdit", (manages || edits).into()),
            ("canManageAccess", manages.into()),
        ];
        Ok(shown.into_iter().collect::<Object>().into())
    });
    shown.collect()
}

/// The bots of other apps that wrote in each conversation lately, by the first name each had there.
async fn automated(
    db: &Scoped,
    conversations: &[String],
) -> Result<HashMap<String, IndexMap<String, String>>, Error> {
    let sql = r#"SELECT sent."externalConversationId", sent."senderId", sent."senderName"
        FROM unnest($1::text[]) AS c("id") CROSS JOIN LATERAL (
            SELECT * FROM "external_messages" WHERE "externalConversationId" = c."id" AND "senderIsBot"
            ORDER BY "createdAt" DESC LIMIT 100
        ) AS sent ORDER BY sent."externalConversationId", sent."createdAt" DESC"#;
    let mut senders: HashMap<String, IndexMap<String, String>> = HashMap::new();
    for row in db.rows(sql, &[&conversations]).await? {
        let known = senders.entry(row.try_get(0)?).or_default();
        known.insert(row.try_get(1)?, row.try_get(2)?);
    }
    Ok(senders)
}

/// The conversations with bots the member may see, those that changed last first.
pub async fn conversations(
    call: &Call,
    db: &Scoped,
    places: &Places<'_>,
) -> Result<Vec<Value>, Error> {
    let user = &call.actor.user_id;
    let sql = format!(
        r#"SELECT held."id", held."spaceId", held."botId", held."provider", held."displayName",
            held."participantNames", held."teamChatAmbientEnabled", held."teamChatRules",
            held."automatedSenderPolicies", held."updatedAt", thread."id", coalesce(state."unread", false)
        FROM "external_conversations" AS held
        JOIN "bots" AS bot ON bot."id" = held."botId" AND bot."archivedAt" IS NULL
        LEFT JOIN "threads" AS thread ON thread."externalConversationId" = held."id"
        LEFT JOIN "thread_reads" AS state ON state."threadId" = thread."id" AND state."userId" = $2
        WHERE held."spaceId" = ANY($1) AND (held."spaceId" = ANY($3) OR {})
        ORDER BY held."updatedAt" DESC, held."id""#,
        visible("bot", "$2")
    );
    let params: [&dyn Param; 3] = [&places.ids, user, &places.owned];
    let rows = db.rows(&sql, &params).await?;
    let ids = rows.iter().map(|row| Ok(row.try_get(0)?));
    let ids = ids.collect::<Result<Vec<String>, Error>>()?;
    let threads = rows.iter().map(|row| {
        let thread: Option<String> = row.try_get(10)?;
        thread.ok_or(Error::NotFound(
            "External conversation is missing its thread",
        ))
    });
    let threads = threads.collect::<Result<Vec<_>, _>>()?;
    let (mut senders, mut newest) = tokio::try_join!(
        automated(db, &ids),
        previews::newest(&call.services, db, &threads),
    )?;
    let shown = rows
        .iter()
        .zip(ids)
        .zip(threads)
        .map(|((row, id), thread)| {
            let policies = row.try_get::<_, serde_json::Value>(8)?.into();
            let policies = POLICIES.read(&call.services, &id, &policies);
            let unreadable = || {
                Failure::new("Stored external_conversations.automatedSenderPolicies cannot be read")
            };
            let policies = policies.ok_or_else(unreadable)?;
            let senders = senders.remove(&id).unwrap_or_default().into_iter();
            let senders = senders.map(|(id, name)| {
                let sender = [("id", Value::from(id)), ("name", name.into())];
                sender.into_iter().collect::<Object>()
            });
            let preview = newest
                .remove(&thread)
                .map_or(String::new(), |(text, _)| text);
            let shown = [
                ("id", Value::from(id)),
                ("spaceId", text(row, 1)?),
                ("botId", text(row, 2)?),
                ("provider", text(row, 3)?),
                ("displayName", text(row, 4)?),
                ("participantNames", row.try_get::<_, Vec<String>>(5)?.into()),
                (
                    "teamChatAmbientEnabled",
                    row.try_get::<_, Option<bool>>(6)?.into(),
                ),
                ("teamChatRules", text(row, 7)?),
                ("automatedSenderPolicies", policies),
                ("automatedSenders", senders.collect::<Vec<_>>().into()),
                ("threadId", thread.into()),
                ("preview", preview.into()),
                ("unread", row.try_get::<_, bool>(11)?.into()),
                ("updatedAt", moment(row, 9)?),
            ];
            Ok(shown.into_iter().collect::<Object>().into())
        });
    shown.collect()
}
