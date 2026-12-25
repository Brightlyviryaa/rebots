//! What a paired phone may do and is asked to do. It proves itself with its credential, under the
//! sign-in that paired it. Mirrors `apps/api/src/routes/devices.ts` and
//! `packages/adapters/src/devices`.

mod prompt;

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::Timestamp;
use sha2::{Digest, Sha256};

use super::moment;
use crate::auth::audit::{self, Event};
use crate::jobs;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, Services, procedures};
use crate::stored::StoredShape;

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "devices/phone" => phone,
    "devices/grant" => grant,
    "devices/claim" => claim,
    "devices/result" => result,
];

/// Something phones can be asked to do. The contract names its input and its result.
struct Action {
    id: &'static str,
    version: i32,
    platforms: &'static [&'static str],
}

const ACTIONS: [Action; 1] = [Action {
    id: "app_usage.today",
    version: 1,
    platforms: &["android"],
}];

fn action(id: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|action| action.id == id)
}

/// The phone is still paired under the sign-in that authenticated it. `$1` is the phone and `$2`
/// that sign-in.
const LIVE: &str =
    r#"device."revokedAt" IS NULL AND device."kind" = 'mobile' AND device."sessionId" = $2"#;

struct Phone {
    id: String,
    platform: String,
}

/// The phone a credential names, when it is still paired under the sign-in making the call. A
/// credential from another sign-in, even the same person's, proves nothing.
async fn paired(call: &Call, input: &Value) -> Result<Option<Phone>, Error> {
    let token = input.at("deviceToken").as_str().unwrap_or_default();
    let system = call.services.db.system("authenticate a paired phone");
    let sql = r#"SELECT "id", "platform" FROM "user_devices" WHERE "tokenHash" = $1 AND "kind" = 'mobile'
        AND "revokedAt" IS NULL AND "userId" = $2 AND "sessionId" = $3"#;
    let hash = hex::encode(Sha256::digest(token));
    let found = system
        .first(sql, &[&hash, &call.actor.user_id, &call.session_id])
        .await?;
    let read = |row: Row| -> Result<Phone, Error> {
        Ok(Phone {
            id: row.try_get(0)?,
            platform: row.try_get(1)?,
        })
    };
    found.map(read).transpose()
}

async fn state(call: &Call, phone: Option<&Phone>) -> Result<Value, Error> {
    let mut grants: Vec<&str> = Vec::new();
    if let Some(phone) = phone {
        let system = call.services.db.system("read a paired phone's grants");
        let sql = r#"SELECT "action" FROM "device_grants" WHERE "deviceId" = $1"#;
        for row in system.rows(sql, &[&phone.id]).await? {
            grants.extend(action(row.try_get::<_, &str>(0)?).map(|known| known.id));
        }
    }
    let state = [
        ("paired", Value::from(phone.is_some())),
        ("grants", grants.into()),
    ];
    Ok(state.into_iter().collect::<Object>().into())
}

async fn phone(call: Call, input: Value) -> Result<Value, Error> {
    let phone = paired(&call, &input).await?;
    state(&call, phone.as_ref()).await
}

/// Granting needs the action to run on this phone's platform. The permission the system asks for
/// is the phone's own.
async fn grant(call: Call, input: Value) -> Result<Value, Error> {
    let phone = paired(&call, &input).await?;
    let wanted = action(input.at("action").as_str().unwrap_or_default());
    let (Some(phone), Some(wanted)) = (phone, wanted) else {
        return state(&call, None).await;
    };
    let granted = input.at("granted").is_truthy();
    if granted && !wanted.platforms.contains(&phone.platform.as_str()) {
        return state(&call, Some(&phone)).await;
    }
    let system = call.services.db.system("change a paired phone's grant");
    let tx = system.begin(Options::default()).await?;
    let live = format!(
        r#"SELECT 1 FROM "user_devices" AS device WHERE device."id" = $1 AND {LIVE} FOR SHARE"#
    );
    let live = tx.first(&live, &[&phone.id, &call.session_id]).await?;
    if live.is_none() {
        return state(&call, None).await;
    }
    let sql = if granted {
        r#"INSERT INTO "device_grants" ("deviceId", "action") VALUES ($1, $2) ON CONFLICT DO NOTHING"#
    } else {
        r#"DELETE FROM "device_grants" WHERE "deviceId" = $1 AND "action" = $2"#
    };
    let changed = tx.execute(sql, &[&phone.id, &wanted.id]).await?;
    tx.commit().await?;
    if changed > 0 {
        let name = if granted {
            "device.granted"
        } else {
            "device.grant_revoked"
        };
        let metadata = [("deviceId", phone.id.as_str()), ("action", wanted.id)];
        let metadata = metadata.map(|(key, value)| (key.to_owned(), value.into()));
        let event = Event {
            name,
            metadata: metadata.into_iter().collect(),
        };
        let Services { db, log, .. } = &*call.services;
        audit::record(db, log, &call.actor, &call.caller, &event).await;
    }
    state(&call, Some(&phone)).await
}

/// The database's clock once rows are locked; `now()` stays at the transaction's start.
async fn locked_at(tx: &impl Queries) -> Result<Timestamp, Error> {
    let row = tx.first("SELECT clock_timestamp()", &[]).await?;
    let row = row.ok_or_else(|| Failure::new("the database has no clock"))?;
    Ok(row.try_get(0)?)
}

/// Claims the phone's waiting work and gives the commands: the phone learns what to do only from
/// a claim. Work whose action the phone no longer grants stays queued until it expires.
async fn claim(call: Call, input: Value) -> Result<Value, Error> {
    let work = match paired(&call, &input).await? {
        Some(phone) => claimed(&call, &phone).await?,
        None => Vec::new(),
    };
    Ok([("work", work)].into_iter().collect::<Object>().into())
}

async fn claimed(call: &Call, phone: &Phone) -> Result<Vec<Value>, Error> {
    let system = call.services.db.system("claim a paired phone's work");
    let tx = system.begin(Options::default()).await?;
    let sql = format!(
        r#"SELECT work."id", work."action", work."actionVersion", work."input", work."deadline"
        FROM "device_invocations" AS work
        JOIN "device_grants" AS access ON access."deviceId" = work."deviceId" AND access."action" = work."action"
        JOIN "user_devices" AS device ON device."id" = work."deviceId"
        WHERE work."deviceId" = $1 AND work."phase" = 'queued' AND work."deadline" > now() AND {LIVE}
        ORDER BY work."deadline" LIMIT 8
        FOR UPDATE OF work SKIP LOCKED FOR SHARE OF device, access"#
    );
    let rows = tx.rows(&sql, &[&phone.id, &call.session_id]).await?;
    let locked = locked_at(&tx).await?;
    let mut ids: Vec<String> = Vec::new();
    let mut work = Vec::new();
    for row in &rows {
        let deadline: Timestamp = row.try_get(4)?;
        let version: i32 = row.try_get(2)?;
        let known = action(row.try_get(1)?).filter(|action| action.version == version);
        let Some(known) = known.filter(|_| deadline > locked) else {
            continue;
        };
        let id: String = row.try_get(0)?;
        let column = StoredShape {
            table: "device_invocations",
            name: "input",
            shape: &format!("device/{}/input", known.id),
        };
        let given = row.try_get::<_, serde_json::Value>(3)?.into();
        let Some(given) = column.read(&call.services, &given) else {
            column.report(&call.services, &id, "Invalid device invocation input");
            continue;
        };
        let item: Object = [
            ("invocationId", id.as_str().into()),
            ("action", known.id.into()),
            ("actionVersion", version.into()),
            ("input", given),
            ("deadline", moment(row, 4)?),
        ]
        .into_iter()
        .collect();
        work.push(item.into());
        ids.push(id);
    }
    if !ids.is_empty() {
        let sql = r#"UPDATE "device_invocations" SET "phase" = 'claimed', "updatedAt" = $2
            WHERE "id" = ANY($1) AND "phase" = 'queued'"#;
        tx.execute(sql, &[&ids, &Timestamp::now()]).await?;
    }
    tx.commit().await?;
    Ok(work)
}

/// Accepts the phone's answer to work it claimed, checked against the exact version of the
/// action, and settles the run's effect with it. A repeated or late answer changes nothing.
async fn result(call: Call, input: Value) -> Result<Value, Error> {
    let accepted = match paired(&call, &input).await? {
        Some(phone) => accepted(&call, &phone, &input).await?,
        None => false,
    };
    Ok([("accepted", accepted)]
        .into_iter()
        .collect::<Object>()
        .into())
}

async fn accepted(call: &Call, phone: &Phone, input: &Value) -> Result<bool, Error> {
    let system = call.services.db.system("accept a paired phone's result");
    let tx = system.begin(Options::default()).await?;
    let sql = format!(
        r#"SELECT work."effectId", work."action", work."actionVersion", work."phase", work."deadline"
        FROM "device_invocations" AS work
        JOIN "device_grants" AS access ON access."deviceId" = work."deviceId" AND access."action" = work."action"
        JOIN "user_devices" AS device ON device."id" = work."deviceId"
        WHERE work."id" = $3 AND work."deviceId" = $1 AND {LIVE}
        FOR UPDATE OF work FOR SHARE OF device, access"#
    );
    let id = input.at("invocationId").as_str().unwrap_or_default();
    let row = tx.first(&sql, &[&phone.id, &call.session_id, &id]).await?;
    let Some(row) = row.filter(|row| row.get::<_, &str>(3) == "claimed") else {
        return Ok(false);
    };
    if row.try_get::<_, Timestamp>(4)? <= locked_at(&tx).await? {
        return Ok(false);
    }
    let version: i32 = row.try_get(2)?;
    let known = action(row.try_get(1)?).filter(|action| action.version == version);
    let answer = known.and_then(|known| {
        let shape = format!("device/{}/result", known.id);
        let contract = &call.services.contract;
        contract.shape(&shape, input.at("result")).ok()
    });
    let Some(answer) = answer else {
        return Ok(false);
    };
    let now = Timestamp::now();
    let settle = r#"UPDATE "external_effects" SET "status" = 'completed', "result" = $2, "updatedAt" = $3
        WHERE "id" = $1 AND "status" = 'executing'"#;
    let effect: String = row.try_get(0)?;
    let told = prompt::tool_result(&answer);
    if tx.execute(settle, &[&effect, &told, &now]).await? != 1 {
        return Ok(false);
    }
    let phase = match answer.at("status").as_str() {
        Some("ok") => "succeeded",
        _ => "failed",
    };
    let sql = r#"UPDATE "device_invocations" SET "phase" = $2, "result" = $3, "updatedAt" = $4 WHERE "id" = $1"#;
    let answer: serde_json::Value = answer.into();
    tx.execute(sql, &[&id, &phase, &answer, &now]).await?;
    jobs::cancel(&tx, &format!("device.invocation-expire:{id}")).await?;
    tx.commit().await?;
    let scope = format!("device-invocation:{id}");
    call.services.signals.space_changed(&scope, "deviceWork");
    Ok(true)
}
