//! Bots people on this server share as templates once an admin approves: what is shared, and the
//! requests. Mirrors `apps/api/src/bots/bot-template-shares.ts`; the reviewing half is in
//! `routes/bots/templates.rs`.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, trim};
use rakazo_core::logging::redact_text;
use rakazo_core::messages::credentials::{has_random_token, looks_like_one};
use rakazo_core::random;
use rakazo_core::sealed::digest;
use rakazo_core::skills::{SkillFile, forced_name, named};
use rakazo_db::query::{Options, Queries};
use rakazo_db::text::{stored_json, strip_directional_controls};
use rakazo_db::value::{Param, Timestamp};
use rakazo_db::{Row, row_id};

use crate::auth::admins;
use crate::auth::session::Actor;
use crate::routes::{given, moment, text};
use crate::routines::all_repeat;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::skills;
use crate::stored::StoredShape;

/// How the id of a listing starts, which the ones that come with the server never have.
pub const LISTED: &str = "shared-";
const MOST_SKILLS: usize = 5;
const MOST_ROUTINES: usize = 5;
const MOST_LISTED: i64 = 100;
const UNREADABLE: &str = "A shared bot template cannot be read; it is left out";

/// Has open apps read the templates again.
pub fn changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed("deployment:model", "botTemplates");
}

/// The same where one of these bots is shared or asked to be: an archived one is not offered.
pub async fn tell_of(call: &Call, bots: &[String]) -> Result<(), Error> {
    let sql = r#"SELECT 1 FROM "bot_template_shares" WHERE "botId" = ANY($1) LIMIT 1"#;
    if call.db.first(sql, &[&bots]).await?.is_some() {
        changed(call);
    }
    Ok(())
}

const TEMPLATE: StoredShape<'static> = StoredShape {
    table: "bot_template_shares",
    name: "template",
    shape: "bot/template",
};
/// What [`share`] reads.
pub const SHARE: &str = r#""id", "status", "reason", "template", "createdAt""#;

/// The request, unless its template can no longer be read.
pub fn share(call: &Call, row: &Row) -> Result<Option<Value>, Error> {
    let stored: serde_json::Value = row.try_get(3)?;
    let Some(template) = TEMPLATE.read(&call.services, &stored.into()) else {
        return Ok(None);
    };
    let share = [
        ("id", text(row, 0)?),
        ("status", text(row, 1)?),
        ("reason", text(row, 2)?),
        ("template", template),
        ("createdAt", moment(row, 4)?),
    ];
    Ok(Some(share.into_iter().collect::<Object>().into()))
}

/// The same, where someone has to repair one that cannot be read: it is left out.
pub fn listed(call: &Call, row: &Row) -> Result<Option<Value>, Error> {
    let share = share(call, row)?;
    if share.is_none() {
        TEMPLATE.report(&call.services, row.try_get(0)?, UNREADABLE);
    }
    Ok(share)
}

/// The same, where nothing goes on without it.
pub fn required(call: &Call, row: &Row) -> Result<Value, Error> {
    let share = share(call, row)?;
    let id = row.try_get(0)?;
    Ok(share.ok_or_else(|| TEMPLATE.refused(id))?)
}

/// A listing's id, which its later versions keep. One listed again after it was taken down gets
/// another, so its versions never start over under an id people saw.
pub fn listing_id() -> Result<String, Failure> {
    Ok(format!("{LISTED}{}", hex::encode(random::bytes::<12>()?)))
}

/// The listed templates, or the one with this id, those approved last first. Listings are for the
/// whole server, so whether their bots are archived is read across Spaces.
pub async fn approved(call: &Call, id: Option<&str>) -> Result<Vec<Value>, Error> {
    let system = call
        .services
        .db
        .system("list shared bot templates whose bots are not archived");
    let sql = r#"SELECT share."id", share."template", share."templateId", share."version"
        FROM "bot_template_shares" AS share
        JOIN "bots" AS bot ON bot."id" = share."botId" AND bot."archivedAt" IS NULL
        WHERE share."status" = 'approved' AND share."version" IS NOT NULL
            AND ($1::text IS NULL OR share."templateId" = $1)
        ORDER BY share."reviewedAt" DESC, share."id" LIMIT $2"#;
    let mut templates = Vec::new();
    for row in system.rows(sql, &[&id, &MOST_LISTED]).await? {
        let stored: serde_json::Value = row.try_get(1)?;
        let Some(template) = TEMPLATE.read(&call.services, &stored.into()) else {
            TEMPLATE.report(&call.services, row.try_get(0)?, UNREADABLE);
            continue;
        };
        let mut template = template.as_object().cloned().unwrap_or_default();
        template.insert("id", row.try_get::<_, &str>(2)?);
        template.insert("version", f64::from(row.try_get::<_, i32>(3)?));
        let listed = call.services.contract.shape("bot/listed", &template.into());
        let wrong =
            |_| Failure::new("A shared bot template has an id or a version that no template has");
        templates.push(listed.map_err(wrong)?);
    }
    Ok(templates)
}

/// Refuses anybody but the person who made the bot, whose name, description and instructions it
/// answers. A Space's other members can chat with it, but never list it.
pub async fn own_bot(
    db: &impl Queries,
    actor: &Actor,
    bot: &str,
    archived_too: bool,
) -> Result<[String; 3], Error> {
    let sql = r#"SELECT "userId" = $3, "name", "description", "instructions" FROM "bots"
        WHERE "id" = $1 AND "spaceId" = $2 AND ($4 OR "archivedAt" IS NULL)"#;
    let params: [&dyn Param; 4] = [&bot, &actor.space_id, &actor.user_id, &archived_too];
    let refuse = |kind, message: &str| Err(ClientError::new(kind, message).into());
    let Some(row) = db.first(sql, &params).await? else {
        return refuse(Kind::NotFound, "That bot no longer exists.");
    };
    if !row.try_get::<_, bool>(0)? {
        let message = "Only the person who made this bot can share it.";
        return refuse(Kind::Forbidden, message);
    }
    Ok([row.try_get(1)?, row.try_get(2)?, row.try_get(3)?])
}

/// What sharing the bot would list: its name, description and instructions, its scheduled
/// routines, and those of the member's own skills that these name. Nothing else has a place in a
/// template.
async fn draft(
    call: &Call,
    db: &impl Queries,
    bot: &str,
    archived_too: bool,
) -> Result<Object, Error> {
    let [name, description, instructions] = own_bot(db, &call.actor, bot, archived_too).await?;
    // What an email, a webhook or another event starts depends on accounts of the owner, an end is
    // one of the owner's calendar, and one of someone's private chat is theirs.
    let sql = r#"SELECT "name", "prompt", "crons" FROM "routines"
        WHERE "botId" = $1 AND "userId" = $2 AND NOT "webhookEnabled" AND NOT "githubEnabled"
            AND "messageProvider" IS NULL AND "emailSenders" IS NULL AND "memberUserId" IS NULL
            AND "endsAt" IS NULL
        ORDER BY "createdAt""#;
    let mut routines: Vec<Value> = Vec::new();
    for row in db.rows(sql, &[&bot, &call.actor.user_id]).await? {
        let crons: Vec<String> = row.try_get(2)?;
        if routines.len() >= MOST_ROUTINES || !all_repeat(&crons) {
            continue;
        }
        let crons: Vec<Value> = crons.iter().map(|cron| cron.as_str().into()).collect();
        let routine = Object::from_iter([
            ("name", text(&row, 0)?),
            ("prompt", text(&row, 1)?),
            ("crons", crons.into()),
        ]);
        let shape = call
            .services
            .contract
            .shape("bot/template/routine", &routine.into());
        routines.extend(shape);
    }
    // Every skill that the owner sees counts, so that a name is not taken for a shorter one's.
    let all = skills::kept(db, &call.actor).await?;
    let mut known: Vec<&str> = skills::builtin_names().collect();
    known.extend(all.iter().map(|skill| skill.name.as_str()));
    let lower: HashSet<String> = known.iter().map(|name| name.to_lowercase()).collect();
    let mut mentioned: HashSet<String> = HashSet::new();
    let mut add = |names: Vec<&str>| mentioned.extend(names.iter().map(|name| name.to_lowercase()));
    add(named(&instructions, known.iter().copied()));
    for routine in &routines {
        let prompt = given(routine, "prompt");
        match forced_name(prompt).filter(|name| lower.contains(&name.to_lowercase())) {
            Some(name) => add(vec![name]),
            None => add(named(prompt, known.iter().copied())),
        }
    }
    let mut chosen: Vec<Value> = Vec::new();
    for skill in &all {
        // The first of its name is the one that is meant.
        if !mentioned.remove(&skill.name.to_lowercase()) || !skill.is_written_by_member() {
            continue;
        }
        let Ok(file) = SkillFile::read(&skill.content) else {
            continue;
        };
        let entry = Object::from_iter([
            ("name", Value::from(skill.name.as_str())),
            ("description", file.description.into()),
            ("body", trim(&file.body).into()),
        ]);
        let shape = call
            .services
            .contract
            .shape("bot/template/skill", &entry.into());
        chosen.extend(shape);
    }
    chosen.truncate(MOST_SKILLS);
    Ok(Object::from_iter([
        ("name", Value::from(name)),
        ("description", description.into()),
        ("instructions", instructions.into()),
        ("skills", chosen.into()),
        ("routines", routines.into()),
    ]))
}

/// Tells what the bot shares, so that one which changed since its owner looked is refused.
fn fingerprint(draft: &Object) -> String {
    let draft = serde_json::Value::from(Value::from(draft.clone()));
    digest(json_text(&draft))
}

/// The owner's side: what the bot would share, its request, and whether it is listed.
pub async fn state(call: &Call, bot: &str) -> Result<Value, Error> {
    let tx = call.db.begin(Options::default()).await?;
    // Held while its owner is checked and the requests are read, so that a former owner never
    // reads the request of a new one.
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 FOR SHARE"#;
    tx.rows(sql, &[&bot]).await?;
    let draft = draft(call, &tx, bot, true).await?;
    // One that waits is what the owner sent last, whatever was reviewed since.
    let sql = format!(
        r#"SELECT {SHARE} FROM "bot_template_shares" WHERE "botId" = $1 AND ("userId" = $2 OR "status" = 'approved')
        ORDER BY "status" = 'pending' DESC, coalesce("reviewedAt", "createdAt") DESC, "createdAt" DESC"#
    );
    let rows = tx.rows(&sql, &[&bot, &call.actor.user_id]).await?;
    let mut latest = None;
    let mut is_listed = false;
    for row in &rows {
        is_listed |= row.try_get::<_, &str>(1)? == "approved";
        let share = listed(call, row)?;
        latest = latest.or(share);
    }
    tx.commit().await?;
    let state = Object::from_iter([
        ("fingerprint", Value::from(fingerprint(&draft))),
        ("latest", latest.unwrap_or(Value::Null)),
        ("listed", is_listed.into()),
    ]);
    Ok(state.into())
}

/// Every text of a template.
fn texts<'a>(value: &'a Value, all: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => all.push(text),
        Value::Array(items) => items.iter().for_each(|item| texts(item, all)),
        Value::Object(fields) => fields.values().for_each(|field| texts(field, all)),
        _ => {}
    }
}

fn unfit(message: &str) -> ClientError {
    ClientError::new(Kind::UnprocessableContent, message)
}

/// What the owner asks to list, checked. Nothing the log would hide goes into it.
fn template(call: &Call, mut draft: Object, summary: &str) -> Result<Value, Error> {
    draft.insert("summary", summary);
    draft.insert("apps", Vec::<Value>::new());
    // Text that is drawn in another order than it was written in could read differently to the
    // admin.
    let written = json_text(&serde_json::Value::from(Value::from(draft)));
    let written: serde_json::Value = serde_json::from_str(&strip_directional_controls(&written))
        .map_err(|error| Failure::of(&error))?;
    let written = Value::from(written);
    if trim(given(&written, "name")).is_empty() {
        let error = unfit("Give this bot a name before sharing it.");
        return Err(error.with_code("template_no_name").into());
    }
    if trim(given(&written, "instructions")).is_empty() {
        let error = unfit("Give this bot instructions before sharing it.");
        return Err(error.with_code("template_no_instructions").into());
    }
    let checked = TEMPLATE.read(&call.services, &written);
    let template = checked.ok_or_else(|| unfit("Check the summary, then send it again."))?;
    let mut all = Vec::new();
    texts(&template, &mut all);
    let is_personal =
        |text: &&str| redact_text(text) != *text || looks_like_one(text) || has_random_token(text);
    if all.iter().any(is_personal) {
        let error = unfit(
            "Remove keys, secrets, email addresses and home folder paths from this bot before sharing it.",
        );
        return Err(error.with_code("template_personal_details").into());
    }
    Ok(template)
}

/// Asks the admins to list the bot. A new request takes the place of one that waits or was turned
/// down. What is listed stays until the new one is approved.
pub async fn send(call: &Call, input: &Value) -> Result<Value, Error> {
    let conflict = |message: &str| ClientError::new(Kind::Conflict, message);
    if !admins::any(&call.services).await? {
        return Err(conflict("This server has no admins to review shared bots.").into());
    }
    let bot = given(input, "botId");
    own_bot(&call.db, &call.actor, bot, false).await?;
    let tx = call.db.begin(Options::default()).await?;
    // One at a time, so that only one waits when it is sent twice.
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 FOR UPDATE"#;
    tx.rows(sql, &[&bot]).await?;
    let draft = draft(call, &tx, bot, false).await?;
    if fingerprint(&draft) != given(input, "fingerprint") {
        let error = conflict("This bot changed since you opened this. Send it again.");
        return Err(error.with_code("template_changed").into());
    }
    let template = template(call, draft, given(input, "summary"))?;
    let sql = r#"DELETE FROM "bot_template_shares" WHERE "botId" = $1 AND "status" IN ('pending', 'rejected')"#;
    tx.execute(sql, &[&bot]).await?;
    // That waited for a review in progress, whose approval this sees.
    let sql = r#"SELECT "templateId" FROM "bot_template_shares" WHERE "botId" = $1 AND "status" = 'approved'"#;
    let listed = tx.first(sql, &[&bot]).await?;
    let listing = match listed {
        Some(row) => row.try_get(0)?,
        None => listing_id()?,
    };
    let sql = format!(
        r#"INSERT INTO "bot_template_shares" ("id", "templateId", "botId", "userId", "template", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6) RETURNING {SHARE}"#
    );
    let template = serde_json::Value::from(template);
    let params: [&dyn Param; 6] = [
        &row_id::create()?,
        &listing,
        &bot,
        &call.actor.user_id,
        &*stored_json(&template),
        &Timestamp::now(),
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    tx.commit().await?;
    required(call, &row)
}
