//! Reads what a provider lists, one read of each at a time. Mirrors the first half of
//! `provider-logins-sync.ts`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::FutureExt;
use futures_util::future::Shared;
use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::locks::hold;
use rakazo_core::logging::{Level, enrich, inherit};
use rakazo_db::error::Error as DatabaseError;
use rakazo_db::lease::{Lease, LeaseError};
use rakazo_db::value::Timestamp;
use tokio::sync::oneshot;

use super::gateway::{Pairing, Reason};
use super::kept::{Catalog, Connection, usable};
use super::{changed, turn};
use crate::rpc::Call;
use crate::rpc::error::Error;

const UNREACHABLE: &str = "The provider didn't answer. Check that it is running and paired.";
const CODE: &str = "PROVIDER_UNREACHABLE";

/// Why a provider's list was not read.
#[derive(Clone)]
pub enum Failed {
    /// It gave no answer that could be used, which the log says already.
    Unreachable(Reason),
    /// Another process was reading it all the while.
    Busy(Failure),
    Database(DatabaseError),
    Other(Failure),
}

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        match error {
            Error::Database(error) => Self::Database(error),
            error => Self::Other(error.into_failure()),
        }
    }
}

impl From<LeaseError> for Failed {
    fn from(error: LeaseError) -> Self {
        match error {
            LeaseError::Database(error) => Self::Database(error),
            LeaseError::Held(_) => Self::Busy(error.into()),
            LeaseError::Lost(_) => Self::Other(error.into()),
        }
    }
}

impl Failed {
    /// What the member is told, who asked for just this.
    pub fn into_error(self) -> Error {
        match self {
            Self::Unreachable(_) => {
                // The log says it once.
                enrich("error.expected", true);
                let error = ClientError::new(Kind::ServiceUnavailable, UNREACHABLE);
                error.with_code(CODE).into()
            }
            Self::Database(error) => error.into(),
            Self::Busy(failure) | Self::Other(failure) => failure.into(),
        }
    }

    pub fn into_failure(self) -> Failure {
        match self {
            Self::Unreachable(_) => Failure::named("ProviderUnreachableError", UNREACHABLE)
                .with_code(CODE)
                .with_status(503),
            Self::Database(error) => error.into(),
            Self::Busy(failure) | Self::Other(failure) => failure,
        }
    }
}

type Outcome = Result<Arc<Catalog>, Failed>;
type Running = Shared<oneshot::Receiver<Outcome>>;
type Key = (String, String);

/// The reads under way here, each by its member and connection.
#[derive(Default)]
pub struct Reads(Mutex<HashMap<Key, Running>>);

/// Ends an entry of the reads under way, however its read ends.
struct Entry {
    call: Call,
    key: Key,
}

impl Drop for Entry {
    fn drop(&mut self) {
        hold(&self.call.services.logins.reads.0).remove(&self.key);
    }
}

/// Asks the provider what it has, or waits for the read of it that is under way. A read goes on
/// when nobody waits for it any more.
pub fn read(call: &Call, connection: &Connection) -> impl Future<Output = Outcome> + Send + use<> {
    let key = (call.actor.user_id.clone(), connection.id.clone());
    let mut reads = hold(&call.services.logins.reads.0);
    let running = match reads.get(&key) {
        Some(running) => running.clone(),
        None => {
            let (told, running) = oneshot::channel();
            let running = running.shared();
            reads.insert(key.clone(), running.clone());
            let entry = Entry {
                call: call.clone(),
                key,
            };
            let connection = connection.clone();
            let work = async move {
                let outcome = attempt(&entry.call, &connection).await;
                drop(entry);
                let _ = told.send(outcome);
            };
            call.services.signals.tasks.spawn(inherit(work));
            running
        }
    };
    drop(reads);
    running.map(|told| {
        told.unwrap_or_else(|_| {
            Err(Failed::Other(Failure::new(
                "The provider's list was not read",
            )))
        })
    })
}

async fn attempt(call: &Call, connection: &Connection) -> Outcome {
    let started = Timestamp::now();
    let (user, id) = (&call.actor.user_id, &connection.id);
    let key = format!("credential-provider-catalog:{user}:{id}");
    let read = async {
        let lease = turn(call, &key).await?;
        let read = lease.run(ask(call, connection, started, &lease)).await;
        lease.release().await;
        read?
    };
    let outcome = read.await.map(Arc::new);
    if let Err(failed) = &outcome {
        // Never what the provider answered.
        let (reason, failure) = match failed {
            Failed::Unreachable(reason) => (reason.name(), Some(failed.clone().into_failure())),
            Failed::Busy(_) => ("busy", None),
            _ => ("unknown", None),
        };
        let fields = [
            ("connectionId", id.as_str().into()),
            ("reason", reason.into()),
        ];
        let message = "credential provider catalog failed";
        let log = &call.services.log;
        log.emit(Level::Warn, message, failure.as_ref(), &fields);
    }
    outcome
}

async fn ask(
    call: &Call,
    connection: &Connection,
    started: Timestamp,
    lease: &Lease,
) -> Result<Catalog, Failed> {
    // Another process may have read it while this one waited.
    if let Some(saved) = connection.catalog(call).await?
        && let Some(synced) = saved.synced.as_deref().and_then(instant)
        && synced >= started.0
    {
        return Ok(saved);
    }
    let services = &call.services;
    let Some(key) = connection.key() else {
        return Err(Failed::Other(Failure::named(
            "CredentialProviderError",
            "Credential provider not_allowed",
        )));
    };
    let pairing = Pairing {
        connection: &connection.id,
        user: &call.actor.user_id,
        origin: &connection.origin,
        key: &key,
    };
    let listed = pairing.list(services).await.and_then(|text| {
        let list = js::parse_json::<Value>(&text).ok();
        let list = list.and_then(|list| usable(&services.contract, &list));
        list.ok_or(Reason::Invalid)
    });
    match listed {
        Ok(listed) => {
            let catalog = connection.listed(call, listed, lease).await?;
            changed(call);
            Ok(catalog)
        }
        Err(reason) => {
            // Kept for every process, so that one that is down is not asked again by each.
            let missed = async {
                let missed = connection.missed(call, lease).await;
                missed.map_err(Error::into_failure)
            };
            let label = "save failed provider read";
            services.log.best_effort(label, missed).await;
            Err(Failed::Unreachable(reason))
        }
    }
}
