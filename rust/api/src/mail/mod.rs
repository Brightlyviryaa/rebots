//! The email bots receive and send, as their owners read it. Mirrors
//! `packages/adapters/src/providers/mail/bot/bot-mail-provider.ts`.

pub mod addresses;
pub mod labels;
pub mod messages;
pub mod threads;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use crate::rpc::Call;
use crate::rpc::error::Error;

fn refused(kind: Kind, message: &str) -> Error {
    ClientError::new(kind, message).into()
}

/// Refuses the mail of any bot but one's own that works here.
pub async fn require_owned(call: &Call, mailbox: &str) -> Result<(), Error> {
    let sql = r#"SELECT 1 FROM "bots"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "archivedAt" IS NULL"#;
    let of = &call.actor;
    let params: [&dyn Param; 3] = [&mailbox, &of.space_id, &of.user_id];
    match call.db.first(sql, &params).await? {
        Some(_) => Ok(()),
        None => Err(refused(Kind::NotFound, "Mailbox not found")),
    }
}

/// One's own bots that have an address, those pinned first.
const MAILBOXES: &str = r#"SELECT bot."id", bot."name", bot."color", bot."avatarSet", address."name",
        (SELECT count(*) FROM "bot_email_messages" WHERE "spaceId" = $1 AND "botId" = bot."id"
            AND NOT "sent" AND "readAt" IS NULL AND "archivedAt" IS NULL)
    FROM "bots" AS bot JOIN "bot_email_addresses" AS address ON address."botId" = bot."id"
    WHERE bot."spaceId" = $1 AND bot."userId" = $2 AND bot."archivedAt" IS NULL
    ORDER BY bot."pinned" DESC, bot."name""#;

fn mailbox(row: &Row, domain: Option<&str>) -> Result<Object, Error> {
    let (id, name): (&str, &str) = (row.try_get(0)?, row.try_get(4)?);
    let unread: i64 = row.try_get(5)?;
    #[allow(clippy::cast_precision_loss)]
    let unread = unread as f64;
    Ok(Object::from_iter([
        ("id", Value::from(id)),
        ("provider", "bot".into()),
        (
            "address",
            domain
                .map_or(name.to_owned(), |domain| format!("{name}@{domain}"))
                .into(),
        ),
        ("displayName", row.try_get::<_, &str>(1)?.into()),
        ("botId", id.into()),
        ("botColor", row.try_get::<_, &str>(2)?.into()),
        ("botAvatarSet", row.try_get::<_, &str>(3)?.into()),
        ("unreadCount", unread.into()),
    ]))
}

pub async fn mailboxes(call: &Call) -> Result<Vec<Object>, Error> {
    let of = &call.actor;
    let rows = call
        .db
        .rows(MAILBOXES, &[&of.space_id, &of.user_id])
        .await?;
    let domain = call.services.site.mail_domain.as_deref();
    rows.iter().map(|row| mailbox(row, domain)).collect()
}
