//! Whose connections are meant, and what changes them one at a time. Mirrors the first half of
//! `packages/adapters/src/integrations/connection-cleanup.ts`.

use std::time::Duration;

use rakazo_connectors::Context;
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::value::Param;
use tokio::time::Instant;

use super::gate::Entered;
use crate::auth::session::Actor;
use crate::rpc::Services;
use crate::rpc::error::Error;

/// How long a transaction may take that asks a provider.
pub const HELD: Duration = Duration::from_secs(60);

/// Waits for whoever else does something with this name to it, until the transaction ends.
pub async fn lock(tx: &Transaction, name: &str, key: &str) -> Result<(), Error> {
    let sql = "SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))::text";
    tx.rows(sql, &[&name, &key]).await?;
    Ok(())
}

/// A member in a Space, or the organization in whose name they act.
#[derive(Clone)]
pub struct Owner {
    pub space: String,
    pub user: String,
    pub organization: Option<String>,
}

impl Owner {
    pub fn new(actor: &Actor, organization: Option<&str>) -> Self {
        Self {
            space: actor.space_id.clone(),
            user: actor.user_id.clone(),
            organization: organization.map(str::to_owned),
        }
    }

    /// Holds for a connection `item` of theirs. The parameters `$1` and `$2` are what `params` says.
    pub fn owns(&self) -> &'static str {
        match self.organization {
            Some(_) => {
                r#"item."organizationId" = $1 AND item."spaceId" IS NULL AND item."userId" IS NOT DISTINCT FROM $2"#
            }
            None => r#"item."spaceId" = $1 AND item."userId" = $2"#,
        }
    }

    pub fn params(&self) -> (&str, Option<&str>) {
        match &self.organization {
            Some(organization) => (organization, None),
            None => (&self.space, Some(&self.user)),
        }
    }

    pub fn context(&self, until: Option<Instant>) -> Context {
        Context {
            space: self.space.clone(),
            user: self.user.clone(),
            organization: self.organization.clone(),
            until,
        }
    }
}

/// Someone's accounts of one app. An organization's app is the same however it is written.
#[derive(Clone)]
pub struct Scope {
    pub owner: Owner,
    pub connector: String,
    pub app: String,
}

/// A transaction that may ask a provider.
pub struct Held {
    pub tx: Transaction,
    _entered: Entered,
}

impl Held {
    /// Begins one once no other one about `key` runs in this process.
    pub async fn begin(
        services: &Services,
        db: &Scoped,
        key: &str,
        wait: Duration,
    ) -> Result<Self, Error> {
        let entered = services.apps.gate.enter(key, wait).await;
        let _entered = entered.ok_or(Error::Busy)?;
        let options = Options {
            budget: HELD,
            ..Options::default()
        };
        let tx = db.begin(options).await?;
        Ok(Self { tx, _entered })
    }

    pub async fn commit(self) -> Result<(), Error> {
        Ok(self.tx.commit().await?)
    }
}

/// Provider locks are taken in this name.
const LOCK: &str = "connection-provider";
/// A connection that may have an account.
pub const ACTIVE: &str = "('connected', 'pending', 'error')";

impl Scope {
    /// What the locks go by.
    pub fn key(&self) -> String {
        let Self {
            owner,
            connector,
            app,
        } = self;
        match &owner.organization {
            Some(organization) => {
                format!(
                    "organization:{organization}|provider:{}",
                    app.to_lowercase()
                )
            }
            None => format!(
                "space:{}|user:{}|connector:{connector}|provider:{app}",
                owner.space, owner.user
            ),
        }
    }

    /// Holds for a connection `item` in it. The parameters up to `$4` are what `rows` gives.
    pub fn holds(&self) -> String {
        let app = match self.owner.organization {
            Some(_) => r#"lower(item."provider") = lower($4)"#,
            None => r#"item."provider" = $4"#,
        };
        let owns = self.owner.owns();
        format!(r#"{owns} AND item."connectorId" = $3 AND {app}"#)
    }

    /// The connections in it that also meet `condition`, whose parameters begin at `$5`.
    pub async fn rows(
        &self,
        tx: &Transaction,
        columns: &str,
        condition: &str,
        more: &[&dyn Param],
    ) -> Result<Vec<rakazo_db::Row>, Error> {
        let sql = format!(
            r#"SELECT {columns} FROM "connections" AS item WHERE {} AND {condition}"#,
            self.holds()
        );
        let (place, person) = self.owner.params();
        let own: [&dyn Param; 4] = [&place, &person, &self.connector, &self.app];
        let params: Vec<&dyn Param> = own.into_iter().chain(more.iter().copied()).collect();
        Ok(tx.rows(&sql, &params).await?)
    }

    pub async fn begin(
        &self,
        services: &Services,
        db: &Scoped,
        wait: Duration,
    ) -> Result<Held, Error> {
        Held::begin(services, db, &self.key(), wait).await
    }

    pub async fn lock(&self, tx: &Transaction) -> Result<(), Error> {
        lock(tx, LOCK, &self.key()).await
    }

    /// The same without waiting. False where someone else has it.
    pub async fn try_lock(&self, tx: &Transaction) -> Result<bool, Error> {
        let sql = "SELECT pg_try_advisory_xact_lock(hashtext($1), hashtext($2))";
        let row = tx.first(sql, &[&LOCK, &self.key()]).await?;
        Ok(row.ok_or(Error::Missing)?.try_get(0)?)
    }

    /// Whether an active connection has this account or sign-in. Whoever ends one asks this first,
    /// holding the lock under which connections get theirs.
    pub async fn is_in_use(&self, tx: &Transaction, account: &str) -> Result<bool, Error> {
        let condition = format!(r#"item."providerRef" = $5 AND item."status" IN {ACTIVE} LIMIT 1"#);
        let found = self.rows(tx, "1", &condition, &[&account]).await?;
        Ok(!found.is_empty())
    }
}
