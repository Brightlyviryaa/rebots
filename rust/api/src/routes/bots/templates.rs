//! Bot templates: those that come with the server, and bots people here share once an admin
//! approves. Mirrors `apps/api/src/routes/bot-templates.ts` and the reviewing half of
//! `apps/api/src/bots/bot-template-shares.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Param, Timestamp};

use super::super::{given, ok};
use crate::auth::admins::require_admin;
use crate::bots::import::templates::{create, list};
use crate::bots::sharing::{self, SHARE, listed, listing_id, own_bot, required, state};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 7] = procedures![
    "bots/createFromTemplate" => create_from,
    "bots/reviewTemplateShare" => review,
    "bots/shareTemplate" => send,
    "bots/templateShares" => shares,
    "bots/templateSharing" => sharing,
    "bots/templates" => templates,
    "bots/unshareTemplate" => unshare,
];

const MOST_LISTED: i64 = 200;

fn changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed("deployment:model", "botTemplates");
}

async fn templates(call: Call, _: Value) -> Result<Value, Error> {
    list(&call).await
}

async fn create_from(call: Call, input: Value) -> Result<Value, Error> {
    Box::pin(create(&call, &input)).await
}

async fn sharing(call: Call, input: Value) -> Result<Value, Error> {
    state(&call, given(&input, "botId")).await
}

async fn send(call: Call, input: Value) -> Result<Value, Error> {
    let share = sharing::send(&call, &input).await?;
    changed(&call);
    Ok(share)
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
        shares.extend(listed(&call, &row)?);
    }
    Ok(Value::Array(shares))
}

/// Withdraws the bot's request and takes its listing down. Bots already made from it stay.
async fn unshare(call: Call, input: Value) -> Result<Value, Error> {
    let bot = given(&input, "botId");
    let tx = call.db.begin(Options::default()).await?;
    own_bot(&tx, &call.actor, bot, true).await?;
    // Waits for a request being sent, which would otherwise be added under the listing's id.
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 FOR UPDATE"#;
    tx.rows(sql, &[&bot]).await?;
    own_bot(&tx, &call.actor, bot, true).await?;
    let sql = r#"DELETE FROM "bot_template_shares" WHERE "botId" = $1"#;
    tx.execute(sql, &[&bot]).await?;
    tx.commit().await?;
    changed(&call);
    Ok(ok())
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
    let share = required(&call, &row)?;
    changed(&call);
    Ok(share)
}
