//! What a bot and a Space remember, as people read and edit it. Mirrors the memory half of
//! `apps/api/src/routes/memory.ts`, `packages/db/src/bots/memory-suggestions.ts` and
//! `packages/adapters/src/memory/memory-suggestions.ts`.

use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{safe_integer, trim};
use rakazo_core::zones::Zone;
use rakazo_db::Row;
use rakazo_db::content::models::MEMORY_SUGGESTION;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Param, Timestamp};
use rakazo_memory::form::DESCRIBED;

use super::{moment, ok, space_owner};
use crate::bots;
use crate::memory::store::{self, CONFLICT, Document, Save};
use crate::memory::{ARCHIVE, INDEX, Scope, entries, prompt, providers};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

/// The last time zone to reach a day. Members of a Space can be a day apart, so an entry ends only
/// once its last day is over for all of them.
const LAST_ZONE: &str = "Etc/GMT+12";
/// How long a review may take, the save into memory included.
const REVIEW: Duration = Duration::from_secs(30);
/// How often a review adds its entry again when the memory changed under it.
const SAVES: usize = 3;

pub const PROCEDURES: [(&str, Handler); 13] = procedures![
    "memory/budget" => budget,
    "memory/connectProvider" => connect_provider,
    "memory/disconnectProvider" => disconnect_provider,
    "memory/exportMarkdown" => export_markdown,
    "memory/list" => list,
    "memory/providerConfig" => provider_config,
    "memory/providers" => list_providers,
    "memory/remove" => remove,
    "memory/reviewSuggestion" => review_suggestion,
    "memory/setDefaultScope" => set_default_scope,
    "memory/suggestions" => suggestions,
    "memory/update" => update,
    "memory/updateProvider" => update_provider,
];

/// The Space's documents the member may see: the shared ones and those of bots they see.
async fn visible(
    call: &Call,
    bot_id: Option<&str>,
    scope: Option<&str>,
) -> Result<Vec<Document>, Error> {
    let owner = space_owner(call).await?;
    let matching = format!(
        r#"AND ($2::text IS NULL OR "botId" = $2) AND ($3::text IS NULL OR "scope" = $3)
        AND ($4 OR "botId" IS NULL OR EXISTS (SELECT 1 FROM "bots" AS bot
            WHERE bot."id" = doc."botId" AND {}))"#,
        bots::visible("bot", "$5")
    );
    let params: [&dyn Param; 4] = [&bot_id, &scope, &owner, &call.actor.user_id];
    store::shared(call, &matching, &params).await
}

/// The member's own memory with a private bot, with its index ready to write in.
async fn own(call: &Call, bot_id: &str) -> Result<Vec<Document>, Error> {
    if !bots::get(call, bot_id).await?.private {
        return Ok(Vec::new());
    }
    let documents = store::of_member(call, bot_id).await?;
    if documents.iter().any(|document| document.path == INDEX) {
        return Ok(documents);
    }
    let index = Save {
        scope: Scope::Member,
        bot_id: Some(bot_id),
        path: INDEX,
        content: "",
        expected: Some(0),
    };
    // Another request may make it first; either way it is there now.
    store::save(call, &index).await?;
    store::of_member(call, bot_id).await
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let (bot, scope) = (input.at("botId").as_str(), input.at("scope").as_str());
    let documents = match (scope, bot) {
        (Some("member"), Some(bot)) => own(&call, bot).await?,
        (Some("member"), None) => {
            let message = "Private memory needs its bot";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        _ => visible(&call, bot, scope).await?,
    };
    let shown = documents.into_iter().map(Document::shown);
    Ok(shown.collect::<Vec<_>>().into())
}

async fn export_markdown(call: Call, input: Value) -> Result<Value, Error> {
    let documents = visible(&call, input.at("botId").as_str(), None).await?;
    let texts = documents.iter();
    let texts = texts.map(|document| format!("# {}\n\n{}", document.path, document.content));
    Ok(texts.collect::<Vec<_>>().join("\n\n").into())
}

/// How much of a bot's memory reaches its prompt, read as a run reads it.
async fn budget(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, input.at("botId").as_str().unwrap_or_default()).await?;
    let mut documents = Vec::new();
    if bot.private {
        documents = store::of_member(&call, &bot.id).await?;
    }
    let matching = r#"AND (("scope" = 'bot' AND "botId" = $2) OR "scope" = 'user') ORDER BY "updatedAt" DESC, "path""#;
    documents.extend(store::shared(&call, matching, &[&bot.id]).await?);
    documents.retain(|document| document.path != ARCHIVE);
    let today = today(&Zone::or_utc(LAST_ZONE));
    for document in &mut documents {
        document.content = entries::current(&document.content, &today).into_owned();
    }
    Ok(prompt::plan(documents, &call.services.site.memory))
}

fn today(zone: &Zone) -> String {
    zone.local(Timestamp::now().0).date().to_string()
}

/// A document the member may change: their own private memory, the Space's shared memory, or that
/// of a bot they may change.
async fn editable(call: &Call, id: &str) -> Result<Document, Error> {
    let found = store::shared(call, r#"AND "id" = $2"#, &[&id]).await?;
    if let Some(document) = found.into_iter().next() {
        if let (Scope::Bot, Some(bot)) = (document.scope, &document.bot_id) {
            bots::assert_changeable(&call.db, &call.actor, bot).await?;
        }
        return Ok(document);
    }
    let own = store::member_document(call, id).await?;
    let own = own.ok_or(Error::Missing)?;
    if !bots::can_view(call, own.bot_id.as_deref().unwrap_or_default()).await? {
        return Err(Error::Missing);
    }
    Ok(own)
}

fn changed(call: &Call, scope: Scope) {
    let signals = &call.services.signals;
    match scope {
        Scope::Member => {
            signals.space_changed(&format!("preferences:{}", call.actor.user_id), "memory");
        }
        _ => signals.space_changed(&call.actor.space_id, "memory"),
    }
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    let id = input.at("documentId").as_str().unwrap_or_default();
    let document = editable(&call, id).await?;
    let save = Save {
        scope: document.scope,
        bot_id: document.bot_id.as_deref(),
        path: &document.path,
        content: input.at("content").as_str().unwrap_or_default(),
        expected: input
            .at("expectedRevision")
            .as_number()
            .and_then(safe_integer),
    };
    let saved = store::save(&call, &save).await?;
    let saved = saved.ok_or_else(|| ClientError::new(Kind::Conflict, CONFLICT))?;
    changed(&call, document.scope);
    Ok(saved.shown())
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    let id = input.at("documentId").as_str().unwrap_or_default();
    let document = editable(&call, id).await?;
    if document.path == INDEX {
        let message = format!("{INDEX} cannot be deleted; edit its content instead.");
        return Err(Refused::new("BAD_REQUEST", 400, message).into());
    }
    store::remove(&call, &document).await?;
    changed(&call, document.scope);
    Ok(ok())
}

const SUGGESTION: &str = r#"suggestion."id", suggestion."botId", suggestion."proposerUserId", suggestion."content",
    suggestion."createdAt", suggestion."status" FROM "memory_suggestions" AS suggestion"#;

struct Suggestion {
    id: String,
    bot_id: String,
    proposer: String,
    content: String,
}

async fn suggestion(call: &Call, row: &Row) -> Result<Suggestion, Error> {
    let (id, bot_id): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let at = RowRef {
        id: &id,
        owner: &bot_id,
        space_id: Some(&call.actor.space_id),
    };
    let vault = call.services.db.vault();
    let sealed: String = row.try_get(3)?;
    let content = vault.open_text(&MEMORY_SUGGESTION, &at, "content", sealed);
    Ok(Suggestion {
        content: content.await?,
        proposer: row.try_get(2)?,
        id,
        bot_id,
    })
}

/// What a private bot learned in one chat and would like every chat to know: all of it for those
/// who review it, otherwise what the member's own chat brought up.
async fn suggestions(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, input.at("botId").as_str().unwrap_or_default()).await?;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let reviews = bot.user_id == *user || space_owner(&call).await?;
    let sql = format!(
        r#"SELECT {SUGGESTION} WHERE suggestion."spaceId" = $1 AND suggestion."botId" = $2
            AND suggestion."status" = 'pending' AND ($3 OR suggestion."proposerUserId" = $4)
        ORDER BY suggestion."createdAt", suggestion."id""#
    );
    let rows = call
        .db
        .rows(&sql, &[space, &bot.id, &reviews, user])
        .await?;
    let mut shown: Vec<Value> = Vec::with_capacity(rows.len());
    for row in &rows {
        let suggestion = suggestion(&call, row).await?;
        let entry: Object = [
            ("id", suggestion.id.into()),
            ("botId", suggestion.bot_id.into()),
            ("content", suggestion.content.into()),
            ("mine", (suggestion.proposer == *user).into()),
            ("createdAt", moment(row, 4)?),
        ]
        .into_iter()
        .collect();
        shown.push(entry.into());
    }
    let answer: Object = [
        ("canReview", Value::from(reviews)),
        ("suggestions", shown.into()),
    ]
    .into_iter()
    .collect();
    Ok(answer.into())
}

fn reviewed() -> Error {
    ClientError::new(Kind::Conflict, "This suggestion was already reviewed.").into()
}

/// Settles a suggestion. It stays held while an approval is written into the bot's memory, so a
/// second reviewer cannot settle it meanwhile, and a failed write leaves it waiting.
async fn review_suggestion(call: Call, input: Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let id = input.at("suggestionId").as_str().unwrap_or_default();
    let sql =
        format!(r#"SELECT {SUGGESTION} WHERE suggestion."id" = $1 AND suggestion."spaceId" = $2"#);
    let row = call.db.first(&sql, &[&id, space]).await?;
    let row = row.ok_or(Error::Missing)?;
    let suggestion = suggestion(&call, &row).await?;
    let sql = r#"SELECT "userId" = $2 FROM "bots" WHERE "id" = $1"#;
    let bot = call.db.first(sql, &[&suggestion.bot_id, user]).await?;
    let mine: bool = bot.ok_or(Error::Missing)?.try_get(0)?;
    if !mine && !space_owner(&call).await? {
        return Err(Error::Missing);
    }
    if row.try_get::<_, &str>(5)? != "pending" {
        return Err(reviewed());
    }
    let approves = input.at("decision").as_str() == Some("approve");
    let content = trim(input.at("content").as_str().unwrap_or(&suggestion.content));
    let vault = call.services.db.vault();
    vault.load_keys(space).await;
    let zone = if approves { zone(&call).await } else { None };
    let options = Options {
        budget: REVIEW,
        ..Options::default()
    };
    let tx = call.db.begin(options).await?;
    let sql = r#"SELECT "id" FROM "memory_suggestions" WHERE "id" = $1 AND "status" = 'pending' FOR UPDATE"#;
    if tx.first(sql, &[&id]).await?.is_none() {
        return Err(reviewed());
    }
    let mut edited = None;
    if approves {
        let today = today(&Zone::or_utc(zone.as_deref().unwrap_or("UTC")));
        learn(&call, &suggestion.bot_id, content, &today).await?;
        if content != suggestion.content {
            let at = RowRef {
                id,
                owner: &suggestion.bot_id,
                space_id: Some(space),
            };
            let given = [("content", Content::Text(content.to_owned()))];
            let sealed = vault.seal(&MEMORY_SUGGESTION, &at, Write::Update, &given);
            edited = sealed.await?.values.into_iter().next();
        }
    }
    let status = if approves { "approved" } else { "rejected" };
    let now = Timestamp::now();
    let sql = r#"UPDATE "memory_suggestions" SET "status" = $3, "reviewerUserId" = $4, "reviewedAt" = $5, "updatedAt" = $5
        WHERE "id" = $1 AND "spaceId" = $2"#;
    tx.execute(sql, &[&id, space, &status, user, &now]).await?;
    if let Some(content) = edited {
        let sql = r#"UPDATE "memory_suggestions" SET "content" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[&id, &content]).await?;
    }
    tx.commit().await?;
    changed(&call, Scope::Bot);
    Ok(ok())
}

/// The reviewer's time zone, for the date an entry was saved. Reading it never stops a review.
async fn zone(call: &Call) -> Option<String> {
    let read = async {
        let sql = r#"SELECT "timezone" FROM "user" WHERE "id" = $1"#;
        let row = call.db.first(sql, &[&call.actor.user_id]).await?;
        let zone: Option<Option<String>> = row.map(|row| row.try_get(0)).transpose()?;
        Ok::<_, rakazo_db::error::Error>(zone.flatten())
    };
    let label = "load the user's time zone for memory dates";
    let read = async { read.await.map_err(rakazo_core::failure::Failure::from) };
    call.services.log.best_effort(label, read).await.flatten()
}

/// Adds an approved learning to the bot's memory, again when that changed meanwhile.
async fn learn(call: &Call, bot_id: &str, content: &str, today: &str) -> Result<(), Error> {
    for _ in 0..SAVES {
        let matching = r#"AND "scope" = 'bot' AND "botId" = $2 AND "path" = $3
            ORDER BY "updatedAt" DESC, "path""#;
        let found = store::shared(call, matching, &[&bot_id, &INDEX]).await?;
        let existing = found.first();
        let memory = existing.map_or("", |document| &document.content);
        let next = entries::add(memory, content, today, &call.services.site.memory);
        let next = next.ok_or_else(|| {
            let message = "This bot's memory is full. Make room, then approve.";
            ClientError::new(Kind::Conflict, message)
        })?;
        if next == memory {
            return Ok(());
        }
        let save = Save {
            scope: Scope::Bot,
            bot_id: Some(bot_id),
            path: INDEX,
            content: &next,
            expected: Some(existing.map_or(0, |document| i64::from(document.revision))),
        };
        if store::save(call, &save).await?.is_some() {
            return Ok(());
        }
    }
    Err(rakazo_core::failure::Failure::new(CONFLICT).into())
}

/// Tells the member's own apps, and those of the Space where its copy may have changed.
fn provider_changed(call: &Call, input: &Value) {
    let signals = &call.services.signals;
    let topic = format!("preferences:{}", call.actor.user_id);
    signals.space_changed(&topic, "memory");
    if input.at("scope").as_str() != Some("account") {
        signals.space_changed(&call.actor.space_id, "memory");
    }
}

async fn provider_config(call: Call, input: Value) -> Result<Value, Error> {
    providers::read(&call, &input).await
}

async fn list_providers(_: Call, _: Value) -> Result<Value, Error> {
    let described = DESCRIBED.iter().cloned().map(Value::from);
    Ok(described.collect::<Vec<_>>().into())
}

async fn connect_provider(call: Call, input: Value) -> Result<Value, Error> {
    let connected = providers::connect(&call, &input).await?;
    provider_changed(&call, &input);
    Ok(connected)
}

async fn update_provider(call: Call, input: Value) -> Result<Value, Error> {
    let updated = providers::update(&call, &input).await?;
    provider_changed(&call, &input);
    Ok(updated)
}

async fn set_default_scope(call: Call, input: Value) -> Result<Value, Error> {
    let updated = providers::set_scope(&call, &input).await?;
    provider_changed(&call, &input);
    Ok(updated)
}

async fn disconnect_provider(call: Call, input: Value) -> Result<Value, Error> {
    providers::disconnect(&call, &input).await?;
    provider_changed(&call, &input);
    Ok(ok())
}
