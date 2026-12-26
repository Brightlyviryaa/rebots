//! Makes bots, each with its chat, its computer and an empty memory. Mirrors `createBot` in
//! `packages/db/src/bots/bot-repository.ts` and `bots.duplicate` in `apps/api/src/routes/bots.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::Kind;
use rakazo_core::failure::Failure;
use rakazo_core::js::{prefix, trim};
use rakazo_core::names::is_readable;
use rakazo_core::random;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_images::avatars::choice::{Asked, organic, seeded};

use super::refused;
use crate::auth::session::Actor;
use crate::computers::assign::{self, For};
use crate::memory;
use crate::models::bot::Saved;
use crate::roster::{avatar_set, bots as roster};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::Policy;
use crate::spaces::{is_owner, lock_for_content};

/// How much of a name its copy keeps.
const COPIED_NAME: usize = 75;

/// Why a member makes no bots where only the owner may.
const LOCKED: &str = "Only this Space's owner can create bots here";

/// Refuses a member who makes no bots here, before anything is kept for one.
pub async fn assert_may(db: &impl Queries, actor: &Actor) -> Result<(), Error> {
    let policy = Policy::of(db, &actor.space_id).await?;
    if policy.members_create_bots || is_owner(db, &actor.space_id, &actor.user_id).await? {
        return Ok(());
    }
    Err(refused(Kind::Forbidden, LOCKED))
}

/// Whether the Space's owner keeps the member from making bots.
pub fn is_locked(error: &Error) -> bool {
    matches!(error, Error::Client(error) if error.message == LOCKED)
}

pub struct New<'a> {
    /// An id kept for it, with which its maker already saw what it looks like.
    pub id: Option<&'a str>,
    /// Asked again with the same key, nothing more is made.
    pub key: Option<&'a str>,
    pub name: &'a str,
    pub description: &'a str,
    pub instructions: &'a str,
    /// Whether members hear from it until they say otherwise.
    pub heard: bool,
    pub checks_in: Option<bool>,
    pub manages_fleet: Option<bool>,
    pub reply_mode: Option<&'a str>,
    pub private: bool,
    pub avatar: Option<&'a str>,
    /// The body it is to have.
    pub family: Option<u32>,
    /// Its style, and whether it keeps that when its maker's default changes. Unless that is said,
    /// it keeps any other style than the default.
    pub style: Option<(&'a str, Option<bool>)>,
    /// Whether it gets a computer of its own.
    pub dedicated: Option<bool>,
    pub model: Saved,
    pub disabled: &'a [String],
}

/// The name as it is kept: an id is none, and neither is one without a letter or digit.
fn named(name: &str) -> Result<&str, Failure> {
    let name = trim(name);
    Ok(if is_readable(name)? { name } else { "" })
}

/// The bot, as its maker sees it.
pub async fn create(call: &Call, new: &New<'_>) -> Result<Value, Error> {
    let id = match insert(call, new).await {
        Err(error) if error.is_unique_violation() => match again(call, new).await? {
            Some(Taken::By(id)) => id,
            Some(Taken::Freed) => match insert(call, new).await {
                Err(error) if error.is_unique_violation() => match again(call, new).await? {
                    Some(Taken::By(id)) => id,
                    _ => return Err(error),
                },
                made => made?,
            },
            None => return Err(error),
        },
        made => made?,
    };
    roster::made(call, &id).await
}

enum Taken {
    By(String),
    /// By an archived bot, which gave the key up.
    Freed,
}

/// Who has the key the bot is made with, unless it has nothing to do with what is asked now.
async fn again(call: &Call, new: &New<'_>) -> Result<Option<Taken>, Error> {
    let Some(key) = new.key.or(new.id) else {
        return Ok(None);
    };
    let sql = r#"SELECT "id", "archivedAt" IS NOT NULL FROM "bots" WHERE "spaceId" = $1 AND "spawnKey" = $2"#;
    let Some(row) = call.db.first(sql, &[&call.actor.space_id, &key]).await? else {
        return Ok(None);
    };
    let (id, archived): (String, bool) = (row.try_get(0)?, row.try_get(1)?);
    if new.id.is_some_and(|asked| archived || asked != id) {
        return Ok(None);
    }
    if !archived {
        return Ok(Some(Taken::By(id)));
    }
    let sql = r#"UPDATE "bots" SET "spawnKey" = NULL, "updatedAt" = $2 WHERE "id" = $1"#;
    call.db.execute(sql, &[&id, &Timestamp::now()]).await?;
    Ok(Some(Taken::Freed))
}

async fn insert(call: &Call, new: &New<'_>) -> Result<String, Error> {
    let kind = assign::kind(call).await?;
    let tx = call.db.begin(Options::default()).await?;
    let id = insert_in(call, &tx, &kind, new).await?;
    tx.commit().await?;
    Ok(id)
}

/// The same in a transaction that goes on, with the kind of computer that new bots get.
pub async fn insert_in(
    call: &Call,
    tx: &Transaction,
    kind: &str,
    new: &New<'_>,
) -> Result<String, Error> {
    let actor = &call.actor;
    let (space, user) = (&actor.space_id, &actor.user_id);
    lock_for_content(tx, actor).await?;
    let policy = Policy::held(tx, space).await?;
    if !policy.members_create_bots && !is_owner(tx, space, user).await? {
        return Err(refused(Kind::Forbidden, LOCKED));
    }
    let sql = r#"SELECT coalesce(max("position"), -1) + 1 FROM "bots" WHERE "spaceId" = $1"#;
    let last = tx.first(sql, &[space]).await?.ok_or(Error::Missing)?;
    let position: i32 = last.try_get(0)?;
    // Held, so that a default style changed meanwhile finds this bot afterwards.
    let sql =
        r#"SELECT "botAvatarSet", "shortReplies" IS FALSE FROM "user" WHERE "id" = $1 FOR SHARE"#;
    let maker = tx.first(sql, &[user]).await?.ok_or(Error::Missing)?;
    let usual = avatar_set(maker.try_get::<_, Option<&str>>(0)?.unwrap_or_default());
    let long_replies: bool = maker.try_get(1)?;
    let (style, pinned) = new.style.unwrap_or((usual, None));
    let pinned = pinned.unwrap_or(style != usual);

    let asked = Asked {
        id: new.id,
        color: new.avatar,
        family: new.family,
    };
    let now = Timestamp::now();
    let mut random = || {
        let number = u32::from_le_bytes(random::bytes()?);
        Ok(f64::from(number) / (f64::from(u32::MAX) + 1.0))
    };
    let avatar = if style == "organic" {
        // A picture says nothing about the others, however large it is.
        let sql = r#"SELECT "id", CASE WHEN "color" LIKE 'data:image/%' THEN 'data:image/' ELSE "color" END
            FROM "bots" WHERE "spaceId" = $1 AND "archivedAt" IS NULL"#;
        let rows = tx.rows(sql, &[space]).await?;
        let others = rows
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
        let others = others.collect::<Result<Vec<_>, Error>>()?;
        organic(&others, &asked, &mut random, now.0.unsigned_abs())?
    } else {
        seeded(&asked, &mut random, now.0.unsigned_abs())?
    };
    let id = avatar.id;
    let dedicated = new
        .dedicated
        .unwrap_or(call.services.site.computers.dedicated);
    let of = if dedicated { For::Bot(&id) } else { For::Team };
    let computer = assign::ensure(call, tx, of, kind).await?;
    let reply_mode = match new.reply_mode {
        Some(mode) => mode,
        None if long_replies => "chat",
        None => "messages",
    };
    let mode = if new.private { "private" } else { "shared" };
    // A model the Space's owner chose is not the bot's, which then runs what its members do.
    let model = policy.model.is_none().then_some(&new.model);
    let model_id = model.and_then(|model| model.model.as_deref());
    let sql = r#"INSERT INTO "bots" ("id", "spaceId", "userId", "name", "description", "instructions",
            "notifyOnFinish", "dailyCheckIns", "fleetManagement", "replyMode", "conversationMode", "color",
            "avatarSet", "avatarSetPinned", "position", "computerId", "spawnKey", "modelProvider", "modelId",
            "modelCredentialId", "thinkingLevel", "disabledBuiltinTools", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8, true), coalesce($9, true), $10, $11, $12, $13, $14, $15,
            $16, $17, $18, $19, $20, $21, $22, $23, $23)"#;
    let params: [&dyn Param; 23] = [
        &id,
        space,
        user,
        &Name(named(new.name)?),
        &new.description,
        &new.instructions,
        &new.heard,
        &new.checks_in,
        &new.manages_fleet,
        &reply_mode,
        &mode,
        &avatar.color,
        &style,
        &pinned,
        &position,
        &computer,
        &new.key.or(new.id),
        &model.and_then(|model| model.provider.as_deref()),
        &model_id,
        &model.and_then(|model| model.credential.as_deref().filter(|_| model_id.is_some())),
        &model.and_then(|model| model.thinking.as_deref()),
        &new.disabled,
        &now,
    ];
    tx.execute(sql, &params).await?;
    let sql =
        r#"INSERT INTO "threads" ("id", "spaceId", "botId", "userId") VALUES ($1, $2, $3, $4)"#;
    let params: [&dyn Param; 4] = [&row_id::create()?, space, &id, user];
    tx.execute(sql, &params).await?;
    let sql = r#"INSERT INTO "browser_profiles" ("id", "spaceId", "botId", "userId", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $5)"#;
    let params: [&dyn Param; 5] = [&row_id::create()?, space, &id, user, &now];
    tx.execute(sql, &params).await?;
    let content = format!("# {}\n\n", new.name);
    let vault = call.services.db.vault();
    memory::store::start(vault, tx, space, user, Some(&id), &content).await?;
    Ok(id)
}

/// Makes another bot like one the member sees, with the tool servers they gave it.
pub async fn duplicate(call: &Call, bot_id: &str) -> Result<Value, Error> {
    let bot = super::get(call, bot_id).await?;
    let sql = r#"SELECT bot."description", bot."instructions", bot."notifyOnFinish", bot."dailyCheckIns", bot."color",
            bot."avatarSet", bot."avatarSetPinned", coalesce(computer."scope" = 'dedicated', false),
            bot."modelProvider", bot."modelId", bot."modelCredentialId", bot."thinkingLevel",
            bot."disabledBuiltinTools", bot."replyMode"
        FROM "bots" AS bot LEFT JOIN "computers" AS computer ON computer."id" = bot."computerId"
        WHERE bot."id" = $1"#;
    let row = call
        .db
        .first(sql, &[&bot.id])
        .await?
        .ok_or(Error::Missing)?;
    let label = named(&bot.name)?;
    let name = match label {
        "" => String::new(),
        label => format!("{} copy", prefix(label, COPIED_NAME)),
    };
    let provider: Option<String> = row.try_get(8)?;
    // A provider this server no longer offers would refuse every run of the copy.
    let models = &call.services.site.models;
    let provider = provider.filter(|name| !name.is_empty() && models.allows(name));
    let offered = provider.is_some();
    let disabled: Vec<String> = row.try_get(12)?;
    let new = New {
        id: None,
        key: None,
        name: &name,
        description: row.try_get(0)?,
        instructions: row.try_get(1)?,
        heard: row.try_get(2)?,
        checks_in: row.try_get(3)?,
        manages_fleet: None,
        reply_mode: row.try_get(13)?,
        private: bot.private,
        avatar: row.try_get(4)?,
        family: None,
        style: Some((avatar_set(row.try_get(5)?), Some(row.try_get(6)?))),
        dedicated: row.try_get(7)?,
        model: Saved {
            provider,
            model: row.try_get::<_, Option<String>>(9)?.filter(|_| offered),
            credential: row.try_get::<_, Option<String>>(10)?.filter(|_| offered),
            thinking: row.try_get(11)?,
        },
        disabled: &disabled,
    };
    let copy = create(call, &new).await?;
    let id = copy.at("id").as_str().unwrap_or_default();
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let sql = r#"SELECT "id" FROM "bot_mcp_servers" WHERE "botId" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
    let rows = call.db.rows(sql, &[&bot.id, space, user]).await?;
    if rows.is_empty() {
        return Ok(copy);
    }
    let given = rows.iter().map(|row| row.try_get(0));
    let given: Vec<String> = given.collect::<Result<_, _>>()?;
    let ids = given.iter().map(|_| row_id::create());
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    let sql = r#"INSERT INTO "bot_mcp_servers"
            ("id", "spaceId", "botId", "serverId", "userId", "allowAllTools", "allowedTools", "createdAt", "updatedAt")
        SELECT copy."id", given."spaceId", $3, given."serverId", given."userId", given."allowAllTools",
            given."allowedTools", $4, $4
        FROM unnest($1::text[], $2::text[]) AS copy("id", "of")
        JOIN "bot_mcp_servers" AS given ON given."id" = copy."of""#;
    let params: [&dyn Param; 4] = [&ids, &given, &id, &Timestamp::now()];
    call.db.execute(sql, &params).await?;
    Ok(copy)
}
