//! Bots people on this server share as templates once an admin approves. Mirrors the reviewing half
//! of `apps/api/src/bots/bot-template-shares.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::random;
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Param, Timestamp};

use super::super::{given, moment, ok, text};
use crate::auth::admins::require_admin;
use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::stored::StoredShape;

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "bots/reviewTemplateShare" => review,
    "bots/templateShares" => shares,
    "bots/unshareTemplate" => unshare,
];

const TEMPLATE: StoredShape<'static> = StoredShape {
    table: "bot_template_shares",
    name: "template",
    shape: "bot/template",
};
const MOST_LISTED: i64 = 200;
const SHARE: &str = r#""id", "status", "reason", "template", "createdAt""#;

fn changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed("deployment:model", "botTemplates");
}

/// The request, unless its template can no longer be read.
fn share(call: &Call, row: &Row) -> Result<Option<Value>, Error> {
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

/// Requests waiting oldest first, so none is left behind; reviewed ones newest decision first.
async fn shares(call: Call, input: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    let status = given(&input, "status");
    let order = match status {
        "pending" => r#""createdAt" ASC"#,
        _ => r#""reviewedAt" DESC"#,
    };
    let sql = format!(
        r#"SELECT {SHARE} FROM "bot_template_shares" WHERE "status" = $1 ORDER BY {order}, "id" LIMIT $2"#
    );
    let mut shares = Vec::new();
    for row in call.db.rows(&sql, &[&status, &MOST_LISTED]).await? {
        match share(&call, &row)? {
            Some(share) => shares.push(share),
            None => TEMPLATE.report(
                &call.services,
                row.try_get(0)?,
                "A shared bot template cannot be read; it is left out",
            ),
        }
    }
    Ok(Value::Array(shares))
}

/// Refuses anybody but the person who made the bot. A Space's other members can chat with it, but
/// never list it.
async fn assert_own(db: &impl Queries, actor: &Actor, bot: &str) -> Result<(), Error> {
    let sql = r#"SELECT "userId" = $3 FROM "bots" WHERE "id" = $1 AND "spaceId" = $2"#;
    let row = db
        .first(sql, &[&bot, &actor.space_id, &actor.user_id])
        .await?;
    let (kind, message) = match row.map(|row| row.try_get(0)).transpose()? {
        Some(true) => return Ok(()),
        Some(false) => (
            Kind::Forbidden,
            "Only the person who made this bot can share it.",
        ),
        None => (Kind::NotFound, "That bot no longer exists."),
    };
    Err(ClientError::new(kind, message).into())
}

/// Withdraws the bot's request and takes its listing down. Bots already made from it stay.
async fn unshare(call: Call, input: Value) -> Result<Value, Error> {
    let bot = given(&input, "botId");
    let tx = call.db.begin(Options::default()).await?;
    assert_own(&tx, &call.actor, bot).await?;
    // Waits for a request being sent, which would otherwise be added under the listing's id.
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 FOR UPDATE"#;
    tx.rows(sql, &[&bot]).await?;
    assert_own(&tx, &call.actor, bot).await?;
    let sql = r#"DELETE FROM "bot_template_shares" WHERE "botId" = $1"#;
    tx.execute(sql, &[&bot]).await?;
    tx.commit().await?;
    changed(&call);
    Ok(ok())
}

/// A listing's id, which its later versions keep. One listed again after it was taken down gets
/// another, so its versions never start over under an id people saw.
fn listing_id() -> Result<String, Failure> {
    Ok(format!("shared-{}", hex::encode(random::bytes::<12>()?)))
}

/// Lists a waiting request as the bot's next version, or turns it down. Turning down one that is
/// listed takes it off the list.
async fn review(call: Call, input: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    let (id, approves) = (given(&input, "id"), given(&input, "decision") == "approve");
    let refused = |kind, message: &str| Error::from(ClientError::new(kind, message));
    let withdrawn = || refused(Kind::NotFound, "That request was withdrawn.");
    let system = call
        .services
        .db
        .system("review shared bot template across Spaces");
    let tx = system.begin(Options::default()).await?;
    // The bot first, then the request, as sending and withdrawing take them, so none wait on each
    // other.
    let sql = r#"SELECT "userId" FROM "bots"
        WHERE "id" = (SELECT "botId" FROM "bot_template_shares" WHERE "id" = $1) FOR UPDATE"#;
    let owner = tx.first(sql, &[&id]).await?.ok_or_else(withdrawn)?;
    let sql = r#"SELECT "status", "templateId", "userId" FROM "bot_template_shares" WHERE "id" = $1 FOR UPDATE"#;
    let row = tx.first(sql, &[&id]).await?.ok_or_else(withdrawn)?;
    let status: &str = row.try_get(0)?;
    if status == "rejected" || approves && status != "pending" {
        return Err(refused(
            Kind::Conflict,
            "That request was already reviewed.",
        ));
    }
    // A bot handed to someone else never lists what its former owner sent.
    if approves && owner.try_get::<_, &str>(0)? != row.try_get::<_, &str>(2)? {
        let message = "This bot changed hands since it was sent.";
        return Err(refused(Kind::Conflict, message));
    }
    let now = Timestamp::now();
    let row = if approves {
        let template: &str = row.try_get(1)?;
        let sql = r#"DELETE FROM "bot_template_shares" WHERE "templateId" = $1 AND "status" = 'approved'
            RETURNING coalesce("version", 0)"#;
        let listed = tx.rows(sql, &[&template]).await?;
        let versions = listed.iter().map(|row| row.try_get::<_, i32>(0));
        let version = versions.max_by_key(|version| version.as_ref().map_or(0, |version| *version));
        let template = match version {
            Some(_) => template.to_owned(),
            None => listing_id()?,
        };
        let version = version.transpose()?.unwrap_or_default() + 1;
        let sql = format!(
            r#"UPDATE "bot_template_shares" SET "templateId" = $2, "status" = 'approved', "reason" = NULL,
                "version" = $3, "reviewedAt" = $4, "updatedAt" = $4 WHERE "id" = $1 RETURNING {SHARE}"#
        );
        let params: [&dyn Param; 4] = [&id, &template, &version, &now];
        tx.first(&sql, &params).await?
    } else {
        let sql = format!(
            r#"UPDATE "bot_template_shares" SET "status" = 'rejected', "reason" = $2, "reviewedAt" = $3,
                "updatedAt" = $3 WHERE "id" = $1 RETURNING {SHARE}"#
        );
        tx.first(&sql, &[&id, &given(&input, "reason"), &now])
            .await?
    };
    let row = row.ok_or(Error::Missing)?;
    tx.commit().await?;
    let unreadable = || {
        let message =
            format!("Stored bot_template_shares.template of row {id} does not match its schema");
        Failure::named("JsonColumnMismatchError", message)
    };
    let share = share(&call, &row)?.ok_or_else(unreadable)?;
    changed(&call);
    Ok(share)
}
