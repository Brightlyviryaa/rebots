//! Ends a connection together with its account at the provider, in one transaction: where the
//! provider cannot be asked, the connection stays as the record of an account that may remain.
//! Mirrors `revokeConnection` in `apps/api/src/integrations/connection-flows.ts`.

use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::logging::Level;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use tokio::time::Instant;

use super::cleanup::{Leftover, is_unsure};
use super::hosted;
use super::owner::{ACTIVE, HELD, Held, Owner, Scope};
use super::providers::{Id, Prepared};
use super::{
    COLUMNS, Saved, announce, credentials_changed, managed_one, not_set_up, require_organization,
};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// When the provider has to have answered, which leaves time to save that.
const ENDS_BY: Duration = Duration::from_secs(45);
/// With less time than this left, it would likely be cut off half way.
const LEAST: Duration = Duration::from_secs(10);

const ACTIVE_NAMES: [&str; 3] = ["connected", "pending", "error"];

struct Removal<'a> {
    call: &'a Call,
    owner: Owner,
    id: &'a str,
    /// The connection as it was before the transaction.
    snapshot: Option<Saved>,
    /// Its provider, read before the transaction, which then needs no second connection.
    prepared: Option<Prepared>,
}

impl Removal<'_> {
    fn scope(&self, row: &Saved) -> Scope {
        Scope {
            owner: self.owner.clone(),
            connector: row.connector.clone(),
            app: row.app.clone(),
        }
    }

    /// Keeps others from beginning or ending a sign-in to the same app, and the rows as they are.
    async fn hold(&self, tx: &Transaction, row: &Saved) -> Result<(), Error> {
        if self.owner.organization.is_some() {
            let sql = r#"SELECT "id" FROM "connections" WHERE "id" = $1 FOR UPDATE"#;
            tx.rows(sql, &[&row.id]).await?;
            return Ok(());
        }
        let scope = self.scope(row);
        scope.lock(tx).await?;
        let active = format!(r#"item."status" IN {ACTIVE} FOR UPDATE"#);
        scope.rows(tx, r#"item."id""#, &active, &[]).await?;
        Ok(())
    }

    /// Answers why it is not sure that the account is gone, if so.
    async fn run(&self, tx: &Transaction) -> Result<Option<Failure>, Error> {
        let since = Instant::now();
        let Self {
            call,
            owner,
            id,
            snapshot,
            prepared,
        } = self;
        let organization = owner.organization.as_deref();
        if let (Some(snapshot), Some(_)) = (snapshot, organization) {
            self.scope(snapshot).lock(tx).await?;
        }
        let owns = owner.owns();
        let (place, person) = owner.params();
        let sql = format!(
            r#"SELECT {COLUMNS} FROM "connections" AS item WHERE {owns} AND item."id" = $3"#
        );
        let Some(row) = tx.first(&sql, &[&place, &person, id]).await? else {
            return Ok(None);
        };
        let row = Saved::read(&row)?;
        if organization.is_some() {
            require_organization(tx, &call.actor, organization).await?;
        }
        self.hold(tx, &row).await?;
        let sql = format!(
            r#"UPDATE "connections" SET "status" = 'revoked', "updatedAt" = $2 WHERE "id" = $1 AND "status" IN {ACTIVE}"#
        );
        let params: [&dyn Param; 2] = [&row.id, &Timestamp::now()];
        if tx.execute(&sql, &params).await? == 0 {
            return Ok(None);
        }
        let scope = self.scope(&row);
        let account = row.own_account();
        let provider = prepared.as_ref().and_then(|it| it.provider.as_ref());
        if organization.is_some() && row.status == "pending" && account.is_none() {
            let Some(sign_in) = hosted::read(&call.services, &row) else {
                return Ok(None);
            };
            if let (Some(_), Some(ends)) = (&sign_in.before, sign_in.ends) {
                hosted::record(tx, &scope, &row, ends).await?;
                return Ok(None);
            }
            if provider.is_some_and(|provider| provider.is_hosted()) {
                return Ok(None);
            }
        }
        match account {
            // Another connection has the same account, which it keeps.
            Some(account) if scope.is_in_use(tx, account).await? => return Ok(None),
            Some(_) => {}
            // Without one, all accounts of the app are ended, which others may have.
            None => {
                let others = r#"(item."status" IN ('connected', 'pending')
                    OR item."status" = 'error' AND item."providerRef" IS NOT NULL) LIMIT 1"#;
                if !scope.rows(tx, "1", others, &[]).await?.is_empty() {
                    return Ok(None);
                }
            }
        }
        // The provider is asked while the accounts are held: nobody can save one meanwhile that
        // is being ended.
        let Some(prepared) = prepared else {
            return Err(match snapshot {
                Some(snapshot) if ACTIVE_NAMES.contains(&snapshot.status.as_str()) => {
                    not_set_up(&row.connector)
                }
                _ => credentials_changed(),
            });
        };
        if !prepared.is_current(tx).await? {
            return Err(credentials_changed());
        }
        let provider = provider.ok_or_else(|| not_set_up(&row.connector))?;
        // Waiting for the lock took of the same time.
        let until = since + ENDS_BY;
        if until.saturating_duration_since(Instant::now()) < LEAST {
            return Err(Error::Busy);
        }
        let context = owner.context(Some(until));
        let ended = provider.revoke(&context, account.unwrap_or(&row.app)).await;
        let Err(unrevoked) = ended else {
            return Ok(None);
        };
        let failure = unrevoked.failure;
        let Some(account) = account else {
            return Err(failure.into());
        };
        if unrevoked.is_untouched || !is_unsure(&failure) {
            return Err(failure.into());
        }
        // It may be gone or not. The connection stays revoked, and a job makes sure.
        let leftover = Leftover {
            scope,
            account: Some(account.to_owned()),
        };
        leftover.record(tx, Timestamp::now()).await?;
        let message = "connections.revoke remote outcome uncertain; leaving local revoked";
        let fields = [
            ("connectionId", (*id).into()),
            ("connectorId", row.connector.as_str().into()),
        ];
        let log = &call.services.log;
        log.emit(Level::Warn, message, Some(&failure), &fields);
        Ok(Some(failure))
    }
}

pub async fn revoke(call: &Call, id: &str) -> Result<Value, Error> {
    let services = &call.services;
    let snapshot = managed_one(&call.db, &call.actor, id).await?;
    let organization = snapshot.as_ref().and_then(|row| row.organization.clone());
    let active = snapshot
        .as_ref()
        .filter(|row| ACTIVE_NAMES.contains(&row.status.as_str()));
    let prepared = match active.and_then(|row| Id::of(&row.connector)) {
        Some(connector) => {
            let prepared = services
                .apps
                .providers
                .prepare(services, &call.db, connector);
            Some(prepared.await?)
        }
        None => None,
    };
    let removal = Removal {
        call,
        owner: Owner::new(&call.actor, organization.as_deref()),
        id,
        prepared,
        snapshot,
    };
    let key = match &removal.snapshot {
        Some(row) => removal.scope(row).key(),
        None => format!("connection:{id}"),
    };
    let held = Held::begin(services, &call.db, &key, HELD).await?;
    let unsure = Box::pin(removal.run(&held.tx)).await?;
    held.commit().await?;
    if removal.snapshot.is_some() {
        announce(call, organization.as_deref());
    }
    match unsure {
        Some(failure) => Err(failure.into()),
        None => {
            let done = [("ok", Value::from(true))];
            Ok(done.into_iter().collect::<Object>().into())
        }
    }
}
