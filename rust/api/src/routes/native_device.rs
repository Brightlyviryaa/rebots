//! What a run asks of the device its person writes from: its calendar, notes, mail and the like.
//! Asking is still the TypeScript API's. Mirrors
//! `packages/adapters/src/personal-calendar/native-calendar.ts`.

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::js::json_text;
use rakazo_core::sealed::digest;
use rakazo_core::sealed_box;
use rakazo_db::Row;
use rakazo_db::content::models::NATIVE_CALENDAR_REQUEST;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::Queries;
use rakazo_db::text::stored_json;
use rakazo_db::value::{Param, Timestamp};

use super::given;
use crate::auth::native_app::NativeApp;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::stored::StoredShape;
use crate::threads::blocks::present;

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "threads/nativeCalendarClaim" => claim,
    "threads/nativeCalendarPending" => pending,
    "threads/nativeCalendarResult" => result,
];

const MAC: &str = "mac-v1:";
/// How long a device has to take a request.
const WINDOW_MS: i64 = 90_000;
/// How long a device that took a request has to start on it.
const START_WINDOW_MS: i64 = 15_000;
/// After the device starts, its helper's full time and the way back of what it found.
const COMPLETION_MS: i64 = 90_000 + 10_000;
const WRITES: [&str; 6] = [
    "create_calendar_event",
    "create_reminder",
    "complete_reminder",
    "create_note",
    "draft_mac_mail",
    "send_mac_message",
];

const OPERATION: StoredShape<'static> = StoredShape {
    table: "native_calendar_requests",
    name: "operation",
    shape: "native-device/operation",
};

/// Requests of a run that is under way, for the device its person started it from: `$1` to `$4`
/// are the Space, the person, their sign-in and the device, and `$5` is now. Members of a shared
/// Space can read each other's chats, so nobody else may be in it.
const OF_DEVICE: &str = r#"FROM "native_calendar_requests" AS request
    JOIN "runs" AS run ON run."id" = request."runId"
    JOIN "threads" AS thread ON thread."id" = run."threadId"
    JOIN "messages" AS source ON source."id" = run."sourceMessageId"
    JOIN "spaces" AS space ON space."id" = thread."spaceId"
    WHERE request."spaceId" = $1 AND request."userId" = $2 AND request."sessionId" = $3
        AND request."deviceDigest" = $4 AND request."expiresAt" > $5
        AND run."userId" = $2 AND run."status" = 'running' AND run."leaseOwner" IS NOT NULL
        AND run."leaseExpiresAt" > $5 AND run."routineId" IS NULL
        AND run."delegatedFromRunId" IS NULL
        AND source."role" = 'user' AND source."authorUserId" = $2
        AND source."nativeCalendarSessionId" = $3 AND source."nativeCalendarDeviceDigest" = $4
        AND (run."trigger" = 'user' AND thread."botId" IS NOT NULL
            OR run."trigger" IN ('user', 'follow_up') AND starts_with($4, 'mac-v1:'))
        AND thread."userId" = $2 AND thread."helperBotId" IS NULL AND thread."groupId" IS NULL
        AND thread."externalConversationId" IS NULL
        AND (thread."botId" IS NOT NULL OR thread."memberUserId" = $2)
        AND EXISTS (SELECT 1 FROM "bots" AS bot
            WHERE bot."id" = coalesce(thread."botId", thread."memberBotId")
                AND bot."userId" = $2 AND bot."archivedAt" IS NULL)
        AND space."deletingAt" IS NULL
        AND EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = space."id" AND "userId" = $2)
        AND NOT EXISTS (
            SELECT 1 FROM "space_members" WHERE "spaceId" = space."id" AND "userId" <> $2)
        AND NOT EXISTS (SELECT 1 FROM "member"
            WHERE "organizationId" = space."organizationId" AND "userId" <> $2)"#;
/// What was said from another device since then takes the run away from this one, for anything
/// but the end of a write that already began.
const STILL_OWN: &str = r#"AND NOT EXISTS (SELECT 1 FROM "steering_messages" AS steering
        JOIN "messages" AS said ON said."id" = steering."messageId"
        WHERE steering."runId" = run."id"
            AND (said."nativeCalendarSessionId" IS DISTINCT FROM $3
                OR said."nativeCalendarDeviceDigest" IS DISTINCT FROM $4))"#;
/// One request, whose id, run and chat are `$6` to `$8`.
const NAMED: &str = r#"AND request."id" = $6 AND request."runId" = $7 AND run."threadId" = $8"#;
const COLUMNS: &str =
    r#"request."id", request."runId", run."threadId", request."operation", request."expiresAt""#;

/// The device a request comes from, by its sign-in and its key.
struct Device<'a> {
    call: &'a Call,
    digest: String,
}

/// What the app's device is known by. Nothing for a key of the other kind of app.
pub fn device_of(call: &Call, key: &str) -> Option<String> {
    let app = call.caller.app?;
    let digest = match key.starts_with(MAC) {
        true => format!("{MAC}{}", digest(key)),
        false => digest(key),
    };
    (key.starts_with(MAC) == (app == NativeApp::Desktop)).then_some(digest)
}

impl<'a> Device<'a> {
    fn of(call: &'a Call, input: &Value) -> Option<Self> {
        let digest = device_of(call, given(input, "deviceKey"))?;
        Some(Self { call, digest })
    }

    /// The signal topic of what is asked of this sign-in's devices.
    fn topic(&self) -> String {
        let actor = &self.call.actor;
        let session = [&actor.space_id, &actor.user_id, &self.call.session_id];
        format!("native-calendar:{}", digest(json_text(&session)))
    }
}

struct Asked {
    id: String,
    run: String,
    thread: String,
    operation: Value,
    expires: Timestamp,
}

impl Asked {
    /// Without an operation where the stored one cannot be read.
    async fn read(call: &Call, row: &Row) -> Result<Self, Error> {
        let id: String = row.try_get(0)?;
        let operation = open(call, &id, "operation", row.try_get(3)?).await?;
        let operation = OPERATION.read(&call.services, &operation);
        Ok(Self {
            id,
            run: row.try_get(1)?,
            thread: row.try_get(2)?,
            operation: operation.unwrap_or_default(),
            expires: row.try_get(4)?,
        })
    }

    fn checked(self) -> Result<Self, Error> {
        if self.operation.is_undefined() {
            return Err(OPERATION.refused(&self.id).into());
        }
        Ok(self)
    }

    fn shown(self, left: i64) -> Value {
        present([
            ("id", Value::from(self.id)),
            ("runId", self.run.into()),
            ("threadId", self.thread.into()),
            ("remainingMs", Value::Number(left as f64)),
            ("operation", self.operation),
        ])
        .into()
    }
}

fn place<'a>(call: &'a Call, id: &'a str) -> RowRef<'a> {
    RowRef {
        id,
        owner: &call.actor.user_id,
        space_id: Some(&call.actor.space_id),
    }
}

async fn open(
    call: &Call,
    id: &str,
    column: &'static str,
    stored: Option<serde_json::Value>,
) -> Result<Value, Error> {
    let (vault, at) = (call.services.db.vault(), place(call, id));
    let stored = stored.unwrap_or_default();
    let opened = vault.open_json(&NATIVE_CALENDAR_REQUEST, &at, column, stored);
    Ok(opened.await?.into())
}

async fn pending(call: Call, input: Value) -> Result<Value, Error> {
    let Some(device) = Device::of(&call, &input) else {
        return Ok(Value::Array(Vec::new()));
    };
    let sql = format!(
        r#"SELECT {COLUMNS} {OF_DEVICE} {STILL_OWN} AND request."status" = 'pending'
            AND run."botId" = $6 ORDER BY request."expiresAt" LIMIT 8"#
    );
    let (now, bot) = (Timestamp::now(), given(&input, "botId"));
    let params: [&dyn Param; 6] = [
        &call.actor.space_id,
        &call.actor.user_id,
        &call.session_id,
        &device.digest,
        &now,
        &bot,
    ];
    let mut waiting = Vec::new();
    for row in call.db.rows(&sql, &params).await? {
        let asked = Asked::read(&call, &row).await?;
        if asked.operation.is_undefined() {
            OPERATION.report(&call.services, &asked.id, "Invalid native calendar request");
            continue;
        }
        let left = asked.expires.0 - Timestamp::now().0;
        waiting.push(asked.shown(left.clamp(0, WINDOW_MS)));
    }
    Ok(waiting.into())
}

/// Finds or changes one request, named by the ids the device sent.
struct Named<'a> {
    device: &'a Device<'a>,
    ids: [&'a str; 3],
}

impl Named<'_> {
    async fn find(&self, status: &str, more: &str) -> Result<Option<(Asked, Value)>, Error> {
        let sql = format!(
            r#"SELECT {COLUMNS}, request."result" {OF_DEVICE} {more} {NAMED}
                AND request."status" = $9"#
        );
        let Device { call, digest } = self.device;
        let ([id, run, thread], now) = (&self.ids, Timestamp::now());
        let actor = &call.actor;
        let params: [&dyn Param; 9] = [
            &actor.space_id,
            &actor.user_id,
            &call.session_id,
            digest,
            &now,
            id,
            run,
            thread,
            &status,
        ];
        let Some(row) = call.db.first(&sql, &params).await? else {
            return Ok(None);
        };
        let held = open(call, id, "result", row.try_get(5)?).await?;
        Ok(Some((Asked::read(call, &row).await?, held)))
    }

    /// Whether the request was still as it was found, and is now changed.
    async fn change(
        &self,
        from: &str,
        more: &str,
        set: &str,
        values: &[&dyn Param],
    ) -> Result<bool, Error> {
        // The row's own status is asked again once it is locked, so that only one change wins.
        let sql = format!(
            r#"UPDATE "native_calendar_requests" SET {set} WHERE "id" = $6 AND "status" = $9
                AND EXISTS (SELECT 1 {OF_DEVICE} {more} {NAMED})"#
        );
        let Device { call, digest } = self.device;
        let ([id, run, thread], now) = (&self.ids, Timestamp::now());
        let actor = &call.actor;
        let mut params: Vec<&dyn Param> = vec![
            &actor.space_id,
            &actor.user_id,
            &call.session_id,
            digest,
            &now,
            id,
            run,
            thread,
            &from,
        ];
        params.extend(values);
        Ok(call.db.execute(&sql, &params).await? > 0)
    }

    async fn sealed(&self, result: serde_json::Value) -> Result<Content, Failure> {
        let call = self.device.call;
        let given = [("result", Content::Json(result))];
        let (vault, at) = (call.services.db.vault(), place(call, self.ids[0]));
        let sealed = vault.seal(&NATIVE_CALENDAR_REQUEST, &at, Write::Update, &given);
        let sealed = sealed.await?.values.into_iter().next();
        let [(_, plain)] = given;
        Ok(sealed.unwrap_or(plain))
    }
}

/// Whether what a request holds is the mark of this attempt.
fn is_attempt(held: &Value, attempt: Option<&str>) -> bool {
    match attempt {
        _ if held.is_nullish() => attempt.is_none(),
        None => false,
        Some(attempt) => held.at("attemptId").as_str() == Some(attempt),
    }
}

fn named<'a>(device: &'a Device<'a>, input: &'a Value) -> Named<'a> {
    let ids = ["id", "runId", "threadId"].map(|name| given(input, name));
    Named { device, ids }
}

async fn claim(call: Call, input: Value) -> Result<Value, Error> {
    let Some(device) = Device::of(&call, &input) else {
        return Ok(Value::Null);
    };
    let request = named(&device, &input);
    let attempt = input.at("attemptId").as_str();
    if let Some((asked, _)) = request.find("pending", STILL_OWN).await? {
        let asked = asked.checked()?;
        let left = asked.expires.0 - Timestamp::now().0;
        let ends = Timestamp(Timestamp::now().0 + START_WINDOW_MS + COMPLETION_MS);
        let claimed = r#""status" = 'claimed'"#;
        let is_claimed = match attempt {
            None => request.change("pending", STILL_OWN, claimed, &[]).await?,
            // The result holds the attempt until what the device found replaces it.
            Some(attempt) => {
                let mark = serde_json::json!({ "attemptId": attempt });
                let mark = request.sealed(mark).await?;
                let set = format!(r#"{claimed}, "result" = $10, "expiresAt" = $11"#);
                request
                    .change("pending", STILL_OWN, &set, &[&mark, &ends])
                    .await?
            }
        };
        if is_claimed {
            let left = match attempt {
                None => left.clamp(0, WINDOW_MS),
                Some(_) => (ends.0 - Timestamp::now().0 - COMPLETION_MS).max(0),
            };
            return Ok(asked.shown(left));
        }
    }
    if attempt.is_none() {
        return Ok(Value::Null);
    }
    let Some((asked, held)) = request.find("claimed", STILL_OWN).await? else {
        return Ok(Value::Null);
    };
    let left = asked.expires.0 - Timestamp::now().0 - COMPLETION_MS;
    if !is_attempt(&held, attempt) || left <= 0 {
        return Ok(Value::Null);
    }
    Ok(asked.checked()?.shown(left))
}

/// Whether what a device answers is about what it was asked.
fn is_about(operation: &Value, data: &Value) -> bool {
    let input = operation.at("input");
    let same = |one: &Value, other: &Value, names: &[&str]| {
        names.iter().all(|name| one.at(name) == other.at(name))
    };
    let list = |value: &Value, name: &str| value.at(name).as_array().unwrap_or_default().to_vec();
    const CALENDAR: [&str; 3] = ["source", "accountId", "calendarId"];
    const LIST: [&str; 2] = ["accountId", "listId"];
    match operation.at("action").as_str().unwrap_or_default() {
        "create_calendar_event" => same(data.at("calendar"), input.at("calendar"), &CALENDAR),
        "create_reminder" => same(data.at("list"), input.at("list"), &LIST),
        "complete_reminder" => {
            same(data.at("list"), input.at("list"), &LIST)
                && data.at("id") == input.at("reminderId")
        }
        "list_calendar_events" => list(data, "events")
            .iter()
            .all(|event| same(event.at("calendar"), input.at("calendar"), &CALENDAR)),
        "list_calendars" => {
            let account = input.at("accountId");
            list(data, "calendars").iter().all(|calendar| {
                calendar.at("source").as_str() == Some("device")
                    && (!account.is_truthy() || calendar.at("accountId") == account)
            })
        }
        "read_note" => data.at("id") == input.at("noteId"),
        "read_mac_mail" => {
            let (copy, account) = (input.at("copyId"), input.at("account"));
            let mailbox = input.at("mailbox").as_str().unwrap_or("inbox");
            data.at("messageId") == input.at("messageId")
                && (!copy.is_truthy() || data.at("copyId") == copy)
                && data.at("mailbox").as_str() == Some(mailbox)
                && (!account.is_truthy() || data.at("account") == account)
        }
        "read_mac_messages" => {
            let chat = input.at("chat");
            let messages = list(data, "messages");
            !chat.is_truthy()
                || messages
                    .iter()
                    .all(|message| message.at("chat").at("id") == chat)
        }
        "send_mac_message" => data.at("chat") == input.at("chat"),
        "list_reminders" => match input.at("list") {
            asked if asked.is_truthy() => match list(data, "lists").as_slice() {
                [only] => same(only, asked, &LIST),
                _ => false,
            },
            _ => !data.at("reminders").is_truthy(),
        },
        _ => true,
    }
}

/// What the device answers, as it is kept, and whether it is an answer to what was asked.
fn kept(
    call: &Call,
    id: &str,
    operation: &Value,
    response: &Value,
) -> Result<(Value, bool), Error> {
    let action = operation.at("action").as_str().unwrap_or_default();
    let is_write = WRITES.contains(&action);
    let status = |status: &'static str| Value::from(present([("status", status.into())]));
    match response.at("status").as_str() {
        Some("uncertain") if !is_write => Ok((status("unavailable"), true)),
        Some("ok") => {
            let data = serde_json::Value::from(response.at("data").clone());
            let data = Value::from(stored_json(&data).into_owned());
            let shape = format!("native-device/{action}/result");
            let read = call.services.contract.shape(&shape, &data).ok();
            let Some(data) = read.filter(|data| is_about(operation, data)) else {
                // The device is done. What it sent is dropped, but a possible write is never
                // repeated.
                return Ok((
                    status(if is_write { "uncertain" } else { "unavailable" }),
                    false,
                ));
            };
            let kept = Value::from(present([("status", "ok".into()), ("data", data)]));
            // Only the turn that waits can read where the person is.
            Ok(match action {
                "get_current_location" => (sealed_box::seal(id, &json_text(&kept))?.into(), true),
                _ => (kept, true),
            })
        }
        _ => Ok((response.clone(), true)),
    }
}

async fn result(call: Call, input: Value) -> Result<Value, Error> {
    let answer = |accepted: bool| Ok(present([("accepted", Value::Bool(accepted))]).into());
    let Some(device) = Device::of(&call, &input) else {
        return answer(false);
    };
    let request = named(&device, &input);
    let Some((asked, held)) = request.find("claimed", "").await? else {
        return answer(false);
    };
    if !is_attempt(&held, input.at("attemptId").as_str()) {
        return answer(false);
    }
    let asked = asked.checked()?;
    let (kept, accepted) = kept(&call, &asked.id, &asked.operation, input.at("response"))?;
    let kept = request.sealed(kept.into()).await?;
    let action = asked.operation.at("action").as_str().unwrap_or_default();
    let more = if WRITES.contains(&action) {
        ""
    } else {
        STILL_OWN
    };
    let set = r#""status" = 'finished', "operation" = NULL, "result" = $10"#;
    if !request.change("claimed", more, set, &[&kept]).await? {
        return answer(false);
    }
    let signals = &call.services.signals;
    signals.space_changed(&device.topic(), "nativeCalendar");
    answer(accepted)
}
