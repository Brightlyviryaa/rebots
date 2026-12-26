//! Group chats of chat apps to which a member's bot was invited. Mirrors `messaging.channels` in
//! `apps/api/src/routes/messaging.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::identities::across;
use crate::routes::availability::not_found;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// The memberships of the member's own identities. `$1` is the member.
const OWN: &str =
    r#"own."identityId" IN (SELECT "id" FROM "messaging_identities" WHERE "userId" = $1)"#;
const COLUMNS: &str = r#"own."id", own."channelId", own."identityId", channel."provider", channel."name", own."status",
    (SELECT count(*) FROM "messaging_channel_members" AS member
        WHERE member."channelId" = own."channelId" AND member."status" IN ('invited', 'approved'))"#;

fn shown(row: &Row) -> Result<Value, Error> {
    let text = |index| row.try_get::<_, String>(index).map(Value::from);
    Ok(Object::from_iter([
        ("id", text(0)?),
        ("channelId", text(1)?),
        ("identityId", text(2)?),
        ("provider", text(3)?),
        ("name", row.try_get::<_, Option<String>>(4)?.into()),
        ("status", text(5)?),
        ("memberCount", row.try_get::<_, i64>(6)?.into()),
    ])
    .into())
}

pub async fn list(call: &Call) -> Result<Vec<Value>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messaging_channel_members" AS own
            JOIN "messaging_channels" AS channel ON channel."id" = own."channelId"
            WHERE {OWN} ORDER BY own."updatedAt" DESC"#
    );
    let rows = across(call).rows(&sql, &[&call.actor.user_id]).await?;
    rows.iter().map(shown).collect()
}

/// Only while the invitation is open: someone who left must not come back by it.
pub async fn respond(call: &Call, id: &str, accept: bool) -> Result<Value, Error> {
    let db = across(call);
    let sql = format!(
        r#"UPDATE "messaging_channel_members" AS own SET "status" = $3, "updatedAt" = $4
            WHERE own."id" = $2 AND own."status" = 'invited' AND {OWN}"#
    );
    let status = if accept { "approved" } else { "declined" };
    let user = &call.actor.user_id;
    let params: [&dyn Param; 4] = [user, &id, &status, &Timestamp::now()];
    if db.execute(&sql, &params).await? == 0 {
        return Err(not_found());
    }
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messaging_channel_members" AS own
            JOIN "messaging_channels" AS channel ON channel."id" = own."channelId" WHERE own."id" = $1"#
    );
    shown(&db.first(&sql, &[&id]).await?.ok_or(Error::Missing)?)
}

pub async fn leave(call: &Call, id: &str) -> Result<(), Error> {
    let sql = format!(
        r#"UPDATE "messaging_channel_members" AS own SET "status" = 'left', "updatedAt" = $3 WHERE own."id" = $2 AND {OWN}"#
    );
    let params: [&dyn Param; 3] = [&call.actor.user_id, &id, &Timestamp::now()];
    match across(call).execute(&sql, &params).await? {
        0 => Err(not_found()),
        _ => Ok(()),
    }
}
