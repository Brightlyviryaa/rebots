//! One process's view of database outages. Mirrors `database/database-outage.ts`.

use std::sync::Mutex;
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use serde_json::Value;
use tokio::time::Instant;

use crate::error::Error;

/// How often a long or flapping outage may log again.
const LOG_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// How long work that has to land, such as ending a run, waits out a database failover.
pub const FAILOVER_WAIT: Duration = Duration::from_secs(90);
const LONGEST_RETRY_WAIT: Duration = Duration::from_secs(5);

/// Bounded backoff for reconnecting to a database that is out of connections or unavailable.
pub fn capacity_backoff(attempt: u32) -> Duration {
    Duration::from_millis(200 << attempt.min(8)).min(Duration::from_secs(30))
}

#[derive(Default)]
struct State {
    /// When the outage started and when its latest failure was.
    outage: Option<(Instant, Instant)>,
    query_succeeded_at: Option<Instant>,
    failures: u64,
    logged: bool,
    last_logged_at: Option<Instant>,
}

/// Work that finds the database unavailable reports it here instead of logging it: the first
/// failure of an outage logs one error with its cause, a long outage logs a warning with its
/// failure count at most every few minutes, and the first success after it logs one info line. A
/// database dropping in and out within that interval logs nothing more. Recurring work asks
/// `ready` before each pass, so it backs off while it lasts.
pub struct Outage {
    log: Logger,
    state: Mutex<State>,
}

fn millis(duration: Duration) -> Value {
    Value::from(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}

impl Outage {
    pub fn new(log: Logger) -> Self {
        Self {
            log,
            state: Mutex::default(),
        }
    }

    /// Whether the last database work this process reported failed because it was unavailable.
    pub fn unavailable(&self) -> bool {
        hold(&self.state).outage.is_some()
    }

    /// Records a failure of work in `source`. Returns false, and records nothing, when the error
    /// is not the database being unavailable: the caller handles it as before.
    pub fn failed(&self, error: &Error, source: &str) -> bool {
        if !error.is_unavailable() {
            return false;
        }
        let now = Instant::now();
        let (failures, started, again) = {
            let mut state = hold(&self.state);
            state.failures += 1;
            state.query_succeeded_at = None;
            let started = state.outage.map_or(now, |(started, _)| started);
            state.outage = Some((started, now));
            if state
                .last_logged_at
                .is_some_and(|at| now.duration_since(at) < LOG_INTERVAL)
            {
                return true;
            }
            state.last_logged_at = Some(now);
            let again = std::mem::replace(&mut state.logged, true);
            (state.failures, started, again)
        };
        if again {
            let fields = [
                ("outage.failures", failures.into()),
                ("outage.ms", millis(now.duration_since(started))),
            ];
            self.log.warn("database still unavailable", &fields);
        } else {
            self.log.error(
                "database unavailable; backing off",
                &Failure::from(error.clone()),
                &[("outage.source", source.into())],
            );
        }
        true
    }

    /// Records database work that went through, which ends an outage.
    pub fn succeeded(&self) {
        let ended = {
            let mut state = hold(&self.state);
            let Some((started, _)) = state.outage.take() else {
                return;
            };
            let failures = std::mem::take(&mut state.failures);
            std::mem::take(&mut state.logged).then_some((started, failures))
        };
        if let Some((started, failures)) = ended {
            let fields = [
                ("outage.failures", failures.into()),
                ("outage.ms", millis(started.elapsed())),
            ];
            self.log.info("database available again", &fields);
        }
    }

    /// Records a statement completing, without ending an outage.
    pub fn query_succeeded(&self) {
        hold(&self.state).query_succeeded_at = Some(Instant::now());
    }

    /// Whether a statement succeeded within this time and after the latest outage failure.
    pub fn recently_succeeded(&self, within: Duration) -> bool {
        let state = hold(&self.state);
        state.outage.is_none()
            && state
                .query_succeeded_at
                .is_some_and(|at| at.elapsed() < within)
    }

    /// Whether a recurring pass may run. During an outage each wait after a failure is as long as
    /// the outage has lasted, between `least` and `most`, so attempts thin out exponentially.
    pub fn ready(&self, least: Duration, most: Duration) -> bool {
        let Some((started, last_failure)) = hold(&self.state).outage else {
            return true;
        };
        let wait = last_failure.duration_since(started).max(least).min(most);
        last_failure.elapsed() >= wait
    }

    /// Runs work and, while it fails because the database is unavailable, runs it again with
    /// backoff for up to `wait`. Only for work that is safe to repeat, such as a write fenced by a
    /// run's lease. The outage logs once for everybody; any other error is returned at once.
    pub async fn wait_out<T, F>(
        &self,
        source: &str,
        wait: Duration,
        mut work: impl FnMut() -> F,
    ) -> Result<T, Error>
    where
        F: Future<Output = Result<T, Error>>,
    {
        let deadline = Instant::now() + wait;
        let mut attempt = 0;
        loop {
            let error = match work().await {
                Ok(value) => {
                    self.succeeded();
                    return Ok(value);
                }
                Err(error) => error,
            };
            if Instant::now() >= deadline || !self.failed(&error, source) {
                return Err(error);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            tokio::time::sleep(left.min(LONGEST_RETRY_WAIT).min(capacity_backoff(attempt))).await;
            if Instant::now() >= deadline {
                return Err(error);
            }
            attempt += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn recorder() -> (Outage, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log = Logger::to_sink("rakazo-test", move |line| {
            let event: Value = serde_json::from_str(line).unwrap();
            hold(&sink).push(event["message"].as_str().unwrap().to_owned());
        });
        (Outage::new(log), lines)
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_is_logged_once_and_thins_out_attempts() {
        let (outage, lines) = recorder();
        let second = Duration::from_secs(1);
        assert!(!outage.failed(&Error::TransactionExpired, "job"));
        for _ in 0..3 {
            assert!(outage.failed(&Error::CheckoutTimeout, "job"));
            tokio::time::advance(4 * second).await;
        }
        assert!(!outage.ready(second, 60 * second));
        tokio::time::advance(4 * second).await;
        assert!(outage.ready(second, 60 * second));
        tokio::time::advance(LOG_INTERVAL).await;
        assert!(outage.failed(&Error::CheckoutTimeout, "job"));
        outage.succeeded();
        outage.succeeded();
        assert!(outage.ready(second, second));
        assert_eq!(
            *hold(&lines),
            [
                "database unavailable; backing off",
                "database still unavailable",
                "database available again"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn waits_out_a_failover_but_not_wrong_work() {
        let (outage, _) = recorder();
        let mut tries = 0;
        let waited = outage.wait_out("job", FAILOVER_WAIT, || {
            tries += 1;
            let outcome = if tries < 5 {
                Err(Error::CheckoutTimeout)
            } else {
                Ok(tries)
            };
            async move { outcome }
        });
        assert_eq!(waited.await, Ok(5));
        let started = Instant::now();
        let never = outage.wait_out("job", FAILOVER_WAIT, || async {
            Err::<(), _>(Error::CheckoutTimeout)
        });
        assert_eq!(never.await, Err(Error::CheckoutTimeout));
        assert!(started.elapsed() <= FAILOVER_WAIT + Duration::from_millis(1));
        let wrong = outage.wait_out("job", FAILOVER_WAIT, || async {
            Err::<(), _>(Error::TransactionExpired)
        });
        assert_eq!(wrong.await, Err(Error::TransactionExpired));
    }
}
