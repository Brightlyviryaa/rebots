//! The addresses bots receive email at, and whom they may write to without asking. Mirrors
//! `apps/api/src/email/bot-email-address.ts` and what it uses of `packages/db/src/bots`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::Kind;
use rakazo_db::query::{Options, Queries, Transaction};

use super::refused;
use crate::approvals::allows_for_good;
use crate::bots::Bot;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

/// Whether one may let bots write to addresses for good: this person, and in this Space.
async fn may_allow(call: &Call, db: &impl Queries) -> Result<bool, Error> {
    let sql = r#"SELECT "botEmailOwnerApprovals" FROM "user" WHERE "id" = $1"#;
    let row = db.first(sql, &[&call.actor.user_id]).await?;
    let own: Option<bool> = row.map(|row| row.try_get(0)).transpose()?;
    Ok(own == Some(true) && allows_for_good(db, &call.actor.space_id).await?)
}

/// The bot's address, once claimed. Nothing for anybody but its owner, or where no email arrives.
pub async fn of(call: &Call, bot: &Bot) -> Result<Value, Error> {
    let domain = call.services.site.mail_domain.as_deref();
    let Some(domain) = domain.filter(|_| bot.user_id == call.actor.user_id) else {
        return Ok(Value::Null);
    };
    let sql = r#"SELECT "name", "allowedRecipients" FROM "bot_email_addresses" WHERE "botId" = $1"#;
    let row = call.db.first(sql, &[&bot.id]).await?;
    let (name, allowed): (Option<String>, Vec<String>) = match row {
        Some(row) => (row.try_get(0)?, row.try_get(1)?),
        None => (None, Vec::new()),
    };
    let address = name.map(|name| format!("{name}@{domain}"));
    let mut shown =
        Object::from_iter([("domain", Value::from(domain)), ("address", address.into())]);
    if may_allow(call, &call.db).await? {
        let allowed: Vec<Value> = allowed.into_iter().map(Value::from).collect();
        shown.insert("allowedRecipients", Value::from(allowed));
    }
    Ok(shown.into())
}

/// The addresses of one's own bots here.
pub async fn all(call: &Call) -> Result<Value, Error> {
    let Some(domain) = call.services.site.mail_domain.as_deref() else {
        return Ok(Value::Null);
    };
    // Archived bots receive no mail, so their addresses would only mislead.
    let sql = r#"SELECT bot."id", bot."name", address."name" FROM "bot_email_addresses" AS address
        JOIN "bots" AS bot ON bot."id" = address."botId"
        WHERE bot."spaceId" = $1 AND bot."userId" = $2 AND bot."archivedAt" IS NULL ORDER BY address."name""#;
    let of = &call.actor;
    let rows = call.db.rows(sql, &[&of.space_id, &of.user_id]).await?;
    let addresses = rows.iter().map(|row| {
        let name: &str = row.try_get(2)?;
        let shown = Object::from_iter([
            ("botId", Value::from(row.try_get::<_, &str>(0)?)),
            ("botName", row.try_get::<_, &str>(1)?.into()),
            ("address", format!("{name}@{domain}").into()),
        ]);
        Ok(Value::from(shown))
    });
    let addresses = addresses.collect::<Result<Vec<_>, Error>>()?;
    let shown = Object::from_iter([
        ("domain", Value::from(domain)),
        ("addresses", addresses.into()),
    ]);
    Ok(shown.into())
}

fn conflict(message: &str) -> Error {
    Refused::new("CONFLICT", 409, message).into()
}

/// Gives the bot `name` for good. A name is never given again, even after its bot is deleted, so
/// that mail meant for one bot never reaches another. Its own name again changes nothing.
pub async fn claim(call: &Call, bot: &Bot, name: &str) -> Result<Value, Error> {
    let Some(domain) = call.services.site.mail_domain.as_deref() else {
        let message = "This server doesn't receive email.";
        return Err(Refused::new("BAD_REQUEST", 400, message).into());
    };
    let held = async || -> Result<Option<String>, Error> {
        let sql = r#"SELECT "name" FROM "bot_email_addresses" WHERE "botId" = $1"#;
        let row = call.db.first(sql, &[&bot.id]).await?;
        Ok(row.map(|row| row.try_get(0)).transpose()?)
    };
    let mut current = held().await?;
    if current.is_none() {
        let sql = r#"INSERT INTO "bot_email_addresses" ("name", "botId") VALUES ($1, $2)"#;
        match call.db.execute(sql, &[&name, &bot.id]).await {
            Ok(_) => current = Some(name.to_owned()),
            // Another bot has the name, or this one was given one at the same moment.
            Err(error) if error.is_unique_violation() => current = held().await?,
            Err(error) => return Err(error.into()),
        }
    }
    match current.as_deref() {
        Some(own) if own == name => {
            let address = Value::from(format!("{name}@{domain}"));
            Ok(Object::from_iter([("address", address)]).into())
        }
        Some(_) => Err(conflict("This bot already has an address.")),
        None => Err(conflict("That address isn't available")),
    }
}

/// Lets the bot write to an address without asking, or no longer. Answers every such address.
pub async fn allow(
    call: &Call,
    bot: &Bot,
    address: &str,
    allow: bool,
) -> Result<Vec<String>, Error> {
    let tx: Transaction = call.db.begin(Options::default()).await?;
    let allowed = allow_in(call, &tx, &bot.id, &[address.to_owned()], allow).await?;
    tx.commit().await?;
    Ok(allowed)
}

/// The same for several addresses, along with what else the transaction does.
pub async fn allow_in(
    call: &Call,
    tx: &Transaction,
    bot: &str,
    addresses: &[String],
    allow: bool,
) -> Result<Vec<String>, Error> {
    let sql = r#"SELECT address."allowedRecipients" FROM "bot_email_addresses" AS address
        JOIN "bots" AS bot ON bot."id" = address."botId"
        WHERE address."botId" = $1 AND bot."spaceId" = $2 AND bot."userId" = $3 AND bot."archivedAt" IS NULL
        FOR UPDATE OF address"#;
    let of = &call.actor;
    let row = tx.first(sql, &[&bot, &of.space_id, &of.user_id]).await?;
    let missing = || refused(Kind::NotFound, "This bot has no mailbox.");
    let mut allowed: Vec<String> = row.ok_or_else(missing)?.try_get(0)?;
    if allow && !may_allow(call, tx).await? {
        let message = "Saving email recipients is disabled.";
        return Err(refused(Kind::Forbidden, message));
    }
    if allow {
        allowed.extend_from_slice(addresses);
        let mut seen = std::collections::HashSet::new();
        allowed.retain(|address| seen.insert(address.clone()));
    } else {
        allowed.retain(|held| !addresses.contains(held));
    }
    let sql = r#"UPDATE "bot_email_addresses" SET "allowedRecipients" = $2 WHERE "botId" = $1"#;
    tx.execute(sql, &[&bot, &allowed]).await?;
    Ok(allowed)
}
