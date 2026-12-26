//! What a sign-in leaves at its provider that no connection has. It is ended at once, and a job
//! recorded before does it where that fails. Mirrors the removals in
//! `packages/adapters/src/integrations/connection-cleanup.ts`, and `removeLeftoverAuthorization` in
//! `apps/api/src/integrations/connection-flows.ts`.

use std::time::Duration;

use rakazo_connectors::Provider;
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, trim};
use rakazo_core::logging::Level;
use rakazo_db::query::{Scoped, Transaction};
use rakazo_db::value::Timestamp;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::owner::{ACTIVE, Owner, Scope};
use crate::jobs::{self, Job};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How long a removal may ask the provider, short of its transaction's end.
const ATTEMPT: Duration = Duration::from_secs(45);
/// How long one waits for whoever holds the accounts, before it leaves them to that one.
const WAIT: Duration = Duration::from_secs(2);
/// When the job runs if nothing more is heard of the attempt: after both, and a margin.
const BACKUP: Duration = Duration::from_secs(2 + 45 + 15);
/// An authorization nobody ends stays valid, so that the job outlasts a long outage: with the
/// queue's pauses these are about a month.
pub const TRIES: i16 = 125;

pub fn later(delay: Duration) -> Timestamp {
    let delay = i64::try_from(delay.as_millis()).unwrap_or(i64::MAX);
    Timestamp(Timestamp::now().0.saturating_add(delay))
}

pub fn backup() -> Timestamp {
    later(BACKUP)
}

/// How an attempt ended. Only what is done needs no other one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It is gone, or was never there.
    Done,
    /// Someone else holds the accounts.
    Busy,
    /// The accounts may be those of a sign-in that is not finished yet.
    Undecided,
}

impl Outcome {
    /// When to try again, if at all.
    pub fn next(self) -> Option<Timestamp> {
        let delay = match self {
            Self::Done => return None,
            Self::Busy => Duration::from_secs(15),
            // As long as someone may need who is signing in.
            Self::Undecided => Duration::from_secs(10 * 60),
        };
        Some(later(delay))
    }
}

/// An account or a sign-in, or without one all accounts of the app that no connection has.
pub struct Leftover {
    pub scope: Scope,
    pub account: Option<String>,
}

impl Owner {
    /// What jobs about their connections begin with.
    pub fn told(&self) -> Map<String, Value> {
        let mut told = Map::new();
        told.insert("spaceId".into(), self.space.as_str().into());
        told.insert("userId".into(), self.user.as_str().into());
        if let Some(organization) = &self.organization {
            told.insert("organizationId".into(), organization.as_str().into());
        }
        told
    }
}

impl Leftover {
    /// What a sign-in begun as `state` leaves if no connection gets it, where that can be ended.
    pub fn of(provider: &Provider, scope: &Scope, state: &str) -> Option<Self> {
        let state = trim(state);
        let is_app = state == scope.app;
        if state.is_empty() || (is_app && !provider.sweeps()) {
            return None;
        }
        // The app's name says no single account.
        Some(Self {
            scope: scope.clone(),
            account: (!is_app).then(|| state.to_owned()),
        })
    }

    fn key(&self) -> String {
        let Self {
            scope:
                Scope {
                    owner,
                    connector,
                    app,
                },
            account,
        } = self;
        match &owner.organization {
            Some(organization) => {
                let of = json_text(&json!([organization, connector, app, account]));
                format!("connection.organization-cleanup:{of}")
            }
            None => {
                let of = json_text(&json!([owner.space, owner.user, connector, app, account]));
                format!("connection.cleanup:{of}")
            }
        }
    }

    /// Asks for the job that ends it, or moves the one that waits.
    pub async fn record(&self, tx: &Transaction, at: Timestamp) -> Result<(), Error> {
        let Scope {
            owner,
            connector,
            app,
        } = &self.scope;
        let mut payload = owner.told();
        payload.insert("connectorId".into(), connector.as_str().into());
        payload.insert("provider".into(), app.as_str().into());
        if let Some(account) = &self.account {
            payload.insert("ref".into(), account.as_str().into());
        }
        // Workers of older releases must not take an organization's account for a member's.
        let name = match owner.organization {
            Some(_) => "connection.organization-cleanup",
            None => "connection.cleanup",
        };
        let key = self.key();
        let mut job = Job::new(name, payload, &key, at);
        job.attempts = Some(TRIES);
        Ok(jobs::enqueue(tx, job).await?)
    }

    pub async fn record_alone(&self, db: &Scoped, at: Timestamp) -> Result<(), Error> {
        let tx = db.begin(Default::default()).await?;
        self.record(&tx, at).await?;
        Ok(tx.commit().await?)
    }

    /// Ends it, unless an active connection has it. Whoever calls this holds the lock of its scope.
    pub async fn end(
        &self,
        tx: &Transaction,
        provider: &Provider,
        until: Option<Instant>,
    ) -> Result<Outcome, Error> {
        let context = self.scope.owner.context(until);
        let app = self.scope.app.as_str();
        let Some(account) = &self.account else {
            if !provider.sweeps() {
                return Ok(Outcome::Done);
            }
            let Some(kept) = self.kept(tx).await? else {
                return Ok(Outcome::Undecided);
            };
            provider.sweep(&context, app, &kept).await?;
            return Ok(Outcome::Done);
        };
        if self.scope.is_in_use(tx, account).await? {
            return Ok(Outcome::Done);
        }
        // Without its sign-in, a page still open can make no account that nobody knows.
        if provider.cancels() {
            provider.cancel(&context, account).await?;
            return Ok(Outcome::Done);
        }
        let known = provider.account(&context, app, Some(account), &[]).await?;
        let Some(known) = known else {
            return Ok(Outcome::Done);
        };
        // A connection may have it by the name it got since.
        if known != *account && self.scope.is_in_use(tx, &known).await? {
            return Ok(Outcome::Done);
        }
        let revoked = provider.revoke(&context, &known).await;
        revoked.map_err(|unrevoked| unrevoked.failure)?;
        Ok(Outcome::Done)
    }

    /// The accounts that connections have, unless one may have an account that it does not name
    /// yet. One that failed without any names none, or it would keep its own leftover for ever.
    async fn kept(&self, tx: &Transaction) -> Result<Option<Vec<String>>, Error> {
        let columns = r#"item."provider", item."providerRef", item."status""#;
        let active = format!(r#"item."status" IN {ACTIVE}"#);
        let mut kept = Vec::new();
        for row in self.scope.rows(tx, columns, &active, &[]).await? {
            let account = row.try_get::<_, Option<&str>>(1)?.map(trim);
            let account = account.filter(|account| !account.is_empty());
            match account {
                None if row.try_get::<_, &str>(2)? == "error" => {}
                Some(account) if account != row.try_get::<_, &str>(0)? => {
                    kept.push(account.to_owned());
                }
                _ => return Ok(None),
            }
        }
        Ok(Some(kept))
    }

    /// Ends it as the job does, whose record goes with it. The job of all unknown accounts may be
    /// one that somebody else asked for meanwhile, so that it stays.
    async fn attempt(&self, call: &Call, provider: &Provider) -> Result<Outcome, Error> {
        let db = match self.scope.owner.organization {
            // The member may have left it meanwhile.
            Some(_) => call
                .services
                .db
                .system("end what an organization's sign-in left at its provider"),
            None => call.db.clone(),
        };
        let held = match self.scope.begin(&call.services, &db, WAIT).await {
            Err(Error::Busy) => return Ok(Outcome::Busy),
            held => held?,
        };
        if !self.scope.try_lock(&held.tx).await? {
            return Ok(Outcome::Busy);
        }
        let until = Some(Instant::now() + ATTEMPT);
        let outcome = self.end(&held.tx, provider, until).await?;
        if outcome == Outcome::Done && self.account.is_some() {
            jobs::cancel(&held.tx, &self.key()).await?;
        }
        held.commit().await?;
        Ok(outcome)
    }

    /// Ends what a sign-in left. The job does it if this cannot, so that whoever calls this only
    /// has to say what went wrong for them.
    pub async fn remove(&self, call: &Call, provider: &Provider, is_recorded: bool) {
        let log = &call.services.log;
        let mut told = vec![
            ("connectorId", self.scope.connector.as_str().into()),
            ("provider", self.scope.app.as_str().into()),
        ];
        if let Some(account) = &self.account {
            told.push(("providerRef", account.as_str().into()));
        }
        let record = async |at| {
            let recorded = self.record_alone(&call.db, at).await;
            let Err(error) = recorded else {
                return true;
            };
            let message = "connections.begin could not record its leftover cleanup";
            log.emit(Level::Warn, message, Some(&error.into_failure()), &told);
            false
        };
        let is_recorded = is_recorded || record(backup()).await;
        let next = match self.attempt(call, provider).await {
            Ok(outcome) => outcome.next(),
            Err(error) => {
                let message = "connections.begin leftover cleanup failed; retrying";
                log.emit(Level::Warn, message, Some(&error.into_failure()), &told);
                Some(Timestamp::now())
            }
        };
        let Some(next) = next else {
            return;
        };
        if record(next).await || is_recorded {
            return;
        }
        let Owner { space, user, .. } = &self.scope.owner;
        let mut fields = vec![
            ("spaceId", space.as_str().into()),
            ("userId", user.as_str().into()),
        ];
        fields.extend(told.iter().cloned());
        let message = "connections.begin leftover cleanup has no backup job; remove the authorization at the provider by hand";
        log.emit(Level::Error, message, None, &fields);
    }
}

/// Whether the provider may have ended the account although it did not say so.
pub fn is_unsure(failure: &Failure) -> bool {
    let message = failure.message.to_lowercase();
    let signs = [
        "timeout",
        "timed out",
        "aborted",
        "network",
        "econnreset",
        "econnrefused",
        "fetch failed",
    ];
    failure.is(rakazo_core::fetch::LATE) || signs.iter().any(|sign| message.contains(sign))
}
