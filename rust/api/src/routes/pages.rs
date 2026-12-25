//! Pages a member's bots made for them. Mirrors `apps/api/src/routes/pages.ts`,
//! `content/pages.ts` and `content/page-apps.ts`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_core::js::{json_text, parse_json};
use rakazo_core::random;
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_db::{Row, row_id};
use serde_json::Map;

use super::pins::next_position;
use super::{given, holding, icon_color, moment, text};
use crate::auth::session::Actor;
use crate::jobs::{self, Job};
use crate::pages::links::{alone, close, open, shared};
use crate::pages::sharing::Owner;
use crate::pages::{images, lists, sources, state, tell};
use crate::routines::from_page;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 11] = procedures![
    "pages/list" => list,
    "pages/get" => get,
    "pages/rename" => rename,
    "pages/setVisibility" => set_visibility,
    "pages/chatPins" => chat_pins,
    "pages/pin" => pin,
    "pages/routineAction" => routine_action,
    "pages/readCollection" => lists::read,
    "pages/writeCollection" => lists::write,
    "pageApps/install" => install,
    "pageApps/remove" => remove_app,
];

/// Enough for every device someone keeps; a runaway client stops here.
const APPS_MAX: i64 = 50;
/// An app nobody opened by then failed to install on the device.
const UNUSED_APP: i64 = 60 * 60 * 1000;
/// What a page can ask of whoever shows it, in this release.
const ABILITIES: [&str; 2] = ["ask", "notify"];

/// Of the member `$2`.
const SUMMARY: &str = r#"page."id", page."title", page."botId", page."groupId", page."visibility",
    page."spaceAccess" IS NOT NULL, page."currentVersion", page."icon", page."iconColor",
    page."createdAt", page."updatedAt", page."chatPinnedAt" IS NOT NULL,
    EXISTS (SELECT 1 FROM "sidebar_pins" AS pinned
        WHERE pinned."pageId" = page."id" AND pinned."userId" = $2)"#;
const MINE: &str = r#"page."spaceId" = $1 AND page."userId" = $2"#;

fn summary(row: &Row) -> Result<Object, Error> {
    let visibility: String = row.try_get(4)?;
    let visibility = match visibility.as_str() {
        "link" | "people" => visibility,
        _ => "private".into(),
    };
    let summary = [
        ("id", text(row, 0)?),
        ("title", text(row, 1)?),
        ("botId", text(row, 2)?),
        ("groupId", text(row, 3)?),
        ("visibility", visibility.into()),
        ("spaceWide", row.try_get::<_, bool>(5)?.into()),
        ("currentVersion", row.try_get::<_, i32>(6)?.into()),
        ("pinned", row.try_get::<_, bool>(12)?.into()),
        ("chatPinned", row.try_get::<_, bool>(11)?.into()),
        ("icon", text(row, 7)?),
        ("iconColor", icon_color(row, 8)?),
        ("createdAt", moment(row, 9)?),
        ("updatedAt", moment(row, 10)?),
    ];
    Ok(summary.into_iter().collect())
}

/// One of the member's own pages.
async fn own(db: &impl Queries, call: &Call, page: &str) -> Result<Object, Error> {
    let sql = format!(r#"SELECT {SUMMARY} FROM "pages" AS page WHERE {MINE} AND page."id" = $3"#);
    let Actor { user_id, space_id } = &call.actor;
    let row = db.first(&sql, &[space_id, user_id, &page]).await?;
    summary(&row.ok_or(Error::Missing)?)
}

/// The pin a list stopped at.
struct PinCursor {
    position: f64,
    created_at: Timestamp,
    id: String,
}

/// The last page of a list, and its pin when the list stopped among the pinned ones.
struct Cursor {
    pin: Option<PinCursor>,
    updated_at: Timestamp,
    id: String,
}

fn parse_cursor(text: &str) -> Option<Cursor> {
    let text = URL_SAFE_NO_PAD.decode(text).ok()?;
    let cursor: Value = parse_json(std::str::from_utf8(&text).ok()?).ok()?;
    let id = |of: &Value| {
        of.at("id")
            .as_str()
            .filter(|id| !id.contains('\0'))
            .map(str::to_owned)
    };
    let at = |of: &Value, name| of.at(name).as_str().and_then(instant).map(Timestamp);
    let pin = match cursor.at("pin") {
        Value::Undefined => None,
        pin => Some(PinCursor {
            position: pin.at("position").as_number()?,
            created_at: at(pin, "createdAt")?,
            id: id(pin)?,
        }),
    };
    Some(Cursor {
        pin,
        updated_at: at(&cursor, "updatedAt")?,
        id: id(&cursor)?,
    })
}

fn next_cursor(last: &(Object, Option<Object>)) -> String {
    let (page, pin) = last;
    let part = |name| page.get(name).cloned().unwrap_or_default();
    let pin = pin.clone().map_or(Value::Undefined, Value::from);
    let cursor: Object = [
        ("pin", pin),
        ("updatedAt", part("updatedAt")),
        ("id", part("id")),
    ]
    .into_iter()
    .collect();
    URL_SAFE_NO_PAD.encode(json_text(&Value::from(cursor)))
}

/// Pinned pages in the sidebar's order and then the rest, the last changed first.
async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let asked = |name| input.at(name).as_str().filter(|text| !text.is_empty());
    let cursor = asked("cursor").map(|cursor| {
        let invalid = || ClientError::new(Kind::BadRequest, "Invalid page list cursor");
        parse_cursor(cursor).ok_or_else(invalid)
    });
    let cursor = cursor.transpose()?;
    let shown = |items: Vec<Object>, next: Option<String>| -> Value {
        let shown: Object = [("items", Value::from(items)), ("nextCursor", next.into())]
            .into_iter()
            .collect();
        shown.into()
    };
    // The database stores no NUL, so no title has one.
    if asked("query").is_some_and(|query| query.contains('\0')) {
        return Ok(shown(Vec::new(), None));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let limit = input.at("limit").as_number().unwrap_or(30.0) as usize;
    let (bot, group, words) = (
        asked("botId"),
        asked("groupId"),
        asked("query").map(holding),
    );
    // A bot's own pages are not those of the groups it is in.
    let wanted = format!(
        r#"{MINE} AND ($3::text IS NULL OR page."groupId" = $3)
            AND ($4::text IS NULL OR page."botId" = $4 AND ($3 IS NOT NULL OR page."groupId" IS NULL))
            AND ($5::text IS NULL OR page."title" ILIKE $5)"#
    );
    let after_pin = cursor.as_ref().map(|cursor| cursor.pin.as_ref());
    let mut rows: Vec<(Object, Option<Object>)> = Vec::new();
    if !matches!(after_pin, Some(None)) {
        let after = after_pin.flatten();
        let position = after.map(|pin| pin.position);
        let created = after.map(|pin| pin.created_at);
        let id = after.map(|pin| pin.id.as_str());
        let take = i64::try_from(limit + 1).unwrap_or(i64::MAX);
        let sql = format!(
            r#"SELECT {SUMMARY}, pin."position", pin."createdAt", pin."id" FROM "sidebar_pins" AS pin
            JOIN "pages" AS page ON page."id" = pin."pageId"
            WHERE pin."spaceId" = $1 AND pin."userId" = $2 AND {wanted}
                AND ($6::float8 IS NULL OR pin."position" > $6
                    OR pin."position" = $6 AND (pin."createdAt" > $7
                        OR pin."createdAt" = $7 AND pin."id" > $8))
            ORDER BY pin."position", pin."createdAt", pin."id" LIMIT $9"#
        );
        let params: [&dyn Param; 9] = [
            space_id, user_id, &group, &bot, &words, &position, &created, &id, &take,
        ];
        for row in call.db.rows(&sql, &params).await? {
            let pin = [
                ("position", row.try_get::<_, f64>(13)?.into()),
                ("createdAt", moment(&row, 14)?),
                ("id", text(&row, 15)?),
            ];
            rows.push((summary(&row)?, Some(pin.into_iter().collect())));
        }
    }
    if rows.len() <= limit {
        let after = cursor.as_ref().filter(|cursor| cursor.pin.is_none());
        let updated = after.map(|cursor| cursor.updated_at);
        let id = after.map(|cursor| cursor.id.as_str());
        // A page unpinned since the pinned ones were read is already listed.
        let listed = rows.iter().filter_map(|(page, _)| page.get("id")?.as_str());
        let listed: Vec<String> = listed.map(str::to_owned).collect();
        let take = i64::try_from(limit + 1 - rows.len()).unwrap_or(i64::MAX);
        let sql = format!(
            r#"SELECT {SUMMARY} FROM "pages" AS page WHERE {wanted}
                AND NOT EXISTS (SELECT 1 FROM "sidebar_pins" AS pin
                    WHERE pin."pageId" = page."id" AND pin."userId" = $2)
                AND page."id" <> ALL($6)
                AND ($7::timestamp IS NULL OR page."updatedAt" < $7
                    OR page."updatedAt" = $7 AND page."id" < $8)
            ORDER BY page."updatedAt" DESC, page."id" DESC LIMIT $9"#
        );
        let params: [&dyn Param; 9] = [
            space_id, user_id, &group, &bot, &words, &listed, &updated, &id, &take,
        ];
        for row in call.db.rows(&sql, &params).await? {
            rows.push((summary(&row)?, None));
        }
    }
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = rows.last().filter(|_| more).map(next_cursor);
    let items = rows.into_iter().map(|(page, _)| page).collect();
    Ok(shown(items, next))
}

/// What the share controls need to know.
async fn sharing(call: &Call, page: &str, source: &str) -> Result<Object, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let sql = r#"SELECT "spaceAccess", "memberUserId" IS NOT NULL,
            EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = $2 AND "userId" <> $3)
        FROM "pages" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&page, space_id, user_id]).await?;
    let row = row.ok_or(Error::Missing)?;
    let owner = Owner {
        space_id,
        user_id,
        private: row.try_get(1)?,
    };
    let (lists, editable) = owner.lists(call, source).await?;
    let access: Option<String> = row.try_get(0)?;
    let access = access.filter(|access| matches!(access.as_str(), "view" | "edit"));
    let sharing = [
        ("spaceAccess", access.into()),
        ("hasSpaceMembers", row.try_get::<_, bool>(2)?.into()),
        ("lists", lists.into()),
        ("editable", Value::from(editable)),
    ];
    Ok(sharing.into_iter().collect())
}

async fn get(call: Call, input: Value) -> Result<Value, Error> {
    let services = &call.services;
    let id = given(&input, "pageId");
    let mut page = own(&call.db, &call, id).await?;
    let current = page.get("currentVersion").and_then(Value::as_number);
    let version = input.at("version").as_number().or(current);
    let latest = version == current;
    #[allow(clippy::cast_possible_truncation)]
    let wanted = version.unwrap_or(1.0) as i32;
    let sql = r#"SELECT version."id", version."source", version."code", version."images",
            version."abilities", person."name", person."image"
        FROM "page_versions" AS version LEFT JOIN "user" AS person ON person."id" = $3
        WHERE version."pageId" = $1 AND version."version" = $2"#;
    let row = call
        .db
        .first(sql, &[&id, &wanted, &call.actor.user_id])
        .await?;
    let row = row.ok_or(Error::Missing)?;
    let source: String = row.try_get(1)?;
    let private = page.get("visibility").and_then(Value::as_str) == Some("private");
    if latest
        && private
        && let Some(widget) = sources::widget(&services.contract, &source)
    {
        page.insert("widget", widget);
    }
    let known: Vec<String> = row.try_get(4)?;
    let owner = [
        (
            "name",
            Value::from(row.try_get::<_, Option<String>>(5)?.unwrap_or_default()),
        ),
        ("image", text(&row, 6)?),
    ];
    let shown = images(services, row.try_get(0)?, row.try_get(3)?);
    page.insert("viewerSpaceId", call.actor.space_id.as_str());
    page.insert("version", f64::from(wanted));
    page.insert("code", text(&row, 2)?);
    page.insert("images", shown.unwrap_or_else(|| Object::new().into()));
    page.insert(
        "abilities",
        abilities(|ability| known.iter().any(|it| it == ability)),
    );
    page.insert("owner", owner.into_iter().collect::<Object>());
    let mut url = None;
    if input.at("link").is_truthy() {
        // A token that cannot be read hides only the link.
        url = shared(&call, id)
            .await?
            .readable_url(&call)
            .await
            .unwrap_or_default();
        let space = &call.actor.space_id;
        page.insert("printUrl", alone(&services.site, id, "/print", space));
        page.insert("appUrl", alone(&services.site, id, "", space));
        page.insert("sharing", sharing(&call, id, &source).await?);
    }
    page.insert("shareUrl", url);
    if latest {
        let db = services.db.system("read the owner's saved page values");
        page.insert(
            "readerState",
            state::read(services, &db, id, &call.actor.user_id).await?,
        );
    }
    Ok(page.into())
}

/// The abilities this release knows that are also `wanted`.
fn abilities(wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let abilities = ABILITIES.into_iter().filter(|ability| wanted(ability));
    abilities.map(str::to_owned).collect()
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    let (id, title) = (given(&input, "pageId"), given(&input, "title"));
    let sql = format!(
        r#"UPDATE "pages" AS page SET "title" = $4, "updatedAt" = $5
        WHERE {MINE} AND page."id" = $3 RETURNING {SUMMARY}"#
    );
    let Actor { user_id, space_id } = &call.actor;
    let params: [&dyn Param; 5] = [space_id, user_id, &id, &Name(title), &Timestamp::now()];
    let row = call.db.first(&sql, &params).await?;
    let renamed = summary(&row.ok_or(Error::Missing)?)?;
    call.services.signals.page_changed(id);
    Ok(renamed.into())
}

async fn set_visibility(call: Call, input: Value) -> Result<Value, Error> {
    let (id, visibility) = (given(&input, "pageId"), given(&input, "visibility"));
    let url = match visibility {
        "link" => Some(open(&call, id).await?),
        _ => close(&call, id, visibility, input.at("spaceAccess").as_str()).await?,
    };
    let now: Object = [
        ("visibility", Value::from(visibility)),
        ("shareUrl", url.into()),
    ]
    .into_iter()
    .collect();
    Ok(now.into())
}

async fn chat_pins(call: Call, input: Value) -> Result<Value, Error> {
    let asked = |name| input.at(name).as_str().filter(|id| !id.is_empty());
    let (chat, id) = match (asked("groupId"), asked("botId")) {
        (Some(group), _) => (r#""groupId" = $3"#, group),
        (None, Some(bot)) => (r#""botId" = $3 AND "groupId" IS NULL"#, bot),
        (None, None) => return Ok(Value::Array(Vec::new())),
    };
    let sql = format!(
        r#"SELECT "id", "title" FROM "pages" AS page
        WHERE {MINE} AND {chat} AND "chatPinnedAt" IS NOT NULL ORDER BY "chatPinnedAt" DESC, "id""#
    );
    let Actor { user_id, space_id } = &call.actor;
    let rows = call.db.rows(&sql, &[space_id, user_id, &id]).await?;
    let pins = rows.iter().map(|row| {
        let pin = [("id", text(row, 0)?), ("title", text(row, 1)?)];
        Ok(pin.into_iter().collect::<Object>())
    });
    Ok(pins.collect::<Result<Vec<_>, Error>>()?.into())
}

async fn pin(call: Call, input: Value) -> Result<Value, Error> {
    let (id, pinned) = (given(&input, "pageId"), input.at("pinned").is_truthy());
    let mut page = own(&call.db, &call, id).await?;
    if input.at("destination").as_str() == Some("chat") {
        return pin_in_chat(&call, page, id, pinned).await;
    }
    let Actor { user_id, space_id } = &call.actor;
    let tx = call.db.begin(Options::default()).await?;
    // The page before its pins, as `pins/pin` does, so pins of it at once wait for each other.
    let lock = r#"SELECT "id" FROM "pages" WHERE "id" = $1 FOR UPDATE"#;
    tx.rows(lock, &[&id]).await?;
    page = own(&tx, &call, id).await?;
    let mut changed = false;
    if !pinned {
        let sql = r#"DELETE FROM "sidebar_pins" WHERE "spaceId" = $1 AND "userId" = $2 AND "pageId" = $3"#;
        changed = tx.execute(sql, &[space_id, user_id, &id]).await? > 0;
    } else if !page.get("pinned").is_some_and(Value::is_truthy) {
        let position = next_position(&tx, space_id, user_id).await?;
        let sql = r#"INSERT INTO "sidebar_pins" ("id", "spaceId", "userId", "pageId", "position", "createdAt")
            VALUES ($1, $2, $3, $4, $5, $6)"#;
        let (pin, now) = (row_id::create()?, Timestamp::now());
        let params: [&dyn Param; 6] = [&pin, space_id, user_id, &id, &position, &now];
        tx.execute(sql, &params).await?;
        changed = true;
    }
    tx.commit().await?;
    if changed {
        let signals = &call.services.signals;
        signals.page_changed(id);
        signals.space_changed(space_id, "pins");
    }
    page.insert("pinned", pinned);
    Ok(page.into())
}

/// Pins the page at the top of the chat it was made in.
async fn pin_in_chat(call: &Call, page: Object, id: &str, pinned: bool) -> Result<Value, Error> {
    let has = |name| page.get(name).is_some_and(Value::is_truthy);
    if pinned && !has("botId") && !has("groupId") {
        return Err(ClientError::new(Kind::BadRequest, "This page has no chat").into());
    }
    if has("chatPinned") == pinned {
        return Ok(page.into());
    }
    let sql = format!(
        r#"UPDATE "pages" AS page SET "chatPinnedAt" = $4
        WHERE {MINE} AND page."id" = $3 RETURNING {SUMMARY}"#
    );
    let Actor { user_id, space_id } = &call.actor;
    let at = pinned.then(Timestamp::now);
    let row = call.db.first(&sql, &[space_id, user_id, &id, &at]).await?;
    let page = summary(&row.ok_or(Error::Missing)?)?;
    tell(call, [Some(user_id.clone())]);
    Ok(page.into())
}

/// Lets one device show the page on its own, with a token that is shown once.
async fn install(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "pageId");
    let Actor { user_id, space_id } = &call.actor;
    let token = format!("rkpa_{}", URL_SAFE_NO_PAD.encode(random::bytes::<32>()?));
    let db = call.services.db.system("install a page app");
    let tx = db.begin(Options::default()).await?;
    // One install of a person at a time. Other work may go on naming them meanwhile.
    let lock = r#"SELECT "id" FROM "user" WHERE "id" = $1 FOR NO KEY UPDATE"#;
    tx.rows(lock, &[user_id]).await?;
    // The page's version cannot change before the app is written.
    let sql = r#"SELECT "title", "icon", "iconColor", "currentVersion" FROM "pages"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 FOR NO KEY UPDATE"#;
    let page = tx.first(sql, &[&id, space_id, user_id]).await?;
    let page = page.ok_or(Error::Missing)?;
    let count = r#"SELECT count(*) FROM "page_apps" WHERE "userId" = $1"#;
    let count = tx.first(count, &[user_id]).await?;
    if count.map_or(Ok(0), |row| row.try_get(0))? >= APPS_MAX {
        let message = format!("You can install up to {APPS_MAX} page apps");
        let refused = ClientError::new(Kind::Conflict, message);
        return Err(refused.with_code("TOO_MANY_PAGE_APPS").into());
    }
    let sql = r#"SELECT "abilities" FROM "page_versions" WHERE "pageId" = $1 AND "version" = $2"#;
    let used = tx.first(sql, &[&id, &page.try_get::<_, i32>(3)?]).await?;
    let used: Option<Vec<String>> = used.map(|row| row.try_get(0)).transpose()?;
    let used = used.unwrap_or_default();
    let asked = input.at("abilities").as_array().unwrap_or_default();
    let approved = abilities(|ability| {
        let asked = asked.iter().any(|it| it.as_str() == Some(ability));
        asked && used.iter().any(|it| it == ability)
    });
    let (app, now) = (row_id::create()?, Timestamp::now());
    let sql = r#"INSERT INTO "page_apps"
            ("id", "pageId", "userId", "spaceId", "sessionId", "tokenHash", "abilities", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#;
    let hash = digest(&token);
    let params: [&dyn Param; 8] = [
        &app,
        &id,
        user_id,
        space_id,
        &call.session_id,
        &hash,
        &approved,
        &now,
    ];
    tx.execute(sql, &params).await?;
    let payload = Map::from_iter([("appId".to_owned(), app.as_str().into())]);
    let key = format!("page-app-unused:{app}");
    let at = Timestamp(now.0 + UNUSED_APP);
    jobs::enqueue(&tx, Job::new("page.app-unused", payload, &key, at)).await?;
    tx.commit().await?;
    let installed: Object = [
        ("appId", app.into()),
        ("token", token.into()),
        ("title", text(&page, 0)?),
        ("icon", text(&page, 1)?),
        ("iconColor", icon_color(&page, 2)?),
    ]
    .into_iter()
    .collect();
    Ok(installed.into())
}

async fn remove_app(call: Call, input: Value) -> Result<Value, Error> {
    let db = call.services.db.system("remove a page app");
    let sql = r#"DELETE FROM "page_apps" WHERE "id" = $1 AND "userId" = $2"#;
    db.execute(sql, &[&given(&input, "appId"), &call.actor.user_id])
        .await?;
    Ok(super::ok())
}

async fn routine_action(call: Call, input: Value) -> Result<Value, Error> {
    from_page::preview(&call, &input).await
}
