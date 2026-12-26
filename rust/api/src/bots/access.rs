//! Who may use a bot, which its creator and the Space's owners decide. Mirrors
//! `packages/db/src/bots/bot-access.ts` and `releaseCalendarAutoJoin` in
//! `packages/adapters/src/bots/bot-lifecycle.ts`.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::Kind;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::Map;

use super::{Control, refused, visible};
use crate::auth::session::Actor;
use crate::jobs::{self, Job};
use crate::organizations::{Role, role};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::{is_owner, members};

const OWNERS_ONLY: &str = "Only this bot's owner or a Space owner can manage access.";

/// Why a bot cannot be kept to some people.
fn obstacle(in_group: bool, switching: bool, scope: Option<&str>) -> Option<&'static str> {
    if in_group {
        Some("in_group_chat")
    } else if switching || scope == Some("team") {
        Some("team_computer")
    } else {
        None
    }
}

/// Whether the bot is in a group chat, and what kind of computer it has.
const OBSTACLES: &str = r#"EXISTS (SELECT 1 FROM "chat_group_members" WHERE "botId" = bot."id"),
    (SELECT "scope" FROM "computers" WHERE "id" = bot."computerId")"#;

/// Who may use the bot and who else could, for someone who decides it.
pub async fn read(call: &Call, bot_id: &str) -> Result<Value, Error> {
    let owner = is_owner(&call.db, &call.actor.space_id, &call.actor.user_id).await?;
    details(&call.db, &call.actor, bot_id, owner).await
}

async fn details(
    db: &impl Queries,
    actor: &Actor,
    bot_id: &str,
    owner: bool,
) -> Result<Value, Error> {
    let sql = format!(
        r#"SELECT bot."userId", bot."conversationMode" = 'private', bot."access" = 'selected', bot."spaceRole" = 'user',
            bot."computerSwitching", bot."updatedAt", space."organizationId", space."name", {OBSTACLES}
        FROM "bots" AS bot JOIN "spaces" AS space ON space."id" = bot."spaceId"
        WHERE bot."id" = $1 AND bot."spaceId" = $2 AND ($4 OR {})"#,
        visible("bot", "$3")
    );
    let params: [&dyn Param; 4] = [&bot_id, &actor.space_id, &actor.user_id, &owner];
    let bot = db.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let maker: String = bot.try_get(0)?;
    if maker != actor.user_id && !owner {
        return Err(refused(Kind::Forbidden, OWNERS_ONLY));
    }
    let sql = r#"SELECT person."id", person."name", person."email", person."image", placed."role", member."role"
        FROM "space_members" AS placed
        JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
        JOIN "user" AS person ON person."id" = placed."userId"
        WHERE placed."spaceId" = $1 ORDER BY placed."createdAt""#;
    let (mut owners, mut others) = (Vec::new(), IndexMap::new());
    let mut in_organization = None;
    for row in db.rows(sql, &[&actor.space_id]).await? {
        let id: String = row.try_get(0)?;
        let mut person = members::person(&row, 0)?;
        if person.get("name").and_then(Value::as_str) == Some("") {
            person.insert("name", row.try_get::<_, String>(2)?);
        }
        if id == actor.user_id {
            in_organization = Some(role(row.try_get(5)?));
        }
        let owns_space = role(row.try_get(4)?) == Role::Owner;
        if id == maker || owns_space {
            person.insert("isBotOwner", id == maker);
            person.insert("isSpaceOwner", owns_space);
            owners.push(person);
        } else {
            others.insert(id, person);
        }
    }
    // Its creator and the Space's owners need no row, and one of who left the Space means nothing.
    let sql = r#"SELECT "userId", "role" = 'editor' FROM "bot_members" WHERE "botId" = $1 ORDER BY "createdAt""#;
    let mut chosen = Vec::new();
    for row in db.rows(sql, &[&bot_id]).await? {
        if let Some(person) = others.get(row.try_get::<_, &str>(0)?) {
            let mut person = person.clone();
            let edits: bool = row.try_get(1)?;
            person.insert("role", if edits { "editor" } else { "user" });
            chosen.push(person);
        }
    }
    let private: bool = bot.try_get(1)?;
    let shares = owner && private && in_organization.is_some_and(|role| role != Role::Member);
    let mut shown = Object::default();
    if shares {
        let people = members::addable(db, bot.try_get(6)?, &actor.space_id).await?;
        if !people.is_empty() {
            let name = Value::from(bot.try_get::<_, String>(7)?);
            let sharing = Object::from_iter([("spaceName", name), ("people", people.into())]);
            shown.insert("organizationSharing", sharing);
        }
    }
    let (selected, uses): (bool, bool) = (bot.try_get(2)?, bot.try_get(3)?);
    let updated: Timestamp = bot.try_get(5)?;
    let obstacle = obstacle(bot.try_get(8)?, bot.try_get(4)?, bot.try_get(9)?);
    let others: Vec<Object> = others.into_values().collect();
    shown.insert("botId", bot_id);
    shown.insert("access", if selected { "selected" } else { "space" });
    shown.insert("spaceRole", if uses { "user" } else { "editor" });
    shown.insert("members", chosen);
    shown.insert("owners", owners);
    shown.insert("spaceMembers", others);
    shown.insert("canRestrictReason", obstacle);
    shown.insert("updatedAt", updated.iso());
    Ok(shown.into())
}

/// Brings somebody of the organization into the Space to use a private bot, and changes nothing
/// about who else sees it.
pub async fn distribute(call: &Call, input: &Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let (bot_id, person) = (given(input, "botId"), given(input, "userId"));
    let tx = call.db.begin(Options::default()).await?;
    let added = members::add_for_admin(&tx, &actor.space_id, &actor.user_id, person).await?;
    let bot = Control::locked(&tx, actor, bot_id).await?;
    if !added || !bot.private || bot.updated.iso() != given(input, "expectedUpdatedAt") {
        let message = "Sharing changed. Refresh and try again.";
        return Err(refused(Kind::Conflict, message));
    }
    if bot.selected {
        add(&tx, actor, bot_id, &[(person, "user")]).await?;
    }
    let sql = r#"UPDATE "bots" SET "updatedAt" = $2,
        "spaceRole" = CASE WHEN "access" = 'space' THEN 'user' ELSE "spaceRole" END WHERE "id" = $1"#;
    tx.execute(sql, &[&bot_id, &Timestamp::now()]).await?;
    let shown = details(&tx, actor, bot_id, true).await?;
    tx.commit().await?;
    Ok(shown)
}

/// Lets these people use the bot, each in their role.
async fn add(
    tx: &Transaction,
    actor: &Actor,
    bot_id: &str,
    people: &[(&str, &str)],
) -> Result<(), Error> {
    let ids: Vec<String> = people.iter().map(|(id, _)| (*id).to_owned()).collect();
    let roles: Vec<String> = people.iter().map(|(_, role)| (*role).to_owned()).collect();
    let sql = r#"INSERT INTO "bot_members" ("spaceId", "botId", "userId", "role", "createdAt")
        SELECT $1, $2, given."person", given."role", $5
        FROM unnest($3::text[], $4::text[]) AS given("person", "role")"#;
    let params: [&dyn Param; 5] = [&actor.space_id, &bot_id, &ids, &roles, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// Opens the bot to the whole Space, or keeps it to those chosen.
pub async fn set(call: &Call, input: &Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let bot_id = given(input, "botId");
    let tx = call.db.begin(Options::default()).await?;
    let bot = Control::locked(&tx, actor, bot_id).await?;
    let owner = is_owner(&tx, &actor.space_id, &actor.user_id).await?;
    if bot.user_id != actor.user_id && !owner {
        if bot.selected {
            // Someone it is kept from does not learn that it exists.
            bot.role_of(&tx, actor, bot_id).await?;
        }
        return Err(refused(Kind::Forbidden, OWNERS_ONLY));
    }
    let expected = input.at("expectedUpdatedAt").as_str();
    if expected.is_some_and(|expected| expected != bot.updated.iso()) {
        let message = "Access settings changed while you were editing. Refresh and try again.";
        return Err(refused(Kind::Conflict, message));
    }
    let now = Timestamp::now();
    let role = input.at("spaceRole").as_str();
    let clear = r#"DELETE FROM "bot_members" WHERE "botId" = $1"#;
    if given(input, "access") == "selected" {
        restrictable(&tx, &bot, bot_id).await?;
        let chosen = choose(&tx, actor, &bot, input).await?;
        let sql = r#"UPDATE "bots" SET "access" = 'selected', "updatedAt" = $2,
            "spaceRole" = coalesce($3, "spaceRole") WHERE "id" = $1"#;
        tx.execute(sql, &[&bot_id, &now, &role]).await?;
        tx.execute(clear, &[&bot_id]).await?;
        let people: Vec<_> = chosen
            .people
            .iter()
            .map(|(id, role)| (*id, *role))
            .collect();
        if !people.is_empty() {
            add(&tx, actor, bot_id, &people).await?;
        }
        let mut kept = chosen.owners;
        kept.extend(people.iter().map(|(id, _)| (*id).to_owned()));
        kept.push(bot.user_id);
        release_calendars(&tx, bot_id, &kept).await?;
    } else {
        let sql = r#"UPDATE "bots" SET "access" = 'space', "updatedAt" = $2, "spaceRole" = coalesce(
            $3, CASE WHEN "spaceRole" = 'user' THEN 'user' ELSE 'editor' END) WHERE "id" = $1"#;
        tx.execute(sql, &[&bot_id, &now, &role]).await?;
        tx.execute(clear, &[&bot_id]).await?;
    }
    let shown = details(&tx, actor, bot_id, owner).await?;
    tx.commit().await?;
    Ok(shown)
}

/// Refuses to keep a bot to some people that others reach through a group or its computer.
async fn restrictable(tx: &Transaction, bot: &Control, bot_id: &str) -> Result<(), Error> {
    let sql = format!(r#"SELECT {OBSTACLES} FROM "bots" AS bot WHERE bot."id" = $1"#);
    let row = tx.first(&sql, &[&bot_id]).await?.ok_or(Error::Missing)?;
    let message = match obstacle(row.try_get(0)?, bot.switching, row.try_get(1)?) {
        None => return Ok(()),
        Some("in_group_chat") => "Remove this bot from group chats before restricting access.",
        Some(_) if bot.switching => {
            "Wait for the computer switch to finish before restricting access."
        }
        Some(_) => "Switch this bot off the Team Computer before restricting access.",
    };
    Err(refused(Kind::Conflict, message))
}

/// Who may use a bot from now on.
struct Chosen<'a> {
    /// The Space's owners, who always may.
    owners: Vec<String>,
    people: IndexMap<&'a str, &'a str>,
}

async fn choose<'a>(
    tx: &Transaction,
    actor: &Actor,
    bot: &Control,
    input: &'a Value,
) -> Result<Chosen<'a>, Error> {
    let sql = r#"SELECT "userId", "role" FROM "space_members" WHERE "spaceId" = $1"#;
    let mut owns = HashMap::new();
    for row in tx.rows(sql, &[&actor.space_id]).await? {
        let owner = role(row.try_get(1)?) == Role::Owner;
        owns.insert(row.try_get::<_, String>(0)?, owner);
    }
    let mut people = IndexMap::new();
    for entry in input.at("members").as_array().into_iter().flatten() {
        let person = given(entry, "userId");
        let Some(owner) = owns.get(person) else {
            let message = "All selected people must belong to this Space.";
            return Err(refused(Kind::BadRequest, message));
        };
        if !owner && person != bot.user_id {
            people.insert(person, given(entry, "role"));
        }
    }
    let owners = owns.into_iter().filter(|(_, owner)| *owner);
    Ok(Chosen {
        owners: owners.map(|(id, _)| id).collect(),
        people,
    })
}

/// Ends that a bot joins the meetings of anyone who may no longer use it, but `kept`. A provider of
/// meetings that is off now still cleans up what it booked once it is back, so that waits as a job.
pub async fn release_calendars(
    tx: &Transaction,
    bot_id: &str,
    kept: &[String],
) -> Result<(), Error> {
    let system = tx
        .elevate("release calendar rules for members losing bot access")
        .await?;
    let sql = r#"DELETE FROM "meeting_calendar_rules" AS rule USING "meeting_calendar_connections" AS calendar
        WHERE rule."botId" = $1 AND calendar."id" = rule."connectionId" AND NOT (calendar."userId" = ANY($2))
        RETURNING rule."connectionId""#;
    let rows = system.rows(sql, &[&bot_id, &kept]).await?;
    let calendars = rows.iter().map(|row| row.try_get(0));
    let calendars: HashSet<String> = calendars.collect::<Result<_, _>>()?;
    let calendars = Vec::from_iter(calendars);
    let sql = r#"UPDATE "meeting_calendar_bookings" AS booked SET "withdrawn" = true FROM "meeting_sessions" AS session
        WHERE session."id" = booked."sessionId" AND session."botId" = $1
            AND booked."connectionId" = ANY($2) AND booked."startsAt" > now()"#;
    if !calendars.is_empty() {
        system.execute(sql, &[&bot_id, &calendars]).await?;
    }
    system.restore().await?;
    for calendar in &calendars {
        let payload = Map::from_iter([("connectionId".to_owned(), calendar.as_str().into())]);
        let queue = format!("meeting-calendar:{calendar}");
        let key = format!("meeting-calendar:retire:{calendar}:{bot_id}");
        let job = Job {
            queue: Some(&queue),
            ..Job::new("meeting.calendar-sync", payload, &key, Timestamp::now())
        };
        jobs::enqueue(tx, job).await?;
    }
    Ok(())
}
