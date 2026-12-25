//! Everything with a time: records, routines and meetings. Mirrors
//! `packages/db/src/artifacts/calendar.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_core::js::{compare, trim};
use rakazo_core::routines::{Routine, occurrences};
use rakazo_db::content::Write;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use rakazo_db::{Row, row_id};

use super::collections::records::{opened, sealed};
use super::collections::values::title;
use super::collections::{CALENDAR, changed, fields};
use super::{member, ok, space_owner, text};
use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, Services, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "calendar/range" => range,
    "calendar/createEntry" => create,
    "calendar/updateEntry" => update,
    "calendar/deleteEntry" => delete,
];

const STATUSES: [&str; 3] = ["planned", "done", "cancelled"];
/// How many records are read at once, and at most.
const BATCH: usize = 250;
const SCANNED: usize = 2_000;
/// How many entries records give, and how many routines do.
const LISTED: usize = 500;

struct Entry {
    starts: Timestamp,
    all_day: bool,
    title: String,
    status: Option<&'static str>,
    shown: Object,
}

impl Entry {
    fn new(
        id: String,
        source: &str,
        title: String,
        starts: Timestamp,
        ends: Option<Timestamp>,
    ) -> Self {
        let mut shown: Object = [
            ("id", Value::from(id)),
            ("source", source.into()),
            ("title", title.clone().into()),
            ("startsAt", starts.iso().into()),
            ("endsAt", ends.map(Timestamp::iso).into()),
        ]
        .into_iter()
        .collect();
        for off in ["allDay", "editable"] {
            shown.insert(off, false);
        }
        for none in [
            "status",
            "notes",
            "collectionId",
            "recordId",
            "routineId",
            "botId",
            "meetingSessionId",
        ] {
            shown.insert(none, Value::Null);
        }
        Self {
            starts,
            all_day: false,
            title,
            status: None,
            shown,
        }
    }

    fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.shown.insert(key, value);
        self
    }

    fn with_status(mut self, status: Option<&'static str>) -> Self {
        self.status = status;
        self.with("status", status)
    }
}

/// A record as `RECORD` selects it, on a list with these fields.
struct Record<'a> {
    collection: &'a str,
    fields: &'a Value,
    editable: bool,
}

const RECORD: &str =
    r#"record."id", record."values", record."startsAt", record."endsAt", record."allDay""#;

impl Record<'_> {
    async fn entry(&self, services: &Services, space: &str, row: &Row) -> Result<Entry, Error> {
        let id: String = row.try_get(0)?;
        let values = opened(services, &id, self.collection, space, row.try_get(1)?).await?;
        let status = values.at("status").as_str();
        let status = STATUSES.into_iter().find(|known| Some(*known) == status);
        let notes = values.at("notes").as_str();
        let notes = notes.filter(|notes| !trim(notes).is_empty());
        let title = title(self.fields.as_array().unwrap_or_default(), &values);
        let all_day = row.try_get(4)?;
        let key = format!("rec:{id}");
        let mut entry = Entry::new(key, "collection", title, row.try_get(2)?, row.try_get(3)?)
            .with_status(status)
            .with("allDay", all_day)
            .with("notes", notes)
            .with("editable", self.editable)
            .with("collectionId", self.collection)
            .with("recordId", id);
        entry.all_day = all_day;
        Ok(entry)
    }
}

/// The time that a calendar covers, and whether it shows what was called off.
struct Query {
    from: Timestamp,
    to: Timestamp,
    cancelled: bool,
}

impl Query {
    fn shows(&self, entry: &Entry) -> bool {
        self.cancelled || entry.status != Some("cancelled")
    }
}

async fn records(call: &Call, query: &Query) -> Result<Vec<Entry>, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let mut entries = Vec::new();
    let mut last: Option<(Timestamp, String)> = None;
    let mut scanned = 0;
    while entries.len() < LISTED && scanned < SCANNED {
        let batch = BATCH.min(SCANNED - scanned);
        let sql = format!(
            r#"SELECT {RECORD}, collection."id", collection."kind", collection."fields"
            FROM "collection_records" AS record
            JOIN "collections" AS collection ON collection."id" = record."collectionId"
            WHERE record."spaceId" = $1 AND record."archivedAt" IS NULL AND record."startsAt" < $4
                AND (record."endsAt" > $3 OR (record."endsAt" IS NULL AND record."startsAt" >= $3))
                AND collection."archivedAt" IS NULL
                AND (collection."memberUserId" IS NULL OR collection."memberUserId" = $2)
                AND ($5::timestamp IS NULL OR (record."startsAt", record."id") > ($5, $6))
            ORDER BY record."startsAt", record."id" LIMIT {batch}"#
        );
        let (at, id) = last.take().unzip();
        let params: [&dyn Param; 6] = [space_id, user_id, &query.from, &query.to, &at, &id];
        let rows = call.db.rows(&sql, &params).await?;
        scanned += rows.len();
        for row in &rows {
            let (collection, kind): (String, Option<String>) = (row.try_get(5)?, row.try_get(6)?);
            let stored: serde_json::Value = row.try_get(7)?;
            let record = Record {
                fields: &fields(&call.services, &collection, &stored.into()),
                collection: &collection,
                editable: kind.as_deref() == Some(CALENDAR),
            };
            let entry = record.entry(&call.services, space_id, row).await?;
            if query.shows(&entry) {
                entries.push(entry);
                if entries.len() >= LISTED {
                    break;
                }
            }
        }
        match rows.last() {
            Some(row) if rows.len() == batch => last = Some((row.try_get(2)?, row.try_get(0)?)),
            _ => break,
        }
    }
    Ok(entries)
}

/// The runs of the routines the member may see, of bots the member may see.
async fn routines(call: &Call, query: &Query) -> Result<Vec<Entry>, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let owner = space_owner(call).await?;
    let sql = r#"SELECT routine."id", routine."botId", routine."name", routine."crons", routine."timezone",
            routine."nextRunAt", routine."endsAt", routine."createdAt"
        FROM "routines" AS routine JOIN "bots" AS bot ON bot."id" = routine."botId"
        LEFT JOIN "threads" AS thread ON thread."id" = routine."threadId"
        WHERE routine."spaceId" = $1 AND routine."active" AND cardinality(routine."crons") > 0
            AND (routine."memberUserId" = $2 OR (routine."memberUserId" IS NULL
                AND (bot."conversationMode" = 'shared' OR routine."userId" = $2 OR thread."groupId" IS NOT NULL)))
            AND ($3 OR bot."access" = 'space' OR bot."userId" = $2 OR EXISTS (SELECT 1
                FROM "bot_members" AS member WHERE member."botId" = bot."id" AND member."userId" = $2))
        ORDER BY routine."id" LIMIT 200"#;
    let rows = call.db.rows(sql, &[space_id, user_id, &owner]).await?;
    let mut runs = Vec::new();
    for row in &rows {
        let moment = |index| row.try_get::<_, Option<Timestamp>>(index);
        let created: Timestamp = row.try_get(7)?;
        let routine = Routine {
            crons: row.try_get(3)?,
            timezone: row.try_get(4)?,
            next_run_at: moment(5)?.map(|at| at.0),
            ends_at: moment(6)?.map(|at| at.0),
            created_at: created.0,
        };
        let found = occurrences(&routine, query.from.0, query.to.0);
        runs.extend(found.into_iter().map(|at| (at, row)));
    }
    runs.sort_by_key(|(at, _)| *at);
    let entries = runs.into_iter().take(LISTED).map(|(at, row)| {
        let (id, at): (String, _) = (row.try_get(0)?, Timestamp(at));
        let key = format!("routine:{id}:{}", at.iso());
        let entry = Entry::new(key, "routine", row.try_get(2)?, at, None)
            .with("routineId", id)
            .with("botId", text(row, 1)?);
        Ok(entry)
    });
    entries.collect()
}

/// The member's own meetings, and those booked for which there is none yet.
async fn meetings(call: &Call, query: &Query) -> Result<Vec<Entry>, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let params: [&dyn Param; 4] = [space_id, user_id, &query.from, &query.to];
    let sql = r#"SELECT "id", "botId", "platform", "status", "scheduledFor", "closedAt"
        FROM "meeting_sessions" WHERE "spaceId" = $1 AND "userId" = $2
            AND "scheduledFor" >= $3 AND "scheduledFor" < $4 AND "status" NOT IN ('pending', 'reserved')
        ORDER BY "scheduledFor", "id" LIMIT 200"#;
    let mut entries = Vec::new();
    let mut met: Vec<String> = Vec::new();
    for row in call.db.rows(sql, &params).await? {
        let (id, platform): (String, String) = (row.try_get(0)?, row.try_get(2)?);
        let status = match row.try_get(3)? {
            "ended" | "closed" | "processing" | "ready" => "done",
            "failed" => "cancelled",
            _ => "planned",
        };
        let (key, title) = (format!("meeting:{id}"), format!("Meeting ({platform})"));
        let entry = Entry::new(key, "meeting", title, row.try_get(4)?, row.try_get(5)?)
            .with_status(Some(status))
            .with("botId", row.try_get::<_, String>(1)?)
            .with("meetingSessionId", id.as_str());
        if query.shows(&entry) {
            entries.push(entry);
            met.push(id);
        }
    }
    let sql = r#"SELECT booking."connectionId", booking."eventId", booking."sessionId", booking."startsAt"
        FROM "meeting_calendar_bookings" AS booking
        JOIN "meeting_calendar_connections" AS calendar ON calendar."id" = booking."connectionId"
        WHERE calendar."spaceId" = $1 AND calendar."userId" = $2
            AND booking."startsAt" >= $3 AND booking."startsAt" < $4
        ORDER BY booking."startsAt", booking."connectionId", booking."eventId" LIMIT 200"#;
    for row in call.db.rows(sql, &params).await? {
        let (calendar, event): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let session: String = row.try_get(2)?;
        if met.contains(&session) {
            continue;
        }
        let (key, title) = (format!("booking:{calendar}:{event}"), "Scheduled meeting");
        let entry = Entry::new(key, "meeting_booking", title.into(), row.try_get(3)?, None);
        entries.push(
            entry
                .with_status(Some("planned"))
                .with("meetingSessionId", session),
        );
    }
    Ok(entries)
}

fn given(input: &Value, key: &str) -> Option<Timestamp> {
    input.at(key).as_str().and_then(instant).map(Timestamp)
}

async fn range(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let start = || Timestamp(0);
    let query = Query {
        from: given(&input, "from").unwrap_or_else(start),
        to: given(&input, "to").unwrap_or_else(start),
        cancelled: input.at("includeCancelled").is_truthy(),
    };
    let mut entries = records(&call, &query).await?;
    entries.extend(routines(&call, &query).await?);
    entries.extend(meetings(&call, &query).await?);
    entries.sort_by(|one, two| {
        let starts = one.starts.0.cmp(&two.starts.0);
        let days = starts.then(two.all_day.cmp(&one.all_day));
        days.then_with(|| compare(&one.title, &two.title))
    });
    let entries = entries.into_iter().map(|entry| entry.shown);
    Ok(entries.collect::<Vec<_>>().into())
}

fn refused(message: &str) -> Error {
    ClientError::new(Kind::BadRequest, message).into()
}

fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Calendar entry not found").into()
}

const FIELDS: &str = r#"[{"id":"title","name":"Title","type":"text","primary":true,"required":true},
    {"id":"status","name":"Status","type":"select","options":[{"id":"planned","label":"Planned"},
        {"id":"done","label":"Done"},{"id":"cancelled","label":"Cancelled"}]},
    {"id":"notes","name":"Notes","type":"text"}]"#;
const VIEWS: &str = r#"[{"id":"calendar","name":"Calendar","type":"calendar"},
    {"id":"list","name":"List","type":"list"}]"#;

/// The Space's calendar, made or taken out of the archive when needed: its id and its fields.
async fn calendar(call: &Call) -> Result<(String, Value), Error> {
    let Actor { user_id, space_id } = &call.actor;
    let find = r#"SELECT "id", "fields", "archivedAt" IS NOT NULL FROM "collections"
        WHERE "spaceId" = $1 AND "kind" = $2 AND "memberUserId" IS NULL LIMIT 1"#;
    let now = Timestamp::now();
    let row = match call.db.first(find, &[space_id, &CALENDAR]).await? {
        Some(row) => {
            if row.try_get(2)? {
                let sql = r#"UPDATE "collections" SET "archivedAt" = NULL, "updatedAt" = $2 WHERE "id" = $1"#;
                let id: String = row.try_get(0)?;
                call.db.execute(sql, &[&id, &now]).await?;
            }
            Some(row)
        }
        None => {
            // Another first entry may win, and then this finds its calendar.
            let sql = format!(
                r#"INSERT INTO "collections" ("id", "spaceId", "name", "icon", "kind", "createdByUserId",
                    "fields", "views", "createdAt", "updatedAt")
                VALUES ($1, $2, 'Calendar', 'calendar', $3, $4, '{FIELDS}', '{VIEWS}', $5, $5)
                ON CONFLICT DO NOTHING"#
            );
            let id = row_id::create()?;
            let params: [&dyn Param; 5] = [&id, space_id, &CALENDAR, user_id, &now];
            call.db.execute(&sql, &params).await?;
            call.db.first(find, &[space_id, &CALENDAR]).await?
        }
    };
    let row = row.ok_or_else(not_found)?;
    let id: String = row.try_get(0)?;
    let stored: serde_json::Value = row.try_get(1)?;
    let fields = fields(&call.services, &id, &stored.into());
    Ok((id, fields))
}

fn in_order(starts: Timestamp, ends: Option<Timestamp>) -> Result<(), Error> {
    match ends {
        Some(ends) if ends < starts => Err(refused("End time must be after start time")),
        _ => Ok(()),
    }
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    member(&call).await?;
    let starts = given(&input, "startsAt").ok_or_else(not_found)?;
    let ends = given(&input, "endsAt");
    in_order(starts, ends)?;
    let (collection, fields) = calendar(&call).await?;
    let mut values = Object::new();
    values.insert("title", input.at("title").clone());
    values.insert("status", input.at("status").clone());
    if input.at("notes").is_truthy() {
        values.insert("notes", input.at("notes").clone());
    }
    let Actor { user_id, space_id } = &call.actor;
    let id = row_id::create()?;
    let write = Write::Create;
    let (values, tokens) =
        sealed(&call.services, &id, &collection, space_id, write, values).await?;
    let sql = format!(
        r#"INSERT INTO "collection_records" AS record ("id", "spaceId", "collectionId", "values",
            "searchTokens", "startsAt", "endsAt", "allDay", "createdByUserId", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, COALESCE($5, ARRAY[]::integer[]), $6, $7, $8, $9, $10, $10)
        RETURNING {RECORD}"#
    );
    let params: [&dyn Param; 10] = [
        &id,
        space_id,
        &collection,
        &values,
        &tokens,
        &starts,
        &ends,
        &input.at("allDay").is_truthy(),
        user_id,
        &Timestamp::now(),
    ];
    let row = call.db.first(&sql, &params).await?;
    let row = row.ok_or_else(not_found)?;
    changed(&call);
    let record = Record {
        collection: &collection,
        fields: &fields,
        editable: true,
    };
    let entry = record.entry(&call.services, space_id, &row).await?;
    Ok(entry.shown.into())
}

/// The record a request names, with its list's id and fields, when it is an entry of a calendar.
async fn named(
    call: &Call,
    input: &Value,
    refusal: &str,
) -> Result<(Row, String, serde_json::Value), Error> {
    member(call).await?;
    let Actor { user_id, space_id } = &call.actor;
    let id = input.at("recordId").as_str().unwrap_or_default();
    let sql = format!(
        r#"SELECT {RECORD}, collection."id", collection."kind", collection."fields"
        FROM "collection_records" AS record
        JOIN "collections" AS collection ON collection."id" = record."collectionId"
        WHERE record."id" = $3 AND record."spaceId" = $1 AND record."archivedAt" IS NULL
            AND collection."archivedAt" IS NULL
            AND (collection."memberUserId" IS NULL OR collection."memberUserId" = $2)"#
    );
    let row = call.db.first(&sql, &[space_id, user_id, &id]).await?;
    let row = row.ok_or_else(not_found)?;
    if row.try_get::<_, Option<&str>>(6)? != Some(CALENDAR) {
        return Err(refused(refusal));
    }
    let (collection, fields) = (row.try_get(5)?, row.try_get(7)?);
    Ok((row, collection, fields))
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    let refusal = "Only calendar entries can be edited from the calendar";
    let (held, collection, stored) = named(&call, &input, refusal).await?;
    let id: String = held.try_get(0)?;
    let starts = match given(&input, "startsAt") {
        Some(starts) => Some(starts),
        None => held.try_get(2)?,
    };
    let starts = starts.ok_or_else(|| refused("Calendar entry requires a start time"))?;
    let ends = match input.at("endsAt") {
        Value::Undefined => held.try_get(3)?,
        _ => given(&input, "endsAt"),
    };
    in_order(starts, ends)?;
    let space = &call.actor.space_id;
    let services = &call.services;
    let values = opened(services, &id, &collection, space, held.try_get(1)?).await?;
    let mut values = match values {
        Value::Object(values) => values,
        _ => Object::new(),
    };
    for key in ["title", "status", "notes"] {
        if !input.at(key).is_undefined() {
            values.insert(key, input.at(key).clone());
        }
    }
    let (values, tokens) = sealed(services, &id, &collection, space, Write::Update, values).await?;
    let all_day = match input.at("allDay") {
        Value::Bool(all_day) => Some(*all_day),
        _ => None,
    };
    let sql = format!(
        r#"UPDATE "collection_records" AS record SET "values" = $2,
            "searchTokens" = COALESCE($3, "searchTokens"), "startsAt" = $4, "endsAt" = $5,
            "allDay" = COALESCE($6, "allDay"), "updatedAt" = $7
        WHERE "id" = $1 RETURNING {RECORD}"#
    );
    let now = Timestamp::now();
    let params: [&dyn Param; 7] = [&id, &values, &tokens, &starts, &ends, &all_day, &now];
    let row = call.db.first(&sql, &params).await?;
    let row = row.ok_or_else(not_found)?;
    changed(&call);
    let record = Record {
        fields: &fields(services, &collection, &stored.into()),
        collection: &collection,
        editable: true,
    };
    Ok(record.entry(services, space, &row).await?.shown.into())
}

async fn delete(call: Call, input: Value) -> Result<Value, Error> {
    let refusal = "Only calendar entries can be deleted from the calendar";
    let (held, ..) = named(&call, &input, refusal).await?;
    let id: String = held.try_get(0)?;
    let sql =
        r#"UPDATE "collection_records" SET "archivedAt" = $2, "updatedAt" = $2 WHERE "id" = $1"#;
    call.db.execute(sql, &[&id, &Timestamp::now()]).await?;
    changed(&call);
    Ok(ok())
}
