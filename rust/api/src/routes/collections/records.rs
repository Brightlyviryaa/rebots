//! The records of a list. Their values are sealed where they are stored.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_core::js::{is_space, trim};
use rakazo_db::content::models::COLLECTION_RECORD;
use rakazo_db::content::search::Domain;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use rakazo_db::{Row, row_id};

use super::values::{id_of, parse_values, title};
use super::{changed, fields, id, in_use, json};
use crate::auth::session::Actor;
use crate::routes::{member, moment, text};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};
use crate::stored::Column;

const LISTED: usize = 200;
/// How many records a search reads at once, and at most.
const BATCH: usize = 200;
const SCANNED: usize = 2_000;
const ACTIVITIES: i64 = 100;
/// How many records a page reads at once.
const PAGE: usize = 500;
const KEY_KINDS: [&str; 5] = ["email", "phone", "domain", "handle", "source"];

const COLUMNS: &str = r#"record."id", record."collectionId", record."spaceId", record."values",
    record."startsAt", record."endsAt", record."allDay", record."createdByBotId",
    record."createdByUserId", record."archivedAt", record."createdAt", record."updatedAt",
    ARRAY(SELECT "kind" FROM "collection_record_keys" WHERE "recordId" = record."id" ORDER BY "kind", "value"),
    ARRAY(SELECT "value" FROM "collection_record_keys" WHERE "recordId" = record."id" ORDER BY "kind", "value")"#;

const VALUES: Column = Column {
    table: "collection_records",
    name: "values",
    procedure: "collections/records/list",
    path: &["values"],
};

/// What a record holds, or nothing in place of what no record can hold.
pub async fn opened(
    services: &Services,
    record: &str,
    collection: &str,
    space: &str,
    stored: serde_json::Value,
) -> Result<Value, Error> {
    let at = RowRef {
        id: record,
        owner: collection,
        space_id: Some(space),
    };
    let vault = services.db.vault();
    let values = vault.open_json(&COLLECTION_RECORD, &at, "values", stored);
    let values = VALUES.read(services, record, &values.await?.into());
    Ok(values.unwrap_or_else(|| Object::new().into()))
}

/// What to store for a record that holds these values, and what a search finds it by.
pub async fn sealed(
    services: &Services,
    record: &str,
    collection: &str,
    space: &str,
    write: Write,
    values: Object,
) -> Result<(Content, Option<Vec<i32>>), Error> {
    let at = RowRef {
        id: record,
        owner: collection,
        space_id: Some(space),
    };
    let given = [("values", Content::Json(Value::from(values).into()))];
    let vault = services.db.vault();
    let stored = vault.seal(&COLLECTION_RECORD, &at, write, &given).await?;
    let [(_, plain)] = given;
    let sealed = stored.values.into_iter().next().unwrap_or(plain);
    Ok((sealed, stored.search_tokens))
}

async fn shown(services: &Services, row: &Row) -> Result<Object, Error> {
    let (id, collection): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let space: String = row.try_get(2)?;
    let values = opened(services, &id, &collection, &space, row.try_get(3)?).await?;
    let kinds: Vec<String> = row.try_get(12)?;
    let keys = kinds.into_iter().zip(row.try_get::<_, Vec<String>>(13)?);
    let keys = keys.filter(|(kind, _)| KEY_KINDS.contains(&kind.as_str()));
    let keys = keys.map(|(kind, value)| [("kind", kind), ("value", value)].into_iter().collect());
    let shown = [
        ("id", id.into()),
        ("collectionId", collection.into()),
        ("spaceId", space.into()),
        ("values", values),
        ("startsAt", moment(row, 4)?),
        ("endsAt", moment(row, 5)?),
        ("allDay", row.try_get::<_, bool>(6)?.into()),
        ("keys", keys.collect::<Vec<Object>>().into()),
        ("createdByBotId", text(row, 7)?),
        ("createdByUserId", text(row, 8)?),
        ("archivedAt", moment(row, 9)?),
        ("createdAt", moment(row, 10)?),
        ("updatedAt", moment(row, 11)?),
    ];
    Ok(shown.into_iter().collect())
}

fn matches(record: &Object, query: &str) -> bool {
    let holds = |value: &Value| {
        let text = value.as_str();
        text.is_some_and(|text| text.to_lowercase().contains(query))
    };
    let values = record.get("values").and_then(Value::as_object);
    let mut values = values.into_iter().flat_map(Object::values);
    let keys = record.get("keys").and_then(Value::as_array);
    values.any(|value| {
        holds(value)
            || value
                .as_array()
                .is_some_and(|items| items.iter().any(holds))
    }) || keys
        .unwrap_or_default()
        .iter()
        .any(|key| holds(key.at("value")))
}

pub async fn list(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let collection = id(&input);
    in_use(&call, collection).await?;
    let services = &*call.services;
    let space = &call.actor.space_id;
    let limit = input.at("limit").as_number().unwrap_or(LISTED as f64) as usize;
    let current = if input.at("includeArchived").is_truthy() {
        ""
    } else {
        r#"AND record."archivedAt" IS NULL"#
    };
    let select = format!(
        r#"SELECT {COLUMNS} FROM "collection_records" AS record
        WHERE record."spaceId" = $1 AND record."collectionId" = $2 {current}"#
    );
    let order = r#"ORDER BY record."updatedAt" DESC, record."id" DESC LIMIT"#;
    let query = trim(input.at("query").as_str().unwrap_or_default());
    let mut found = Vec::new();
    if query.is_empty() {
        let sql = format!("{select} {order} {limit}");
        for row in call.db.rows(&sql, &[space, &collection]).await? {
            found.push(shown(services, &row).await?);
        }
        return Ok(found.into());
    }
    let vault = services.db.vault();
    let tokens = vault.search_tokens(space, query, Domain::Prefix).await?;
    let tokens: Vec<_> = tokens.iter().filter(|list| !list.is_empty()).collect();
    let part = format!("%{query}%");
    let mut params: Vec<&dyn Param> = vec![space, &collection];
    let mut possible = String::new();
    if !tokens.is_empty() {
        params.push(&part);
        possible = r#"AND (EXISTS (SELECT 1 FROM "collection_record_keys" AS key
            WHERE key."recordId" = record."id" AND key."value" ILIKE $3)"#
            .to_owned();
        for list in &tokens {
            params.push(*list);
            possible += &format!(r#" OR record."searchTokens" @> ${}"#, params.len());
        }
        possible += ")";
    }
    let query = query.to_lowercase();
    let mut last: Option<String> = None;
    let mut scanned = 0;
    while found.len() < limit && scanned < SCANNED {
        let batch = BATCH.min(SCANNED - scanned);
        let mut params = params.clone();
        let after = match &last {
            Some(last) => {
                params.push(last);
                let at = params.len();
                format!(
                    r#"AND (record."updatedAt", record."id") <
                    (SELECT "updatedAt", "id" FROM "collection_records" WHERE "id" = ${at})"#
                )
            }
            None => String::new(),
        };
        let sql = format!("{select} {possible} {after} {order} {batch}");
        let rows = call.db.rows(&sql, &params).await?;
        scanned += rows.len();
        for row in &rows {
            let record = shown(services, row).await?;
            if matches(&record, &query) {
                found.push(record);
                if found.len() >= limit {
                    break;
                }
            }
        }
        match rows.last() {
            Some(row) if rows.len() == batch => last = Some(row.try_get(0)?),
            _ => break,
        }
    }
    Ok(found.into())
}

/// A key as it is compared: how an address, a number or a name is written does not matter.
fn normal(kind: &str, value: &str) -> String {
    let value = trim(value);
    let lower = || value.to_lowercase();
    match kind {
        "email" => lower(),
        "domain" => {
            let lower = lower();
            let bare = lower
                .strip_prefix("https://")
                .or_else(|| lower.strip_prefix("http://"))
                .unwrap_or(&lower);
            let bare = bare.strip_prefix("www.").unwrap_or(bare);
            bare.split('/').next().unwrap_or_default().to_owned()
        }
        "handle" => lower().trim_start_matches('@').to_owned(),
        "phone" => value.replace(
            |mark: char| is_space(mark) || matches!(mark, '(' | ')' | '.' | '-'),
            "",
        ),
        _ => value.to_owned(),
    }
}

/// Kinds and values, each pair once.
#[derive(Default)]
struct Keys {
    kinds: Vec<String>,
    values: Vec<String>,
}

fn given_keys(input: &Value) -> Result<Keys, Error> {
    let mut keys = Keys::default();
    let mut seen = HashSet::new();
    for key in input.at("keys").as_array().unwrap_or_default() {
        let kind = key.at("kind").as_str().unwrap_or_default();
        let value = normal(kind, key.at("value").as_str().unwrap_or_default());
        if value.is_empty() {
            let message = format!("Invalid {kind} key value");
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        if seen.insert((kind.to_owned(), value.clone())) {
            keys.kinds.push(kind.to_owned());
            keys.values.push(value);
        }
    }
    Ok(keys)
}

/// A moment the caller gave: a new one, none, or nothing about it.
fn given_moment(input: &Value, key: &str, existing: Option<Timestamp>) -> Option<Timestamp> {
    match input.at(key) {
        Value::Undefined => existing,
        at => at.as_str().and_then(instant).map(Timestamp),
    }
}

/// Who adds a record through a page, under the id a repeated request gives it again.
pub struct Author<'a> {
    pub user_id: &'a str,
    pub record: Option<&'a str>,
}

/// One write of a record.
struct Saving<'a> {
    call: &'a Call,
    author: &'a Author<'a>,
    tx: &'a Transaction,
    collection: &'a str,
    fields: &'a [Value],
    input: &'a Value,
}

impl Saving<'_> {
    fn space(&self) -> &String {
        &self.call.actor.space_id
    }

    fn times(
        &self,
        starts: Option<Timestamp>,
        ends: Option<Timestamp>,
    ) -> Result<[Option<Timestamp>; 2], Error> {
        let starts = given_moment(self.input, "startsAt", starts);
        let ends = given_moment(self.input, "endsAt", ends);
        if starts.zip(ends).is_some_and(|(starts, ends)| ends < starts) {
            let message = "End date must not precede start date";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        Ok([starts, ends])
    }

    /// The record one of these keys belongs to.
    async fn found_by(&self, keys: &Keys) -> Result<Option<String>, Error> {
        if keys.kinds.is_empty() {
            return Ok(None);
        }
        let sql = r#"SELECT "recordId" FROM "collection_record_keys"
            WHERE "spaceId" = $1 AND "collectionId" = $2
                AND ("kind", "value") IN (SELECT * FROM unnest($3::text[], $4::text[])) LIMIT 1"#;
        let params: [&dyn Param; 4] = [self.space(), &self.collection, &keys.kinds, &keys.values];
        let row = self.tx.first(sql, &params).await?;
        Ok(row.map(|row| row.try_get(0)).transpose()?)
    }

    async fn change(&self, record: &str, values: Object, by_key: bool) -> Result<(), Error> {
        let sql = r#"SELECT "values", "startsAt", "endsAt" FROM "collection_records"
            WHERE "id" = $1 AND "spaceId" = $2 AND "collectionId" = $3 FOR UPDATE"#;
        let params: [&dyn Param; 3] = [&record, self.space(), &self.collection];
        let row = self.tx.first(sql, &params).await?;
        let row = row.ok_or_else(|| ClientError::new(Kind::NotFound, "Record not found"))?;
        let [starts, ends] = self.times(row.try_get(1)?, row.try_get(2)?)?;
        let services = &self.call.services;
        let held = opened(
            services,
            record,
            self.collection,
            self.space(),
            row.try_get(0)?,
        );
        let mut merged = match held.await? {
            Value::Object(held) => held,
            _ => Object::new(),
        };
        for (id, value) in values {
            merged.insert(id, value);
        }
        let of = self.collection;
        let (values, tokens) =
            sealed(services, record, of, self.space(), Write::Update, merged).await?;
        let all_day = match self.input.at("allDay") {
            Value::Bool(all_day) => Some(*all_day),
            _ => None,
        };
        let back = by_key || self.input.at("unarchive").is_truthy();
        let sql = r#"UPDATE "collection_records" SET "values" = $2,
                "searchTokens" = COALESCE($3, "searchTokens"), "startsAt" = $4, "endsAt" = $5,
                "allDay" = COALESCE($6, "allDay"),
                "archivedAt" = CASE WHEN $7 THEN NULL ELSE "archivedAt" END, "updatedAt" = $8
            WHERE "id" = $1"#;
        let params: [&dyn Param; 8] = [
            &record,
            &values,
            &tokens,
            &starts,
            &ends,
            &all_day,
            &back,
            &Timestamp::now(),
        ];
        self.tx.execute(sql, &params).await?;
        Ok(())
    }

    async fn add(&self) -> Result<String, Error> {
        let parsed = parse_values(self.fields, self.input.at("values"), true)?;
        let [starts, ends] = self.times(None, None)?;
        let record = match self.author.record {
            Some(record) => record.to_owned(),
            None => row_id::create()?,
        };
        let (services, of) = (&self.call.services, self.collection);
        let (values, tokens) = sealed(
            services,
            &record,
            of,
            self.space(),
            Write::Create,
            parsed.values,
        )
        .await?;
        let sql = r#"INSERT INTO "collection_records" ("id", "spaceId", "collectionId", "values",
                "searchTokens", "startsAt", "endsAt", "allDay", "createdByUserId", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, $4, COALESCE($5, ARRAY[]::integer[]), $6, $7, $8, $9, $10, $10)"#;
        let params: [&dyn Param; 10] = [
            &record,
            self.space(),
            &self.collection,
            &values,
            &tokens,
            &starts,
            &ends,
            &self.input.at("allDay").is_truthy(),
            &self.author.user_id,
            &Timestamp::now(),
        ];
        self.tx.execute(sql, &params).await?;
        Ok(record)
    }

    /// Naming the record replaces its keys; finding it by one adds to them.
    async fn keep_keys(&self, record: &str, keys: &Keys, by_key: bool) -> Result<(), Error> {
        if !self.input.at("recordId").is_undefined() {
            let sql =
                r#"DELETE FROM "collection_record_keys" WHERE "spaceId" = $1 AND "recordId" = $2"#;
            self.tx.execute(sql, &[self.space(), &record]).await?;
        }
        let known = if by_key {
            r#"WHERE NOT EXISTS (SELECT 1 FROM "collection_record_keys" AS known
                WHERE known."spaceId" = $2 AND known."recordId" = $4
                    AND known."kind" = key."kind" AND known."value" = key."value")"#
        } else {
            ""
        };
        let ids = keys.kinds.iter().map(|_| row_id::create());
        let ids = ids.collect::<Result<Vec<_>, _>>()?;
        let sql = format!(
            r#"INSERT INTO "collection_record_keys" ("id", "spaceId", "collectionId", "recordId", "kind", "value")
            SELECT key."id", $2, $3, $4, key."kind", key."value"
            FROM unnest($1::text[], $5::text[], $6::text[]) AS key("id", "kind", "value") {known}"#
        );
        let params: [&dyn Param; 6] = [
            &ids,
            self.space(),
            &self.collection,
            &record,
            &keys.kinds,
            &keys.values,
        ];
        match self.tx.execute(&sql, &params).await {
            Err(error) if error.is_unique_violation() => {
                let message = "Another record already uses one of these keys";
                Err(ClientError::new(Kind::Conflict, message).into())
            }
            done => Ok(done.map(|_| ())?),
        }
    }

    /// Links the record to others the member may open, in place of what this field linked.
    async fn link(&self, record: &str, field: &str, targets: &Value) -> Result<(), Error> {
        let relation =
            |known: &&Value| id_of(known) == field && known.at("type").as_str() == Some("relation");
        let Some(known) = self.fields.iter().rev().find(relation) else {
            let message = format!("Unknown relation field \"{field}\"");
            return Err(ClientError::new(Kind::BadRequest, message).into());
        };
        let mut wanted: Vec<String> = Vec::new();
        for target in targets.as_array().unwrap_or_default() {
            let target = target.as_str().unwrap_or_default();
            if target != record && !wanted.iter().any(|known| known == target) {
                wanted.push(target.to_owned());
            }
        }
        if !wanted.is_empty() {
            let of = known.at("targetCollectionId").as_str();
            let of = of.filter(|of| !of.is_empty());
            let sql = r#"SELECT record."id" FROM "collection_records" AS record
                JOIN "collections" AS collection ON collection."id" = record."collectionId"
                WHERE record."id" = ANY($3) AND record."spaceId" = $1 AND record."archivedAt" IS NULL
                    AND ($4::text IS NULL OR record."collectionId" = $4)
                    AND collection."spaceId" = $1 AND collection."archivedAt" IS NULL
                    AND (collection."memberUserId" IS NULL OR collection."memberUserId" = $2)"#;
            let Actor { user_id, space_id } = &self.call.actor;
            let linked = self
                .tx
                .rows(sql, &[space_id, user_id, &wanted, &of])
                .await?;
            if linked.len() != wanted.len() {
                let name = known.at("name").as_str().unwrap_or_default();
                let message = format!("One or more linked records for \"{name}\" are invalid");
                return Err(ClientError::new(Kind::BadRequest, message).into());
            }
        }
        let sql = r#"DELETE FROM "collection_record_relations"
            WHERE "spaceId" = $1 AND "fromRecordId" = $2 AND "fieldId" = $3"#;
        let params: [&dyn Param; 3] = [self.space(), &record, &field];
        self.tx.execute(sql, &params).await?;
        let sql = r#"INSERT INTO "collection_record_relations" ("spaceId", "fromRecordId", "fieldId", "toRecordId")
            SELECT $1, $2, $3, target FROM unnest($4::text[]) AS target ON CONFLICT DO NOTHING"#;
        let params: [&dyn Param; 4] = [self.space(), &record, &field, &wanted];
        self.tx.execute(sql, &params).await?;
        Ok(())
    }
}

pub async fn save(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let author = Author {
        user_id: &call.actor.user_id,
        record: None,
    };
    save_as(&call, &author, &input).await
}

/// Adds a record, or changes the one named or found by a key.
pub async fn save_as(call: &Call, author: &Author<'_>, input: &Value) -> Result<Value, Error> {
    let collection = id(input);
    let found = in_use(call, collection).await?;
    let fields = found.known_fields(&call.services, collection);
    let fields = fields.as_slice();
    let parsed = parse_values(fields, input.at("values"), false)?;
    let mut relations = parsed.relations;
    let more = input.at("relations").as_object();
    for (field, targets) in more.into_iter().flat_map(Object::iter) {
        relations.insert(field, targets.clone());
    }
    let keys = given_keys(input)?;
    call.services
        .db
        .vault()
        .load_keys(&call.actor.space_id)
        .await;
    let tx = call.db.begin(Options::default()).await?;
    let saving = Saving {
        call,
        author,
        tx: &tx,
        collection,
        fields,
        input,
    };
    let named = input.at("recordId").as_str().map(str::to_owned);
    let keyed = match named {
        Some(_) => None,
        None => saving.found_by(&keys).await?,
    };
    let by_key = keyed.is_some();
    let record = match named.or(keyed) {
        Some(record) => {
            saving.change(&record, parsed.values, by_key).await?;
            record
        }
        None => saving.add().await?,
    };
    if !input.at("keys").is_undefined() {
        saving.keep_keys(&record, &keys, by_key).await?;
    }
    for (field, targets) in relations.iter() {
        saving.link(&record, field, targets).await?;
    }
    let saved = read(&tx, &record).await?;
    let saved = shown(&call.services, &saved).await?;
    tx.commit().await?;
    changed(call);
    Ok(saved.into())
}

fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Record not found").into()
}

async fn read(db: &impl Queries, record: &str) -> Result<Row, Error> {
    let sql =
        format!(r#"SELECT {COLUMNS} FROM "collection_records" AS record WHERE record."id" = $1"#);
    db.first(&sql, &[&record]).await?.ok_or_else(not_found)
}

/// The record a request names, once the member may open its list.
async fn named(call: &Call, input: &Value) -> Result<String, Error> {
    let (collection, record) = (id(input), input.at("recordId").as_str());
    let record = record.unwrap_or_default();
    in_use(call, collection).await?;
    let sql = r#"SELECT 1 FROM "collection_records"
        WHERE "id" = $1 AND "spaceId" = $2 AND "collectionId" = $3"#;
    let params: [&dyn Param; 3] = [&record, &call.actor.space_id, &collection];
    match call.db.first(sql, &params).await? {
        Some(_) => Ok(record.to_owned()),
        None => Err(not_found()),
    }
}

pub async fn archive(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    archive_in(&call, &input).await
}

/// Puts the record away, or takes it back out.
pub async fn archive_in(call: &Call, input: &Value) -> Result<Value, Error> {
    let record = named(call, input).await?;
    let now = Timestamp::now();
    let archived = input.at("archived").is_truthy().then_some(now);
    let sql = format!(
        r#"UPDATE "collection_records" AS record SET "archivedAt" = $2, "updatedAt" = $3
        WHERE record."id" = $1 RETURNING {COLUMNS}"#
    );
    let row = call.db.first(&sql, &[&record, &archived, &now]).await?;
    changed(call);
    let row = row.ok_or_else(not_found)?;
    Ok(shown(&call.services, &row).await?.into())
}

/// The records this one links to and those that link to it, where the member may open them.
pub async fn relations(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let record = named(&call, &input).await?;
    let Actor { user_id, space_id } = &call.actor;
    let services = &*call.services;
    let mut links: Vec<Object> = Vec::new();
    for (direction, own, other) in [
        ("outgoing", "fromRecordId", "toRecordId"),
        ("incoming", "toRecordId", "fromRecordId"),
    ] {
        let sql = format!(
            r#"SELECT relation."fieldId", record."id", record."values",
                collection."id", collection."name", collection."fields"
            FROM "collection_record_relations" AS relation
            JOIN "collection_records" AS record ON record."id" = relation."{other}"
            JOIN "collections" AS collection ON collection."id" = record."collectionId"
            WHERE relation."spaceId" = $1 AND relation."{own}" = $3
                AND record."archivedAt" IS NULL AND collection."archivedAt" IS NULL
                AND (collection."memberUserId" IS NULL OR collection."memberUserId" = $2)
            ORDER BY relation."fieldId", relation."{other}""#
        );
        for row in call.db.rows(&sql, &[space_id, user_id, &record]).await? {
            let (other, collection): (String, String) = (row.try_get(1)?, row.try_get(3)?);
            let fields = fields(services, &collection, &json(&row, 5)?);
            let values = opened(services, &other, &collection, space_id, row.try_get(2)?).await?;
            let title = title(fields.as_array().unwrap_or_default(), &values);
            let link = [
                ("fieldId", text(&row, 0)?),
                ("direction", direction.into()),
                ("recordId", other.into()),
                ("collectionId", collection.into()),
                ("collectionName", text(&row, 4)?),
                ("title", title.into()),
            ];
            links.push(link.into_iter().collect());
        }
    }
    Ok(links.into())
}

pub async fn activities(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let record = named(&call, &input).await?;
    let sql = r#"SELECT "id", "recordId", "kind", "sourceId", "occurredAt", "createdAt"
        FROM "collection_record_activities"
        WHERE "spaceId" = $1 AND "recordId" = $3 AND ("memberUserId" IS NULL OR "memberUserId" = $2)
        ORDER BY "occurredAt" DESC, "id" LIMIT $4"#;
    let Actor { user_id, space_id } = &call.actor;
    let params: [&dyn Param; 4] = [space_id, user_id, &record, &ACTIVITIES];
    let rows = call.db.rows(sql, &params).await?;
    let shown = rows.iter().map(|row| {
        let shown = [
            ("id", text(row, 0)?),
            ("recordId", text(row, 1)?),
            ("kind", text(row, 2)?),
            ("sourceId", text(row, 3)?),
            ("occurredAt", moment(row, 4)?),
            ("createdAt", moment(row, 5)?),
        ];
        Ok(shown.into_iter().collect::<Object>())
    });
    Ok(shown.collect::<Result<Vec<_>, Error>>()?.into())
}

/// What a page reads of a list's records: a batch of them after `cursor`, newest first, or only
/// `one`, with the ids of what they link to among their values.
pub async fn shown_in_page(
    call: &Call,
    collection: &str,
    one: Option<&str>,
    cursor: Option<&str>,
) -> Result<(Vec<Object>, Option<String>), Error> {
    let after = cursor.map(after).transpose()?;
    let (before, before_id) = after.unzip();
    let space = &call.actor.space_id;
    let limit = i64::try_from(PAGE + 1).unwrap_or(i64::MAX);
    let sql = r#"SELECT record."id", record."values", record."createdAt", record."updatedAt",
            linked."fields", linked."records"
        FROM "collection_records" AS record LEFT JOIN LATERAL (
            SELECT array_agg(relation."fieldId" ORDER BY relation."fieldId", relation."toRecordId") AS "fields",
                array_agg(relation."toRecordId" ORDER BY relation."fieldId", relation."toRecordId") AS "records"
            FROM "collection_record_relations" AS relation
            JOIN "collection_records" AS target ON target."id" = relation."toRecordId"
            WHERE relation."fromRecordId" = record."id" AND target."archivedAt" IS NULL
        ) AS linked ON true
        WHERE record."spaceId" = $1 AND record."collectionId" = $2 AND record."archivedAt" IS NULL
            AND ($3::text IS NULL OR record."id" = $3)
            AND ($4::timestamp IS NULL OR record."createdAt" < $4
                OR record."createdAt" = $4 AND record."id" < $5)
        ORDER BY record."createdAt" DESC, record."id" DESC LIMIT $6"#;
    let params: [&dyn Param; 6] = [space, &collection, &one, &before, &before_id, &limit];
    let rows = call.db.rows(sql, &params).await?;
    let mut records = Vec::with_capacity(rows.len().min(PAGE));
    let mut last = None;
    for row in rows.iter().take(PAGE) {
        let (id, created): (String, Timestamp) = (row.try_get(0)?, row.try_get(2)?);
        let values = opened(&call.services, &id, collection, space, row.try_get(1)?).await?;
        let mut values = match values {
            Value::Object(values) => values,
            _ => Object::new(),
        };
        let fields: Option<Vec<String>> = row.try_get(4)?;
        let targets: Option<Vec<String>> = row.try_get(5)?;
        let links = fields.unwrap_or_default().into_iter();
        for (field, target) in links.zip(targets.unwrap_or_default()) {
            match values.get_mut(&field) {
                Some(Value::Array(linked)) => linked.push(target.into()),
                _ => values.insert(field, vec![target]),
            }
        }
        last = Some(format!("{}_{id}", created.iso()));
        let record = [
            ("id", id.into()),
            ("values", values.into()),
            ("createdAt", created.iso().into()),
            ("updatedAt", moment(row, 3)?),
        ];
        records.push(record.into_iter().collect());
    }
    Ok((records, last.filter(|_| rows.len() > PAGE)))
}

/// The moment and the record a batch stopped at.
fn after(cursor: &str) -> Result<(Timestamp, String), Error> {
    let split = cursor.split_once('_');
    let read = split.and_then(|(at, id)| Some((Timestamp(instant(at)?), id.to_owned())));
    read.ok_or_else(|| ClientError::new(Kind::BadRequest, "Invalid list cursor").into())
}
