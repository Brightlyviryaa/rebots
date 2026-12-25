//! Reading an organization's audit log. Mirrors the reading half of
//! `packages/db/src/account/audit-events.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::dates::instant;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use crate::auth::session::Actor;
use crate::organizations::{GUEST, Role, role};
use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};

/// Whose log a member may read, and whose events in it.
pub struct Access {
    pub organization_id: String,
    /// Nothing for owners and admins, who read everyone's. Another member reads only what they
    /// did themselves.
    actor_id: Option<String>,
}

/// What the actor may read of the log of the Space's organization. Guests read nothing.
pub async fn access(db: &impl Queries, actor: &Actor) -> Result<Option<Access>, Error> {
    let sql = r#"SELECT member."organizationId", member."role" FROM "member" AS member
        JOIN "spaces" AS space ON space."organizationId" = member."organizationId"
        WHERE space."id" = $1 AND member."userId" = $2 AND member."role" <> $3"#;
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &GUEST];
    let Some(row) = db.first(sql, &params).await? else {
        return Ok(None);
    };
    let everyone = role(row.try_get(1)?) != Role::Member;
    Ok(Some(Access {
        organization_id: row.try_get(0)?,
        actor_id: (!everyone).then(|| actor.user_id.clone()),
    }))
}

const TEXTS: [&str; 14] = [
    "id",
    "organizationId",
    "spaceId",
    "spaceName",
    "actorId",
    "actorLabel",
    "action",
    "targetType",
    "targetId",
    "targetLabel",
    "runId",
    "threadId",
    "ip",
    "userAgent",
];

/// One page of the events that match, newest first.
pub async fn page(
    services: &Services,
    db: &impl Queries,
    access: &Access,
    input: &Value,
) -> Result<Value, Error> {
    let asked = |name: &str| input.at(name).as_str().filter(|text| !text.is_empty());
    let moment = |name: &str| asked(name).and_then(instant).map(Timestamp);
    let actor = access.actor_id.as_deref().or(asked("actorId"));
    let shown = |events: Vec<Value>, next: Option<String>| -> Value {
        let page: Object = [("events", events.into()), ("nextCursor", Value::from(next))]
            .into_iter()
            .collect();
        page.into()
    };
    let mut after: (Option<Timestamp>, Option<String>) = (None, None);
    if let Some(cursor) = asked("cursor") {
        let sql = r#"SELECT "createdAt", "id" FROM "audit_events" WHERE "id" = $1 AND "organizationId" = $2"#;
        let Some(row) = db.first(sql, &[&cursor, &access.organization_id]).await? else {
            return Ok(shown(Vec::new(), None));
        };
        after = (row.try_get(0)?, row.try_get(1)?);
    }
    let limit = input.at("limit").as_number().unwrap_or(100.0);
    #[allow(clippy::cast_possible_truncation)]
    let limit = limit as i64;
    let sql = format!(
        r#"SELECT "{}", "createdAt", "actorType", "outcome", "metadata" FROM "audit_events"
        WHERE "organizationId" = $1
            AND ($2::text IS NULL OR "spaceId" = $2)
            AND ($3::text IS NULL OR "actorId" = $3)
            AND ($4::text IS NULL OR lower("actorLabel") = lower($4))
            AND ($5::text IS NULL OR "outcome" = $5)
            AND ($6::text IS NULL OR "action" = $6)
            AND ($7::timestamp IS NULL OR "createdAt" >= $7)
            AND ($8::timestamp IS NULL OR "createdAt" < $8)
            AND ($9::timestamp IS NULL OR "createdAt" < $9 OR ("createdAt" = $9 AND "id" < $10))
        ORDER BY "createdAt" DESC, "id" DESC LIMIT $11"#,
        TEXTS.join("\", \"")
    );
    let params: [&dyn Param; 11] = [
        &access.organization_id,
        &asked("spaceId"),
        &actor,
        &asked("actorLabel"),
        &asked("outcome"),
        &asked("action"),
        &moment("from"),
        &moment("to"),
        &after.0,
        &after.1,
        &(limit + 1),
    ];
    let mut rows = db.rows(&sql, &params).await?;
    let more = i64::try_from(rows.len()).is_ok_and(|found| found > limit);
    if more {
        rows.pop();
    }
    let events = rows.iter().map(|row| event(services, row));
    let events: Vec<Value> = events.collect::<Result<_, _>>()?;
    let last = events.last().filter(|_| more);
    let next = last.and_then(|event| event.at("id").as_str().map(str::to_owned));
    Ok(shown(events, next))
}

fn event(services: &Services, row: &Row) -> Result<Value, Error> {
    let mut event = Object::new();
    for (index, name) in TEXTS.into_iter().enumerate() {
        event.insert(name, row.try_get::<_, Option<String>>(index)?);
    }
    let at = TEXTS.len();
    event.insert("createdAt", row.try_get::<_, Timestamp>(at)?.iso());
    let procedure = services.contract.procedure("audit/events");
    let known = |name: &str, value: &Value, fallback: &str| {
        let part = procedure.as_ref();
        part.and_then(|procedure| procedure.part(&["events", name], value))
            .unwrap_or_else(|| fallback.into())
    };
    let kind: Value = row.try_get::<_, String>(at + 1)?.into();
    event.insert("actorType", known("actorType", &kind, "system"));
    let outcome: Value = row.try_get::<_, String>(at + 2)?.into();
    event.insert("outcome", known("outcome", &outcome, "success"));
    let metadata: serde_json::Value = row.try_get(at + 3)?;
    let id: &str = row.try_get(0)?;
    event.insert("metadata", known_metadata(services, id, metadata.into()));
    Ok(event.into())
}

/// What an event recorded, checked one value at a time: events are forwarded once and never again,
/// so one value in another shape must not blank the rest.
fn known_metadata(services: &Services, id: &str, stored: Value) -> Object {
    let column = StoredShape {
        table: "audit_events",
        name: "metadata",
        shape: "audit/value",
    };
    let stored = match stored {
        Value::Object(stored) => stored,
        Value::Null => return Object::new(),
        _ => {
            column.warn(services, id, MISMATCH, None);
            return Object::new();
        }
    };
    let all = stored.len();
    let known: Object = stored
        .into_iter()
        .filter(|(_, value)| column.read(services, value).is_some())
        .collect();
    if known.len() < all {
        let message = "Stored audit metadata holds values in another shape; reading the rest";
        column.warn(services, id, message, Some((all - known.len()).into()));
    }
    known
}
