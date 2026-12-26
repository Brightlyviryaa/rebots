//! An organization's sign-ins on a page of the provider that does not say which account it made.
//! That is the one that was not there before, so that only one can be open for an app. Mirrors
//! `settleRevokedHostedSignIn` in `packages/adapters/src/integrations/connection-cleanup.ts` and
//! `expireHostedSignIn` in `apps/api/src/integrations/connection-flows.ts`.

use rakazo_connectors::Provider;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::Value;

use super::cleanup::TRIES;
use super::owner::Scope;
use super::{COLUMNS, Saved};
use crate::jobs::{self, Job};
use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::StoredShape;

/// What is known of such a sign-in.
#[derive(Default)]
pub struct SignIn {
    /// The accounts that were there before it.
    pub before: Option<Vec<String>>,
    /// When its page stops working.
    pub ends: Option<Timestamp>,
}

fn conflict(message: &str) -> Error {
    ClientError::new(Kind::Conflict, message).into()
}

pub fn unfinished() -> Error {
    conflict("Finish or remove the pending sign-in for this app first.")
}

fn parsed(metadata: &Value) -> Option<SignIn> {
    let metadata = metadata.as_object()?;
    let before = metadata.get("priorAccountIds").map(|before| {
        let ids = before.as_array()?.iter();
        ids.map(|id| id.as_str().map(str::to_owned)).collect()
    });
    let ends = metadata
        .get("expiresAt")
        .map(|ends| instant(ends.as_str()?));
    Some(SignIn {
        before: before.map_or(Some(None), |before: Option<Vec<_>>| before.map(Some))?,
        ends: ends.map_or(Some(None), |ends| ends.map(|ends| Some(Timestamp(ends))))?,
    })
}

/// Nothing where it cannot be read, which somebody has to look at.
pub fn read(services: &Services, row: &Saved) -> Option<SignIn> {
    let sign_in = parsed(&row.metadata);
    if sign_in.is_none() {
        let column = StoredShape {
            table: "connections",
            name: "metadata",
            shape: "",
        };
        let message = "Hosted sign-in metadata is invalid; automatic cleanup was skipped";
        column.report(services, &row.id, message);
    }
    sign_in
}

/// Has a job look, once the sign-in's page stops working, which account it left.
pub async fn record(
    tx: &Transaction,
    scope: &Scope,
    row: &Saved,
    at: Timestamp,
) -> Result<(), Error> {
    let mut payload = scope.owner.told();
    payload.insert("connectorId".into(), row.connector.as_str().into());
    payload.insert("provider".into(), row.app.as_str().into());
    payload.insert("connectionId".into(), row.id.as_str().into());
    let key = format!("connection.hosted-sign-in-cleanup:{}", row.id);
    let mut job = Job::new("connection.hosted-sign-in-cleanup", payload, &key, at);
    job.attempts = Some(TRIES);
    Ok(jobs::enqueue(tx, job).await?)
}

/// Gives up a pending sign-in whose page stopped working and that made no account. Answers the row
/// as it is then. One that made an account can still be finished.
pub async fn expire(
    services: &Services,
    tx: &Transaction,
    provider: &Provider,
    scope: &Scope,
    row: &Saved,
) -> Result<Option<Saved>, Error> {
    if row.status != "pending" || row.account.as_ref() != Some(&row.app) {
        return Ok(None);
    }
    let Some(SignIn { before, ends }) = read(services, row) else {
        return Ok(None);
    };
    let ends = ends.filter(|ends| ends.0 <= Timestamp::now().0);
    let Some((ends, before)) = ends.zip(before) else {
        return Ok(None);
    };
    let context = scope.owner.context(None);
    let accounts = provider.accounts(&context, &scope.app).await?;
    if accounts.iter().any(|account| !before.contains(account)) {
        return Ok(None);
    }
    let sql = format!(
        r#"UPDATE "connections" AS item SET "status" = 'revoked', "updatedAt" = $2 WHERE item."id" = $1 RETURNING {COLUMNS}"#
    );
    let revoked = tx.first(&sql, &[&row.id, &Timestamp::now()]).await?;
    let revoked = Saved::read(&revoked.ok_or(Error::Missing)?)?;
    record(tx, scope, row, ends).await?;
    Ok(Some(revoked))
}

/// Ends the account that a sign-in made which was given up, before another one can begin. False
/// where what is known of it cannot be read.
pub async fn settle(
    services: &Services,
    tx: &Transaction,
    provider: &Provider,
    scope: &Scope,
    row: &Saved,
) -> Result<bool, Error> {
    if row.account.as_ref() != Some(&row.app) || !provider.is_hosted() {
        return Ok(true);
    }
    let Some(SignIn { before, ends }) = read(services, row) else {
        return Ok(false);
    };
    let usual = || {
        let lasts = i64::try_from(provider.legacy_sign_in()?.as_millis()).ok()?;
        Some(row.updated.0.saturating_add(lasts))
    };
    let ends = ends.map(|ends| ends.0).or_else(usual);
    if ends.is_none_or(|ends| ends > Timestamp::now().0) {
        let message = "Wait for the previous sign-in link to expire, then try again.";
        return Err(conflict(message));
    }
    // One begun by an older release names none, and the next one counts all as there before it.
    if let Some(before) = before {
        let context = scope.owner.context(None);
        let accounts = provider.accounts(&context, &row.app).await?;
        let mut added = accounts.iter().filter(|account| !before.contains(account));
        match (added.next(), added.next()) {
            (Some(account), None) => {
                let of = Scope {
                    owner: scope.owner.clone(),
                    connector: row.connector.clone(),
                    app: row.app.clone(),
                };
                if *account != row.app && !of.is_in_use(tx, account).await? {
                    let revoked = provider.revoke(&context, account).await;
                    revoked.map_err(|unrevoked| unrevoked.failure)?;
                }
            }
            (Some(_), Some(_)) => {
                let fields = [("connectionId", row.id.as_str().into())];
                let message = "A cancelled hosted sign-in left ambiguous authorizations";
                services.log.warn(message, &fields);
            }
            (None, _) => {}
        }
    }
    let sql = r#"UPDATE "connections" SET "providerRef" = NULL, "updatedAt" = $2 WHERE "id" = $1"#;
    let params: [&dyn Param; 2] = [&row.id, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    Ok(true)
}
