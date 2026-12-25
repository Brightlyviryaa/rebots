//! Lists of records. Mirrors `apps/api/src/routes/collections.ts` and
//! `packages/db/src/artifacts/collections.ts`.

pub mod records;
pub mod values;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_db::{Row, row_id};

use super::{icon_color, member, moment, text};
use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, Services, procedures};
use crate::stored::Column;

pub const PROCEDURES: [(&str, Handler); 10] = procedures![
    "collections/list" => list,
    "collections/get" => get,
    "collections/create" => create,
    "collections/update" => update,
    "collections/archive" => archive,
    "collections/records/list" => records::list,
    "collections/records/save" => records::save,
    "collections/records/archive" => records::archive,
    "collections/records/relations" => records::relations,
    "collections/records/activities" => records::activities,
];

/// The list every calendar is made of, which cannot be put away.
pub const CALENDAR: &str = "calendar";

const COLUMNS: &str = r#"collection."id", collection."spaceId", collection."name", collection."icon",
    collection."iconColor", collection."createdByBotId", collection."createdByUserId",
    collection."memberUserId", collection."kind", collection."fields", collection."views",
    collection."archivedAt", collection."createdAt", collection."updatedAt",
    (SELECT count(*) FROM "collection_records" AS record
        WHERE record."collectionId" = collection."id" AND record."archivedAt" IS NULL)"#;
/// Whether the member, `$2`, pinned it in the Space, `$1`.
const PINNED: &str = r#"EXISTS (SELECT 1 FROM "sidebar_pins" AS pin
    WHERE pin."spaceId" = $1 AND pin."userId" = $2 AND pin."collectionId" = collection."id")"#;
const VISIBLE: &str = r#"collection."spaceId" = $1
    AND (collection."memberUserId" IS NULL OR collection."memberUserId" = $2)"#;

const FIELDS: Column = Column {
    table: "collections",
    name: "fields",
    procedure: "collections/get",
    path: &["fields"],
};
const VIEWS: Column = Column {
    table: "collections",
    name: "views",
    procedure: "collections/get",
    path: &["views"],
};

fn json(row: &Row, index: usize) -> Result<Value, Error> {
    Ok(row.try_get::<_, serde_json::Value>(index)?.into())
}

/// The fields of the list `id`, or none when what is stored is no such list.
pub fn fields(services: &Services, id: &str, stored: &Value) -> Value {
    let read = FIELDS.read(services, id, stored);
    read.unwrap_or_else(|| Value::Array(Vec::new()))
}

fn shown(services: &Services, row: &Row, pinned: Option<bool>) -> Result<Value, Error> {
    let id: String = row.try_get(0)?;
    let fields = fields(services, &id, &json(row, 9)?);
    let views = VIEWS.read(services, &id, &json(row, 10)?);
    let mut shown: Object = [
        ("spaceId", text(row, 1)?),
        ("name", text(row, 2)?),
        ("icon", text(row, 3)?),
        ("iconColor", icon_color(row, 4)?),
        ("createdByBotId", text(row, 5)?),
        ("createdByUserId", text(row, 6)?),
        ("memberUserId", text(row, 7)?),
        ("kind", text(row, 8)?),
        ("fields", fields),
        ("views", views.unwrap_or_else(|| Value::Array(Vec::new()))),
        ("archivedAt", moment(row, 11)?),
        ("createdAt", moment(row, 12)?),
        ("updatedAt", moment(row, 13)?),
        ("recordCount", row.try_get::<_, i64>(14)?.into()),
        ("id", id.into()),
    ]
    .into_iter()
    .collect();
    if let Some(pinned) = pinned {
        shown.insert("pinned", pinned);
    }
    Ok(shown.into())
}

fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Collection not found").into()
}

fn id(input: &Value) -> &str {
    input.at("collectionId").as_str().unwrap_or_default()
}

pub struct Visible {
    pub name: String,
    kind: Option<String>,
    archived: bool,
    fields: Value,
    /// The one member it is for, or nothing when it is the Space's.
    pub member_id: Option<String>,
}

/// A list the member may open, put away or not.
async fn visible(call: &Call, id: &str) -> Result<Visible, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let sql = format!(
        r#"SELECT collection."kind", collection."archivedAt" IS NOT NULL, collection."fields",
            collection."name", collection."memberUserId"
        FROM "collections" AS collection WHERE {VISIBLE} AND collection."id" = $3"#
    );
    let row = call.db.first(&sql, &[space_id, user_id, &id]).await?;
    let row = row.ok_or_else(not_found)?;
    Ok(Visible {
        kind: row.try_get(0)?,
        archived: row.try_get(1)?,
        fields: json(&row, 2)?,
        name: row.try_get(3)?,
        member_id: row.try_get(4)?,
    })
}

impl Visible {
    /// Its fields, for the list `id`.
    pub fn known_fields(&self, services: &Services, id: &str) -> Vec<Value> {
        match fields(services, id, &self.fields) {
            Value::Array(fields) => fields,
            _ => Vec::new(),
        }
    }
}

/// A list the member may open and that is not put away.
pub async fn in_use(call: &Call, id: &str) -> Result<Visible, Error> {
    let found = visible(call, id).await?;
    if found.archived {
        return Err(ClientError::new(Kind::BadRequest, "Collection is archived").into());
    }
    Ok(found)
}

pub fn changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "collections");
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let Actor { user_id, space_id } = &call.actor;
    let current = if input.at("includeArchived").is_truthy() {
        ""
    } else {
        r#"AND collection."archivedAt" IS NULL"#
    };
    let sql = format!(
        r#"SELECT {COLUMNS}, {PINNED} FROM "collections" AS collection
        WHERE {VISIBLE} {current} ORDER BY collection."updatedAt" DESC"#
    );
    let rows = call.db.rows(&sql, &[space_id, user_id]).await?;
    let lists = rows
        .iter()
        .map(|row| shown(&call.services, row, Some(row.try_get(15)?)));
    Ok(lists.collect::<Result<Vec<_>, _>>()?.into())
}

async fn get(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let Actor { user_id, space_id } = &call.actor;
    let sql = format!(
        r#"SELECT {COLUMNS}, {PINNED} FROM "collections" AS collection
        WHERE {VISIBLE} AND collection."id" = $3"#
    );
    let params: [&dyn Param; 3] = [space_id, user_id, &id(&input)];
    let row = call.db.first(&sql, &params).await?.ok_or_else(not_found)?;
    shown(&call.services, &row, Some(row.try_get(15)?))
}

/// A table, a board for the first choice there is, and a list.
fn default_views(fields: &Value) -> Value {
    let view = |id: &str, name: &str| -> Object {
        [("id", id), ("name", name), ("type", id)]
            .into_iter()
            .collect()
    };
    let mut views = vec![view("table", "Table")];
    let mut fields = fields.as_array().unwrap_or_default().iter();
    if let Some(choice) = fields.find(|field| field.at("type").as_str() == Some("select")) {
        let mut board = view("board", "Board");
        board.insert("groupByFieldId", values::id_of(choice));
        views.push(board);
    }
    views.push(view("list", "List"));
    views.into()
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let Actor { user_id, space_id } = &call.actor;
    let given = |key| input.at(key).as_str();
    let fields = input.at("fields").clone();
    let views =
        Some(input.at("views")).filter(|views| views.as_array().is_some_and(|v| !v.is_empty()));
    let views = views.cloned().unwrap_or_else(|| default_views(&fields));
    let own = input.at("memberOnly").is_truthy().then_some(user_id);
    let now = Timestamp::now();
    let sql = format!(
        r#"INSERT INTO "collections" AS collection ("id", "spaceId", "name", "icon", "iconColor", "kind",
            "memberUserId", "createdByUserId", "fields", "views", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11) RETURNING {COLUMNS}"#
    );
    let params: [&dyn Param; 11] = [
        &row_id::create()?,
        space_id,
        &Name(given("name").unwrap_or_default()),
        &given("icon"),
        &given("iconColor"),
        &given("kind"),
        &own,
        user_id,
        &serde_json::Value::from(fields),
        &serde_json::Value::from(views),
        &now,
    ];
    let row = match call.db.first(&sql, &params).await {
        Err(error) if error.is_unique_violation() => {
            let message = "A collection with this kind already exists";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        row => row?.ok_or_else(not_found)?,
    };
    changed(&call);
    shown(&call.services, &row, Some(false))
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    in_use(&call, id(&input)).await?;
    let id = id(&input);
    let now = Timestamp::now();
    let name = input.at("name").as_str().map(Name);
    let (icon, color) = (input.at("icon").as_str(), input.at("iconColor").as_str());
    let json = |key| serde_json::Value::from(input.at(key).clone());
    let (fields, views) = (json("fields"), json("views"));
    let given: [(&str, &dyn Param); 5] = [
        ("name", &name),
        ("icon", &icon),
        ("iconColor", &color),
        ("fields", &fields),
        ("views", &views),
    ];
    let mut params: Vec<&dyn Param> = vec![&id, &now];
    let mut changes = Vec::new();
    for (column, value) in given {
        if !input.at(column).is_undefined() {
            params.push(value);
            changes.push(format!("\"{column}\" = ${}", params.len()));
        }
    }
    // Naming nothing to change leaves the list as it was.
    let touched = if changes.is_empty() {
        r#""updatedAt""#
    } else {
        "$2"
    };
    changes.push(format!(r#""updatedAt" = COALESCE({touched}, $2)"#));
    let changes = changes.join(", ");
    let sql = format!(
        r#"UPDATE "collections" AS collection SET {changes} WHERE collection."id" = $1 RETURNING {COLUMNS}"#
    );
    let row = call.db.first(&sql, &params).await?.ok_or_else(not_found)?;
    changed(&call);
    shown(&call.services, &row, None)
}

async fn archive(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let id = id(&input);
    let archived = match input.at("archived") {
        Value::Undefined => true,
        archived => archived.is_truthy(),
    };
    let found = visible(&call, id).await?;
    if archived && found.kind.as_deref() == Some(CALENDAR) {
        let message = "System calendar collection cannot be archived";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    let tx = call.db.begin(Options::default()).await?;
    let now = Timestamp::now();
    let sql = format!(
        r#"UPDATE "collections" AS collection SET "archivedAt" = $2, "updatedAt" = $3
        WHERE collection."id" = $1 RETURNING {COLUMNS}"#
    );
    let row = tx
        .first(&sql, &[&id, &archived.then_some(now), &now])
        .await?;
    let row = row.ok_or_else(not_found)?;
    if archived {
        let sql = r#"DELETE FROM "sidebar_pins" WHERE "spaceId" = $1 AND "collectionId" = $2"#;
        tx.execute(sql, &[&call.actor.space_id, &id]).await?;
    }
    tx.commit().await?;
    changed(&call);
    if archived {
        let signals = &call.services.signals;
        signals.space_changed(&call.actor.space_id, "pins");
    }
    shown(&call.services, &row, None)
}
