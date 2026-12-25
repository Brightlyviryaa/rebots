//! Leases: at most one process does a piece of work at a time. Mirrors `database/leases.ts`.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use rakazo_core::logging::{Level, Logger};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::error::Error;
use crate::query::{Queries, Scoped, Transaction};
use crate::value::Timestamp;

const BACKOFF: Duration = Duration::from_millis(250);
const LONGEST_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum LeaseError {
    /// Another process holds the lease on this key.
    Held(String),
    /// The lease on this key lapsed or went to somebody else.
    Lost(String),
    Database(Error),
}

impl std::fmt::Display for LeaseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held(key) => write!(formatter, "Another process holds the lease on {key}"),
            Self::Lost(key) => write!(formatter, "Lost the lease on {key}"),
            Self::Database(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for LeaseError {}

impl From<Error> for LeaseError {
    fn from(error: Error) -> Self {
        Self::Database(error)
    }
}

impl From<LeaseError> for Failure {
    fn from(error: LeaseError) -> Self {
        match error {
            LeaseError::Held(_) => Self::named("LeaseHeldError", error.to_string()),
            LeaseError::Lost(_) => Self::named("LeaseLostError", error.to_string()),
            LeaseError::Database(error) => error.into(),
        }
    }
}

/// What runs after each renewal. `false`, or a failure that outlasts the lease, loses it.
pub type OnRenew =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<bool, Failure>> + Send>> + Send + Sync>;

#[derive(Clone)]
struct Claim {
    db: Scoped,
    log: Logger,
    key: String,
    fence: i64,
    ttl: Duration,
}

fn float_millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

impl Claim {
    async fn renew(&self) -> Result<bool, Error> {
        let rows = self
            .db
            .rows(
                r#"UPDATE "leases"
                SET "expiresAt" = clock_timestamp() + $1 * interval '1 millisecond'
                WHERE "key" = $2 AND "fence" = $3 AND "expiresAt" > clock_timestamp()
                RETURNING 1"#,
                &[&float_millis(self.ttl), &self.key, &self.fence],
            )
            .await?;
        Ok(!rows.is_empty())
    }

    async fn release(&self) {
        let released = async {
            self.db
                .execute(
                    r#"DELETE FROM "leases" WHERE "key" = $1 AND "fence" = $2"#,
                    &[&self.key, &self.fence],
                )
                .await
                .map_err(Failure::from)
        };
        let label = format!("release lease {}", self.key);
        self.log.best_effort(&label, released).await;
    }

    async fn renew_and_tell(&self, on_renew: Option<&OnRenew>) -> Result<bool, Failure> {
        if !self.renew().await? {
            return Ok(false);
        }
        match on_renew {
            Some(on_renew) => on_renew().await,
            None => Ok(true),
        }
    }

    /// Renews for as long as it can. A renewal that fails is retried until the lease would lapse;
    /// the holder counts it lost a renewal interval before the database would, so it stops before
    /// another may start.
    async fn keep(self, mut kept_until: Instant, on_renew: Option<OnRenew>) {
        let every = self.ttl / 5;
        loop {
            tokio::time::sleep(every).await;
            let sent_at = Instant::now();
            let renewal = async {
                let mut backoff = BACKOFF;
                loop {
                    match self.renew_and_tell(on_renew.as_ref()).await {
                        Ok(renewed) => return renewed,
                        Err(error) => {
                            let fields = [("key", self.key.as_str().into())];
                            let message = "lease renewal failed";
                            self.log.emit(Level::Warn, message, Some(&error), &fields);
                        }
                    }
                    tokio::time::sleep(jittered(backoff)).await;
                    backoff = (backoff * 2).min(LONGEST_BACKOFF);
                }
            };
            match tokio::time::timeout_at(kept_until, renewal).await {
                Ok(true) => kept_until = sent_at + self.ttl - every,
                Ok(false) | Err(_) => return,
            }
        }
    }
}

/// Somewhere between half the wait and all of it, so processes do not retry in step.
fn jittered(wait: Duration) -> Duration {
    let share = f64::from(getrandom::u32().unwrap_or(u32::MAX)) / f64::from(u32::MAX);
    wait.mul_f64(1.0 - share / 2.0)
}

/// A lease this process holds. It is renewed until it is given back or dropped; dropped, it is
/// given back in the background, so the next holder can start at once. A process that dies leaves
/// it to lapse.
pub struct Lease {
    claim: Option<Claim>,
    lost: CancellationToken,
    keeper: Mutex<Option<JoinHandle<()>>>,
}

impl Lease {
    /// Takes the lease on `key`, or fails with `LeaseError::Held` at once. It outlives its last
    /// renewal by `ttl` and is renewed every fifth of that.
    pub async fn take(
        db: &Scoped,
        log: &Logger,
        key: &str,
        ttl: Duration,
        on_renew: Option<OnRenew>,
    ) -> Result<Self, LeaseError> {
        // The database set the expiry somewhere between sending the take and its answer, so the
        // lease is only known to last from when the take was sent.
        let mut taken_at = Instant::now();
        let row = db
            .first(
                r#"INSERT INTO "leases" ("key", "fence", "expiresAt")
                VALUES ($1, nextval('leases_fence_seq'), clock_timestamp() + $2 * interval '1 millisecond')
                ON CONFLICT ("key") DO UPDATE
                  SET "fence" = EXCLUDED."fence", "expiresAt" = EXCLUDED."expiresAt"
                  WHERE "leases"."expiresAt" <= clock_timestamp()
                RETURNING "fence""#,
                &[&key, &float_millis(ttl)],
            )
            .await?
            .ok_or_else(|| LeaseError::Held(key.to_owned()))?;
        let claim = Claim {
            db: db.clone(),
            log: log.clone(),
            key: key.to_owned(),
            fence: row.try_get(0).map_err(Error::from)?,
            ttl,
        };
        let lease = Self {
            claim: Some(claim.clone()),
            lost: CancellationToken::new(),
            keeper: Mutex::new(None),
        };
        // A slow answer leaves too little of that to rely on: renewing proves the lease is still
        // held and counts from now, and a lease that lapsed meanwhile starts no work.
        if taken_at.elapsed() > ttl / 5 {
            let confirmed_at = Instant::now();
            // Not knowing is not holding: dropped here, the lease is given back.
            if !claim.renew().await? {
                return Err(LeaseError::Lost(key.to_owned()));
            }
            taken_at = confirmed_at;
        }
        let (lost, kept_until) = (lease.lost.clone(), taken_at + ttl - ttl / 5);
        *hold(&lease.keeper) = Some(tokio::spawn(async move {
            claim.keep(kept_until, on_renew).await;
            lost.cancel();
        }));
        Ok(lease)
    }

    pub fn key(&self) -> &str {
        self.claim.as_ref().map_or("", |claim| claim.key.as_str())
    }

    /// Higher than every earlier holder's of the key. Pass it to `assert_held` to guard a write.
    pub fn fence(&self) -> i64 {
        self.claim.as_ref().map_or(0, |claim| claim.fence)
    }

    /// Resolves once the lease is lost or cannot be renewed in time.
    pub async fn lost(&self) {
        self.lost.cancelled().await;
    }

    /// Runs work for as long as the lease lasts. Once it is lost the work is dropped where it is.
    pub async fn run<T>(&self, work: impl Future<Output = T>) -> Result<T, LeaseError> {
        tokio::select! {
            biased;
            () = self.lost() => Err(LeaseError::Lost(self.key().to_owned())),
            done = work => Ok(done),
        }
    }

    fn stop_renewing(&self) {
        if let Some(keeper) = hold(&self.keeper).take() {
            keeper.abort();
        }
    }

    /// Gives the lease back and waits until that is done.
    pub async fn release(mut self) {
        self.stop_renewing();
        if let Some(claim) = self.claim.take() {
            claim.release().await;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.stop_renewing();
        let Some(claim) = self.claim.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { claim.release().await });
        }
    }
}

/// Locks the lease row until the transaction ends, so no other process takes it before the
/// transaction's writes commit. Fails with `LeaseError::Lost` once another holder has it, or when
/// it lasts no longer than `at_least`.
pub async fn assert_held(
    transaction: &Transaction,
    key: &str,
    fence: i64,
    at_least: Duration,
) -> Result<(), LeaseError> {
    let rows = transaction
        .rows(
            r#"SELECT 1 FROM "leases"
            WHERE "key" = $1 AND "fence" = $2
              AND "expiresAt" > clock_timestamp() + $3 * interval '1 millisecond'
            FOR SHARE"#,
            &[&key, &fence, &float_millis(at_least)],
        )
        .await?;
    if rows.is_empty() {
        return Err(LeaseError::Lost(key.to_owned()));
    }
    Ok(())
}

/// Which of `keys` some process holds now, without taking any, with when each lapses unless its
/// holder renews it.
pub async fn held(db: &impl Queries, keys: &[String]) -> Result<HashMap<String, Timestamp>, Error> {
    if keys.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = db
        .rows(
            r#"SELECT "key", "expiresAt" FROM "leases"
            WHERE "key" = ANY($1) AND "expiresAt" > clock_timestamp()"#,
            &[&keys],
        )
        .await?;
    rows.iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
        .collect()
}
