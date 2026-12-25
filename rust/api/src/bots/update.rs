//! Changes a bot's settings, or how the member hears from it. Mirrors `bots.update` and
//! `bots.restoreInstructions` in `apps/api/src/routes/bots.ts` with `apps/api/src/bots/bot-update-*.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::Kind;
use rakazo_core::names::is_readable;
use rakazo_db::Row;
use rakazo_db::columns::Columns;
use rakazo_db::query::Queries;
use rakazo_db::text::stored_name;

use super::change::{self, Change, Written};
use super::instructions::Next;
use super::{Bot, Control, assert_can_change, refused, tools};
use crate::models::bot::{Saved, Update};
use crate::models::secret::texts;
use crate::roster::avatar_set;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::resume_quota;
use crate::threads::messages::Reader;
use crate::threads::reads;

/// Text a bot is given as it is.
const TEXTS: [&str; 7] = [
    "description",
    "color",
    "memoryScope",
    "sectionId",
    "voiceId",
    "teamChatRules",
    "replyMode",
];
const FLAGS: [&str; 8] = [
    "pinned",
    "autoSpeak",
    "speakInInternalMeetings",
    "speakInExternalMeetings",
    "teamChatAmbientEnabled",
    "crossSpaceCommunication",
    "dailyCheckIns",
    "fleetManagement",
];
/// What open chats show of a bot, or act on.
const TOLD: [&str; 8] = [
    "name",
    "description",
    "color",
    "expectedSettings",
    "dailyCheckIns",
    "speakInInternalMeetings",
    "speakInExternalMeetings",
    "replyMode",
];

/// What an update depends on of the bot as it is.
struct Before {
    model: Saved,
    disabled: Vec<String>,
    /// The chat the member has with it.
    thread: Option<String>,
    /// Whether the member does not hear from it.
    muted: bool,
}

async fn read(call: &Call, bot: &Bot) -> Result<Before, Error> {
    let sql = r#"SELECT bot."modelProvider", bot."modelId", bot."modelCredentialId", bot."thinkingLevel",
            bot."disabledBuiltinTools", thread."id", coalesce(state."muted", NOT bot."notifyOnFinish")
        FROM "bots" AS bot
        LEFT JOIN "threads" AS thread ON CASE WHEN $3 THEN thread."memberBotId" = bot."id" AND thread."memberUserId" = $2
            ELSE thread."botId" = bot."id" END
        LEFT JOIN "thread_reads" AS state ON state."threadId" = thread."id" AND state."userId" = $2
        WHERE bot."id" = $1"#;
    let user = &call.actor.user_id;
    let row: Row = call
        .db
        .first(sql, &[&bot.id, user, &bot.private])
        .await?
        .ok_or(Error::Missing)?;
    Ok(Before {
        model: Saved {
            provider: row.try_get(0)?,
            model: row.try_get(1)?,
            credential: row.try_get(2)?,
            thinking: row.try_get(3)?,
        },
        disabled: row.try_get(4)?,
        thread: row.try_get(5)?,
        muted: row.try_get(6)?,
    })
}

fn is_given(input: &Value, name: &str) -> bool {
    !input.at(name).is_undefined()
}

/// Whether the update only says whether the member hears from the bot, which is theirs to say.
fn only_mutes(input: &Value) -> bool {
    let fields = input.as_object().into_iter().flat_map(|input| input.iter());
    let mut other = fields.filter(|(name, _)| !matches!(*name, "botId" | "notifyOnFinish"));
    is_given(input, "notifyOnFinish") && other.all(|(_, value)| value.is_undefined())
}

/// The default style of the bot's creator, and the style that the update gives the bot.
struct Style {
    default: Option<String>,
    set: String,
}

impl Style {
    async fn of(call: &Call, bot: &Bot, input: &Value) -> Result<Option<Self>, Error> {
        let follows = input.at("followDefaultAvatarSet").is_truthy();
        let asked = input.at("avatarSet").as_str();
        if !follows && asked.is_none() {
            return Ok(None);
        }
        let sql = r#"SELECT "botAvatarSet" FROM "user" WHERE "id" = $1"#;
        let row = call.db.first(sql, &[&bot.user_id]).await?;
        let default: Option<String> = row.ok_or(Error::Missing)?.try_get(0)?;
        let usual = avatar_set(default.as_deref().unwrap_or_default());
        let set = asked.filter(|_| !follows).unwrap_or(usual).to_owned();
        Ok(Some(Self { default, set }))
    }

    /// Whether the bot keeps its style when its creator changes theirs.
    fn pinned(&self) -> bool {
        self.set != avatar_set(self.default.as_deref().unwrap_or_default())
    }
}

/// The columns that an update sets whatever the bot was.
fn columns(input: &Value) -> Result<Columns, Error> {
    let mut to = Columns::default();
    if let Some(name) = input.at("name").as_str() {
        // An id is not a name, and neither is one without a letter or digit.
        let name = if is_readable(name)? { name } else { "" };
        to.set("name", stored_name(name).into_owned());
    }
    for name in TEXTS {
        if is_given(input, name) {
            to.set(name, input.at(name).as_str().map(str::to_owned));
        }
    }
    for name in FLAGS {
        if let Value::Bool(flag) = input.at(name) {
            to.set(name, *flag);
        }
    }
    Ok(to)
}

/// The settings that whoever sends the update saw, which must still hold.
fn expected(input: &Value) -> Columns {
    let mut from = Columns::default();
    let settings = input.at("expectedSettings");
    let texts = ["modelProvider", "modelId", "thinkingLevel", "voiceId"];
    let texts = texts.map(|name| (name, settings.at(name)));
    let look = [
        ("color", "expectedColor"),
        ("avatarSet", "expectedAvatarSet"),
    ];
    let look = look.map(|(column, name)| (column, input.at(name)));
    for (column, value) in texts.into_iter().chain(look) {
        if !value.is_undefined() {
            from.set(column, value.as_str().map(str::to_owned));
        }
    }
    if let Value::Bool(speaks) = settings.at("autoSpeak") {
        from.set("autoSpeak", *speaks);
    }
    from
}

pub async fn update(call: &Call, input: &Value) -> Result<(), Error> {
    let bot = super::get(call, given(input, "botId")).await?;
    let before = read(call, &bot).await?;
    let private = input.at("conversationMode").as_str();
    let private = private.map(|mode| mode == "private");
    let private = private.filter(|private| *private != bot.private);
    if !only_mutes(input) {
        let control = Control::read(&call.db, &call.actor, &bot.id).await?;
        if private.is_some() {
            change::assert_decides(call, &call.db, &bot.id, &control).await?;
        } else {
            assert_can_change(&call.db, &call.actor, &bot.id, &control).await?;
        }
    }
    let contract = &call.services.contract;
    let seen = texts(input.at("expectedDisabledBuiltinTools"));
    if let Some(seen) = &seen
        && !tools::same(contract, seen, &before.disabled)
    {
        return Err(conflict("Tool settings changed. Try again."));
    }
    if let Some(section) = input.at("sectionId").as_str() {
        let sql = r#"SELECT 1 FROM "bot_sections" WHERE "id" = $1 AND "spaceId" = $2"#;
        let found = call
            .db
            .first(sql, &[&section, &call.actor.space_id])
            .await?;
        found.ok_or(Error::Missing)?;
    }
    let runs = Update::of(call, &before.model, input).await?;
    let thread = before.thread.as_deref().ok_or(Error::Missing)?;
    let style = Style::of(call, &bot, input).await?;

    let mut to = columns(input)?;
    if let Some(style) = &style {
        to.set("avatarSet", style.set.clone());
        to.set("avatarSetPinned", style.pinned());
    }
    if let Some(private) = private {
        let mode = if private { "private" } else { "shared" };
        to.set("conversationMode", mode.to_owned());
    }
    if let Some(next) = texts(input.at("disabledBuiltinTools")) {
        let next = tools::merged(contract, next, &before.disabled, seen.as_deref());
        to.set("disabledBuiltinTools", next);
    }
    let mut from = expected(input);
    if seen.is_some() {
        from.set("disabledBuiltinTools", before.disabled);
    }
    let model = runs.to.provider.as_deref().zip(runs.to.model.as_deref());
    let model = model.filter(|_| runs.model);
    let changes_model = runs.model || runs.thinking;
    if runs.model {
        to.set("modelProvider", runs.to.provider.clone());
        to.set("modelId", runs.to.model.clone());
        to.set("modelCredentialId", runs.to.credential.clone());
    }
    if runs.thinking {
        to.set("thinkingLevel", runs.to.thinking.clone());
    }
    if changes_model {
        let Saved {
            provider,
            model,
            credential,
            thinking,
        } = before.model;
        from.set("modelProvider", provider);
        from.set("modelId", model);
        from.set("modelCredentialId", credential);
        from.set("thinkingLevel", thinking);
    }
    // Apps resend whether the member hears from the bot. That is no choice until it changes.
    let mutes = match input.at("notifyOnFinish") {
        Value::Bool(hears) if *hears == before.muted => Some(!hears),
        _ => None,
    };
    let instructions = input.at("instructions").as_str();
    let compares_look = is_given(input, "expectedColor") || is_given(input, "expectedAvatarSet");
    let shared = !to.is_empty()
        || !from.is_empty()
        || instructions.is_some()
        || is_given(input, "expectedInstructions")
        || is_given(input, "expectedSettings");
    if !shared {
        let Some(muted) = mutes else { return Ok(()) };
        let reader = Reader {
            services: &call.services,
            thread,
            viewer: &call.actor.user_id,
            space: &call.actor.space_id,
        };
        return reads::mute_bot(&call.db, &reader, &bot.id, muted).await;
    }
    let tells =
        private.is_some() || style.is_some() || TOLD.iter().any(|name| is_given(input, name));
    let change = Change {
        to,
        from,
        model,
        private,
        instructions: instructions.map(Next::Text),
        expected: input.at("expectedInstructions").as_str(),
        style: style
            .as_ref()
            .map(|style| (bot.user_id.as_str(), style.default.as_deref())),
        mutes,
        tells,
    };
    match change::write(call, &bot.id, thread, change).await? {
        Written::Done => {}
        Written::Stale if seen.is_some() => {
            return Err(conflict("Tool settings changed. Try again."));
        }
        Written::Stale if compares_look => return Err(conflict(RELOOK)),
        Written::Stale if is_given(input, "expectedSettings") => {
            let message = "Settings changed; review the current settings first.";
            return Err(conflict(message));
        }
        Written::Stale if changes_model => {
            return Err(conflict("Model settings changed. Try again."));
        }
        Written::Stale => return Err(Error::Missing),
        Written::Restyled => return Err(conflict(RELOOK)),
    }
    if runs.model {
        resume_quota(call, &bot.id).await?;
    }
    Ok(())
}

const RELOOK: &str = "Avatar changed. Open the editor again.";

fn conflict(message: &str) -> Error {
    refused(Kind::Conflict, message)
}

/// Tells the bot again what it was told before.
pub async fn restore_instructions(call: &Call, input: &Value) -> Result<(), Error> {
    let bot = super::get(call, given(input, "botId")).await?;
    let control = Control::read(&call.db, &call.actor, &bot.id).await?;
    assert_can_change(&call.db, &call.actor, &bot.id, &control).await?;
    let before = read(call, &bot).await?;
    let thread = before.thread.ok_or(Error::Missing)?;
    let change = Change {
        instructions: Some(Next::Version {
            id: given(input, "versionId"),
            undo: input.at("undo").is_truthy(),
        }),
        expected: input.at("expectedInstructions").as_str(),
        tells: true,
        ..Change::default()
    };
    match change::write(call, &bot.id, &thread, change).await? {
        Written::Done => Ok(()),
        Written::Stale | Written::Restyled => Err(Error::Missing),
    }
}
