//! Pages and collections pinned to a member's sidebar. Mirrors `apps/api/src/routes/pins.ts` and
//! `content/sidebar-pins.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::Timestamp;
use rakazo_db::{Row, row_id};

use super::member;
use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "pins/list" => list,
    "pins/pin" => pin,
    "pins/unpin" => unpin,
    "pins/reorder" => reorder,
];

const POSITION_STEP: f64 = 1024.0;
const MAX_PINS: i64 = 200;
const ICON_COLORS: [&str; 10] = [
    "blue", "indigo", "purple", "pink", "red", "orange", "yellow", "green", "teal", "gray",
];

const PIN: &str = r#"SELECT pin."id", pin."pageId", pin."collectionId", pin."position", pin."createdAt",
        page."id", page."title", page."icon", page."iconColor", page."botId", page."groupId",
        collection."id", collection."name", collection."icon", collection."iconColor", collection."kind"
    FROM "sidebar_pins" AS pin
    LEFT JOIN "pages" AS page ON page."id" = pin."pageId"
    LEFT JOIN "collections" AS collection
        ON collection."id" = pin."collectionId" AND collection."archivedAt" IS NULL"#;
const MINE: &str = r#"WHERE pin."spaceId" = $1 AND pin."userId" = $2"#;
const IN_ORDER: &str = r#"ORDER BY pin."position", pin."createdAt""#;

/// A colour this release still knows.
fn icon_color(row: &Row, index: usize) -> Result<Value, Error> {
    let color: Option<String> = row.try_get(index)?;
    Ok(color
        .filter(|color| ICON_COLORS.contains(&color.as_str()))
        .into())
}

/// Nothing for a pin whose target is gone or archived.
fn shown(row: &Row) -> Result<Option<Value>, Error> {
    let text = |index| Ok::<_, Error>(Value::from(row.try_get::<_, Option<String>>(index)?));
    let mut pin: Object = [
        ("id", text(0)?),
        ("pageId", Value::Null),
        ("collectionId", Value::Null),
        ("position", row.try_get::<_, f64>(3)?.into()),
        ("createdAt", row.try_get::<_, Timestamp>(4)?.iso().into()),
        ("page", Value::Null),
        ("collection", Value::Null),
    ]
    .into_iter()
    .collect();
    if !text(5)?.is_nullish() {
        let page: Object = [
            ("id", text(5)?),
            ("title", text(6)?),
            ("icon", text(7)?),
            ("iconColor", icon_color(row, 8)?),
            ("botId", text(9)?),
            ("groupId", text(10)?),
        ]
        .into_iter()
        .collect();
        pin.insert("pageId", text(1)?);
        pin.insert("page", page);
    } else if !text(11)?.is_nullish() {
        let collection: Object = [
            ("id", text(11)?),
            ("name", text(12)?),
            ("icon", text(13)?),
            ("iconColor", icon_color(row, 14)?),
            ("kind", text(15)?),
        ]
        .into_iter()
        .collect();
        pin.insert("collectionId", text(2)?);
        pin.insert("collection", collection);
    } else {
        return Ok(None);
    }
    Ok(Some(pin.into()))
}

fn all_shown(rows: &[Row]) -> Result<Value, Error> {
    let pins = rows.iter().filter_map(|row| shown(row).transpose());
    Ok(pins.collect::<Result<Vec<_>, _>>()?.into())
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    member(&call).await?;
    let pages_only = if input.at("includeCollections").is_truthy() {
        ""
    } else {
        r#"AND pin."pageId" IS NOT NULL"#
    };
    let sql = format!("{PIN} {MINE} {pages_only} {IN_ORDER}");
    all_shown(&call.db.rows(&sql, &[space_id, user_id]).await?)
}

/// What a request pins or unpins.
struct Target<'a> {
    id: &'a str,
    /// The pin's column for it.
    column: &'static str,
    page: bool,
}

fn target(input: &Value) -> Result<Target<'_>, Error> {
    let named = |key| input.at(key).as_str().filter(|id| !id.is_empty());
    let found = match (named("pageId"), named("collectionId")) {
        (Some(id), _) => Target {
            id,
            column: r#""pageId""#,
            page: true,
        },
        (None, Some(id)) => Target {
            id,
            column: r#""collectionId""#,
            page: false,
        },
        (None, None) => {
            let message = "Provide either pageId or collectionId";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
    };
    Ok(found)
}

const LOCK_PAGE: &str =
    r#"SELECT "id" FROM "pages" WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 FOR UPDATE"#;
/// The lock makes concurrent pins of one collection wait, so the second finds the first's row.
const LOCK_COLLECTION: &str = r#"SELECT "id" FROM "collections"
    WHERE "id" = $1 AND "spaceId" = $2 AND "archivedAt" IS NULL
        AND ("memberUserId" IS NULL OR "memberUserId" = $3)
    FOR UPDATE"#;

fn changed(call: &Call, target: &Target<'_>) {
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "pins");
    if target.page {
        signals.page_changed(target.id);
    }
}

async fn pin(call: Call, input: Value) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let target = target(&input)?;
    member(&call).await?;
    let (lock, missing) = if target.page {
        (LOCK_PAGE, "Item not found")
    } else {
        (LOCK_COLLECTION, "Collection not found")
    };
    let tx = call.db.begin(Options::default()).await?;
    if tx
        .first(lock, &[&target.id, space_id, user_id])
        .await?
        .is_none()
    {
        return Err(ClientError::new(Kind::NotFound, missing).into());
    }
    let column = target.column;
    let find = format!(r#"{PIN} WHERE pin."userId" = $1 AND pin.{column} = $2"#);
    let mut row = tx.first(&find, &[user_id, &target.id]).await?;
    if row.is_none() {
        let sql = r#"SELECT count(*), max("position") FROM "sidebar_pins" WHERE "spaceId" = $1 AND "userId" = $2"#;
        let (count, last) = match tx.first(sql, &[space_id, user_id]).await? {
            Some(row) => (row.try_get(0)?, row.try_get::<_, Option<f64>>(1)?),
            None => (0, None),
        };
        if count >= MAX_PINS {
            let message = format!("At most {MAX_PINS} sidebar pins are allowed");
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        let sql = format!(
            r#"INSERT INTO "sidebar_pins" ("id", "spaceId", "userId", {column}, "position", "createdAt")
            VALUES ($1, $2, $3, $4, $5, $6)"#
        );
        let position = last.unwrap_or(0.0) + POSITION_STEP;
        tx.execute(
            &sql,
            &[
                &row_id::create()?,
                space_id,
                user_id,
                &target.id,
                &position,
                &Timestamp::now(),
            ],
        )
        .await?;
        row = tx.first(&find, &[user_id, &target.id]).await?;
    }
    tx.commit().await?;
    changed(&call, &target);
    let pin = row.as_ref().map(shown).transpose()?.flatten();
    pin.ok_or_else(|| {
        let kind = if target.page { "Page" } else { "Collection" };
        ClientError::new(Kind::NotFound, format!("{kind} not found")).into()
    })
}

async fn unpin(call: Call, input: Value) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let target = target(&input)?;
    member(&call).await?;
    let tx = call.db.begin(Options::default()).await?;
    if target.page {
        tx.rows(LOCK_PAGE, &[&target.id, space_id, user_id]).await?;
    }
    let sql = format!(
        r#"DELETE FROM "sidebar_pins" WHERE "spaceId" = $1 AND "userId" = $2 AND {} = $3"#,
        target.column
    );
    let removed = tx.execute(&sql, &[space_id, user_id, &target.id]).await?;
    tx.commit().await?;
    if removed > 0 {
        changed(&call, &target);
    }
    Ok(super::ok())
}

async fn reorder(call: Call, input: Value) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let invalid = |message| ClientError::new(Kind::BadRequest, message);
    member(&call).await?;
    let ids = input.at("pinIds").as_array().unwrap_or_default().iter();
    let ids: Vec<String> = ids.filter_map(|id| Some(id.as_str()?.to_owned())).collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != ids.len() {
        return Err(invalid("Duplicate pin id in order").into());
    }
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"UPDATE "sidebar_pins" AS pin SET "position" = listed.place * $4
        FROM unnest($3::text[]) WITH ORDINALITY AS listed("id", place)
        WHERE pin."id" = listed."id" AND pin."spaceId" = $1 AND pin."userId" = $2"#;
    let params: [&dyn rakazo_db::value::Param; 4] = [space_id, user_id, &ids, &POSITION_STEP];
    let moved = tx.execute(sql, &params).await?;
    if usize::try_from(moved).ok() != Some(ids.len()) {
        return Err(invalid("Pin not found in this Space").into());
    }
    let sql = format!("{PIN} {MINE} {IN_ORDER}");
    let rows = tx.rows(&sql, &[space_id, user_id]).await?;
    tx.commit().await?;
    let signals = &call.services.signals;
    signals.space_changed(space_id, "pins");
    // Page lists put pinned pages in sidebar order.
    signals.page_changed_for([user_id.clone()]);
    all_shown(&rows)
}
