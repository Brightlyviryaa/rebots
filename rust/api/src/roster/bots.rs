//! A Space's bots as one member sees them.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::dates::instant;
use rakazo_core::failure::Failure;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{NO_THREAD, Run, STATE, State, active_runs, avatar_set, busy, may_edit, previews};
use crate::bots::instructions::HISTORY;
use crate::bots::{self, tools};
use crate::routes::{moment, space_owner, text};
use crate::rpc::Call;
use crate::rpc::error::Error;

#[derive(Clone, Copy)]
pub enum Which<'a> {
    Active,
    Archived,
    /// One that is not archived.
    One(&'a str),
    /// The same with its instructions.
    Whole(&'a str),
}

struct Bot {
    row: Row,
    id: String,
    private: bool,
    /// The chat the viewer has with it.
    thread: Option<String>,
}

/// The bots in the member's order: pinned first, then as the Space arranged them.
async fn read(call: &Call, which: Which<'_>, owner: bool) -> Result<Vec<Bot>, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let (archived, one, detail) = match which {
        Which::Active => (false, None, false),
        Which::Archived => (true, None, false),
        Which::One(id) => (false, Some(id), false),
        Which::Whole(id) => (false, Some(id), true),
    };
    let sql = format!(
        r#"SELECT bot."id", bot."conversationMode" = 'private', thread."id", bot."userId", bot."name", bot."description",
            CASE WHEN $5 THEN bot."instructions" ELSE '' END, bot."color", bot."avatarSet", bot."notifyOnFinish",
            bot."pinned", bot."sectionId", bot."archivedAt", bot."parentBotId", bot."memoryScope", bot."createdAt",
            bot."updatedAt", bot."voiceId", bot."autoSpeak", bot."modelProvider", bot."modelId", bot."modelCredentialId",
            bot."thinkingLevel", bot."teamChatAmbientEnabled", bot."teamChatRules", bot."crossSpaceCommunication",
            bot."dailyCheckIns", bot."fleetManagement", bot."replyMode" = 'messages', bot."disabledBuiltinTools",
            coalesce(bot."webhookSecretId", '') <> '', bot."spawnKey", bot."access" = 'selected', bot."spaceRole" <> 'user',
            (SELECT "role" FROM "bot_members" WHERE "botId" = bot."id" AND "userId" = $2), computer."scope",
            latest."id", latest."status" = 'failed', bot."speakInInternalMeetings", bot."speakInExternalMeetings",
            bot."avatarSetPinned", CASE WHEN $5 THEN bot."instructionHistory" END,
            CASE WHEN $5 AND bot."avatarSetPinned" THEN (SELECT "botAvatarSet" FROM "user" WHERE "id" = bot."userId") END,
            {STATE}
        FROM "bots" AS bot
        LEFT JOIN "computers" AS computer ON computer."id" = bot."computerId"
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
        WHERE bot."spaceId" = $1 AND (bot."archivedAt" IS NOT NULL) = $3 AND ($4::text IS NULL OR bot."id" = $4)
            AND ($6 OR {})
        ORDER BY bot."pinned" DESC, bot."position", bot."createdAt""#,
        bots::visible("bot", "$2")
    );
    let params: [&dyn Param; 6] = [space, user, &archived, &one, &detail, &owner];
    let rows = call.db.rows(&sql, &params).await?;
    let bots = rows.into_iter().map(|row| {
        Ok(Bot {
            id: row.try_get(0)?,
            private: row.try_get(1)?,
            thread: row.try_get(2)?,
            row,
        })
    });
    bots.collect()
}

/// The bots, each with a chat for this member: a private bot's is made when it is first listed.
pub async fn list(call: &Call, which: Which<'_>) -> Result<Vec<Value>, Error> {
    let owner = space_owner(call).await?;
    let mut bots = read(call, which, owner).await?;
    let new = bots
        .iter()
        .filter(|bot| bot.private && bot.thread.is_none());
    let new: Vec<_> = new.map(|bot| bot.id.clone()).collect();
    if !new.is_empty() {
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        bots::add_member_threads(&call.db, space, user, &new).await?;
        bots = read(call, which, owner).await?;
    }
    let ids: Vec<_> = bots.iter().map(|bot| bot.id.clone()).collect();
    let threads: Vec<_> = bots.iter().filter_map(|bot| bot.thread.clone()).collect();
    let (space, user) = (call.actor.space_id.as_str(), call.actor.user_id.as_str());
    let (runs, calls, previews) = tokio::try_join!(
        active_runs(&call.db, &ids, Some(user)),
        ringing(call, &threads),
        previews::of_bots(&call.services, &call.db, Some(space), threads.clone()),
    )?;
    let seen = Seen {
        call,
        owner,
        runs,
        calls,
        previews,
        detail: matches!(which, Which::Whole(_)),
    };
    bots.iter().map(|bot| seen.shown(bot)).collect()
}

/// What the answer to making a bot leaves out.
const LEFT_OUT: [&str; 5] = [
    "avatarSetPinned",
    "defaultAvatarSet",
    "speakInExternalMeetings",
    "speakInInternalMeetings",
    "threadStatus",
];

/// A bot that was just made, or was made before with the same key. One's own is shown as new.
pub async fn made(call: &Call, id: &str) -> Result<Value, Error> {
    let owner = space_owner(call).await?;
    let bots = read(call, Which::Whole(id), owner).await?;
    let bot = bots.first().ok_or(Error::Missing)?;
    let maker: String = bot.row.try_get(3)?;
    if bot.private || maker != call.actor.user_id {
        let bots = list(call, Which::Whole(id)).await?;
        return bots.into_iter().next().ok_or(Error::Missing);
    }
    let seen = Seen {
        call,
        owner,
        runs: HashMap::new(),
        calls: HashMap::new(),
        previews: previews::Previews::default(),
        detail: true,
    };
    let shown = seen.shown(bot)?;
    let fields = shown.as_object().into_iter().flat_map(Object::iter);
    let fields = fields.filter(|(name, _)| !LEFT_OUT.contains(name));
    let mut shown: Object = fields.map(|(name, value)| (name, value.clone())).collect();
    shown.insert("runErrorId", Value::Null);
    Ok(shown.into())
}

/// The calls bots are making to this member now, by chat.
async fn ringing(call: &Call, threads: &[String]) -> Result<HashMap<String, Value>, Error> {
    let mut calls = HashMap::new();
    let Some(seconds) = call
        .services
        .site
        .call_rings
        .filter(|_| !threads.is_empty())
    else {
        return Ok(calls);
    };
    let now = Timestamp::now();
    #[allow(clippy::cast_possible_truncation)]
    let since = Timestamp(now.0.saturating_sub((seconds * 1000.0) as i64));
    let sql = r#"SELECT DISTINCT ON ("threadId") "id", "threadId", "blocks" FROM "messages"
        WHERE "threadId" = ANY($1) AND "createdAt" > $2 AND "role" = 'bot'
            AND "clientNonce" LIKE 'call:%' AND "clientNonce" LIKE '%:request'
        ORDER BY "threadId", "seq" DESC"#;
    let space = Some(call.actor.space_id.as_str());
    for row in call.db.rows(sql, &[&threads, &since]).await? {
        let (id, thread): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let blocks = row.try_get(2)?;
        let blocks = previews::open(&call.services, &id, &thread, space, blocks).await?;
        let request = blocks.first().filter(|block| {
            let expires = block.at("expiresAt").as_str().and_then(instant);
            block.at("kind").as_str() == Some("call_request")
                && block.at("status").as_str() == Some("ringing")
                && expires.is_some_and(|expires| expires > now.0)
        });
        if let Some(request) = request {
            let parts = ["callId", "reason", "opening", "expiresAt"];
            let shown = parts.map(|part| (part, request.at(part).clone()));
            let shown: Object = shown.into_iter().collect();
            calls.insert(thread, shown.into());
        }
    }
    Ok(calls)
}

/// What the rows do not say about the bots.
struct Seen<'a> {
    call: &'a Call,
    owner: bool,
    runs: HashMap<String, Vec<Run>>,
    calls: HashMap<String, Value>,
    previews: previews::Previews,
    detail: bool,
}

fn computer_mode(scope: Option<&str>) -> Result<&'static str, Failure> {
    match scope {
        None | Some("team") => Ok("team"),
        Some("dedicated" | "member") => Ok("dedicated"),
        Some(scope) => Err(Failure::new(format!("Unknown computer scope: {scope}"))),
    }
}

impl Seen<'_> {
    fn shown(&self, bot: &Bot) -> Result<Value, Error> {
        let row = &bot.row;
        let thread = bot.thread.as_deref().ok_or(NO_THREAD)?;
        let flag = |at: usize| Ok::<Value, Error>(row.try_get::<_, bool>(at)?.into());
        let runs = self.runs.get(&bot.id).map_or(&[][..], Vec::as_slice);
        let here = || runs.iter().filter(|run| run.thread == thread);
        // A private bot shows each member only what it does for them.
        let status = if bot.private {
            busy(here())
        } else {
            busy(runs)
        };
        let waits = matches!(status, Some("waiting_input" | "waiting_takeover"));
        let failed: Option<bool> = row.try_get(37)?;
        let maker: String = row.try_get(3)?;
        let manages = maker == self.call.actor.user_id || self.owner;
        let role: Option<String> = row.try_get(34)?;
        let edits = !bot.private && may_edit(row.try_get(32)?, row.try_get(33)?, role.as_deref());
        let state = State::read(row, 43)?;
        let muted = match state.muted {
            Some(muted) => muted,
            None => !row.try_get::<_, bool>(9)?,
        };
        let provider = row.try_get::<_, Option<String>>(19)?;
        let provider = provider.map(|provider| match provider.as_str() {
            "azure-openai-responses" => "azure".to_owned(),
            _ => provider,
        });
        let disabled: Vec<String> = row.try_get(29)?;
        let changed = match self.previews.newest.get(thread) {
            Some(newest) => newest.iso().into(),
            None => moment(row, 16)?,
        };
        let shown = [
            ("id", Value::from(bot.id.as_str())),
            ("spaceId", self.call.actor.space_id.as_str().into()),
            ("ownerId", maker.into()),
            ("name", text(row, 4)?),
            ("title", "".into()),
            ("description", text(row, 5)?),
            ("instructions", text(row, 6)?),
            ("color", text(row, 7)?),
            ("avatarSet", avatar_set(row.try_get(8)?).into()),
            ("notifyOnFinish", (!muted).into()),
            ("muted", muted.into()),
            ("pinned", flag(10)?),
            ("sectionId", text(row, 11)?),
            ("archivedAt", moment(row, 12)?),
            ("unread", state.unread.into()),
            ("snoozedUntil", state.snoozed_until),
            ("parentBotId", text(row, 13)?),
            ("memoryScope", text(row, 14)?),
            ("threadId", thread.into()),
            (
                "preview",
                self.previews
                    .texts
                    .get(thread)
                    .map_or("", String::as_str)
                    .into(),
            ),
            ("status", status.unwrap_or("idle").into()),
            (
                "runErrorId",
                match failed {
                    Some(true) if !waits => text(row, 36)?,
                    _ => Value::Null,
                },
            ),
            (
                "computerMode",
                computer_mode(row.try_get::<_, Option<&str>>(35)?)?.into(),
            ),
            ("createdAt", moment(row, 15)?),
            ("updatedAt", changed),
            ("voiceId", text(row, 17)?),
            ("autoSpeak", flag(18)?),
            ("modelProvider", provider.into()),
            ("modelId", text(row, 20)?),
            ("modelCredentialId", text(row, 21)?),
            ("thinkingLevel", text(row, 22)?),
            ("teamChatAmbientEnabled", flag(23)?),
            ("teamChatRules", text(row, 24)?),
            ("crossSpaceCommunication", flag(25)?),
            ("dailyCheckIns", flag(26)?),
            ("fleetManagement", flag(27)?),
            (
                "replyMode",
                if row.try_get(28)? { "messages" } else { "chat" }.into(),
            ),
            ("disabledBuiltinTools", tools::stored(&disabled).into()),
            ("webhookConfigured", flag(30)?),
            ("spawnKey", text(row, 31)?),
            (
                "conversationMode",
                if bot.private { "private" } else { "shared" }.into(),
            ),
            (
                "access",
                if row.try_get(32)? {
                    "selected"
                } else {
                    "space"
                }
                .into(),
            ),
            (
                "incomingCall",
                self.calls.get(thread).cloned().unwrap_or(Value::Null),
            ),
            ("threadStatus", busy(here()).unwrap_or("idle").into()),
            ("canChangeConversationMode", manages.into()),
            ("canEdit", (manages || edits).into()),
            ("canManageAccess", manages.into()),
        ];
        let mut shown: Object = shown.into_iter().collect();
        if self.detail {
            let history: Option<serde_json::Value> = row.try_get(41)?;
            let history = history.map_or_else(|| Value::Array(Vec::new()), Value::from);
            let history = HISTORY.required(&self.call.services, &bot.id, &history)?;
            shown.insert("instructionHistory", history);
            shown.insert("speakInInternalMeetings", flag(38)?);
            shown.insert("speakInExternalMeetings", flag(39)?);
            shown.insert("avatarSetPinned", flag(40)?);
            if let Some(set) = row.try_get::<_, Option<&str>>(42)? {
                shown.insert("defaultAvatarSet", avatar_set(set));
            }
        }
        Ok(shown.into())
    }
}
