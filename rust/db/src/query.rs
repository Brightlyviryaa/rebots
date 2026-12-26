//! Statements and transactions, each in the scope it was given.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rakazo_core::random;
use tokio::time::Instant;
use tokio_postgres::Row;

use crate::error::Error;
use crate::pool::{Held, Pool, QUERY_TIMEOUT};
use crate::scope::{Scope, Settings};
use crate::value::Param;

/// What a transaction may take in all, unless its work says otherwise. Prisma's default.
const TRANSACTION: Duration = Duration::from_secs(5);
/// For transactions that lock the thread row before writing run state: snapshot reads hold it for
/// up to 15 seconds, and waiting for it counts.
pub const THREAD_LOCK_TRANSACTION: Duration = Duration::from_secs(20);
const ATTEMPTS: u32 = 3;
/// The longest wait before the second attempt. The one before the third is up to twice as long.
const MOMENT: Duration = Duration::from_millis(50);

/// Where statements can run: a scope, each on its own, or a transaction, all or none of them.
pub trait Queries: Send + Sync {
    fn rows(
        &self,
        sql: &str,
        params: &[&dyn Param],
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send;

    /// Gives the number of rows the statement changed.
    fn execute(
        &self,
        sql: &str,
        params: &[&dyn Param],
    ) -> impl Future<Output = Result<u64, Error>> + Send;

    fn first(
        &self,
        sql: &str,
        params: &[&dyn Param],
    ) -> impl Future<Output = Result<Option<Row>, Error>> + Send {
        async { Ok(self.rows(sql, params).await?.into_iter().next()) }
    }
}

/// A failure of work that may have changed nothing.
pub trait Retryable {
    /// Whether the work lost a conflict with other work, which changed nothing. A transaction that
    /// found no connection never started, so it can run again too.
    fn can_run_again(&self) -> bool;
}

impl Retryable for Error {
    fn can_run_again(&self) -> bool {
        self.is_conflict() || *self == Self::CheckoutTimeout
    }
}

/// Runs work again when it lost a conflict, a moment later: work that lost to the same other work
/// would otherwise meet again.
pub async fn retry_conflicts<T, E, F>(mut work: impl FnMut() -> F) -> Result<T, E>
where
    E: Retryable,
    F: Future<Output = Result<T, E>>,
{
    for attempt in 1..ATTEMPTS {
        match work().await {
            Err(error) if error.can_run_again() => {}
            outcome => return outcome,
        }
        let [chance] = random::bytes().unwrap_or_default();
        let moment = MOMENT * attempt * u32::from(chance) / u32::from(u8::MAX);
        tokio::time::sleep(moment).await;
    }
    work().await
}

/// The database as one scope sees it.
#[derive(Clone)]
pub struct Scoped {
    pub(crate) pool: Arc<Pool>,
    pub(crate) scope: Arc<Scope>,
}

/// Runs a lone statement again when it lost a deadlock. Boxed, so work with many statements stays
/// small on the stack.
macro_rules! lone {
    ($self:ident, $run:ident, $sql:ident, $params:ident) => {
        Box::pin(async move {
            let mut attempt = 1;
            loop {
                let held = $self.pool.checkout(&$self.scope).await?;
                match held.$run($sql, $params, QUERY_TIMEOUT).await {
                    Err(error) if error.is_conflict() && attempt < ATTEMPTS => attempt += 1,
                    outcome => break outcome,
                }
            }
        })
        .await
    };
}

impl Queries for Scoped {
    async fn rows(&self, sql: &str, params: &[&dyn Param]) -> Result<Vec<Row>, Error> {
        lone!(self, rows, sql, params)
    }

    async fn execute(&self, sql: &str, params: &[&dyn Param]) -> Result<u64, Error> {
        lone!(self, execute, sql, params)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// How long the transaction may take in all, waiting for locks included.
    pub budget: Duration,
    pub isolation: Isolation,
}

/// What a transaction sees of others that commit while it is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Isolation {
    /// Everything, from its next statement on.
    #[default]
    ReadCommitted,
    /// Nothing: every statement reads the same moment.
    RepeatableRead,
    /// Nothing, and it fails rather than commit what no order of the transactions could have made.
    Serializable,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            budget: TRANSACTION,
            isolation: Isolation::default(),
        }
    }
}

impl Scoped {
    /// Opens a transaction. Dropped without `commit`, it is rolled back.
    pub async fn begin(&self, options: Options) -> Result<Transaction, Error> {
        let held = Box::pin(self.pool.checkout(&self.scope)).await?;
        let isolation = match options.isolation {
            Isolation::ReadCommitted => "",
            Isolation::RepeatableRead => " ISOLATION LEVEL REPEATABLE READ",
            Isolation::Serializable => " ISOLATION LEVEL SERIALIZABLE",
        };
        // The server ends the transaction itself when its work stalls between statements, so
        // locks are never held by work that is waiting for something else.
        let budget = options.budget.as_millis().max(1);
        let begin =
            format!("BEGIN{isolation}; SET LOCAL idle_in_transaction_session_timeout = {budget}");
        let transaction = Transaction {
            held: Some(held),
            deadline: Instant::now() + options.budget,
            elsewhere: AtomicBool::new(false),
            spoiled: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            system: matches!(*self.scope, Scope::System { .. }),
            pool: self.pool.clone(),
        };
        Box::pin(transaction.held()?.batch(&begin, options.budget)).await?;
        Ok(transaction)
    }

    /// Begins a transaction that asks a provider for something while it holds what no other process
    /// may change meanwhile. Whoever waits for that gives up after a while.
    pub async fn begin_renewal(&self) -> Result<Transaction, Error> {
        let options = Options {
            budget: Duration::from_secs(60),
            ..Options::default()
        };
        let transaction = self.begin(options).await?;
        let sql = "SELECT set_config('lock_timeout', '10000ms', true)";
        transaction.rows(sql, &[]).await?;
        Ok(transaction)
    }
}

pub struct Transaction {
    held: Option<Held>,
    deadline: Instant,
    /// Whether a step reaches every row in a transaction that does not.
    elsewhere: AtomicBool,
    /// Whether such a step ended without going back, so nothing may run in it any more.
    spoiled: AtomicBool,
    /// Whether a statement was refused, after which Postgres only ever rolls back.
    failed: AtomicBool,
    system: bool,
    pool: Arc<Pool>,
}

impl Transaction {
    fn held(&self) -> Result<&Held, Error> {
        self.held.as_ref().ok_or(Error::Closed)
    }

    fn ready(&self) -> Result<Duration, Error> {
        if self.spoiled.load(Ordering::Relaxed) {
            return Err(Error::ScopeLeft);
        }
        self.left()
    }

    fn left(&self) -> Result<Duration, Error> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(Error::TransactionExpired)
        } else {
            Ok(left)
        }
    }

    /// The server closes the connection of a transaction that stalled, which says no more than
    /// that the connection ended.
    fn told<T>(&self, outcome: Result<T, Error>) -> Result<T, Error> {
        if outcome.is_err() {
            self.failed.store(true, Ordering::Relaxed);
        }
        match outcome {
            Err(Error::QueryTimeout) => Err(Error::TransactionExpired),
            Err(Error::Connection { .. }) if self.left().is_err() => Err(Error::TransactionExpired),
            Err(Error::Refused { code, .. }) if code == "25P03" => Err(Error::TransactionExpired),
            outcome => outcome,
        }
    }

    pub async fn commit(mut self) -> Result<(), Error> {
        self.left()?;
        if self.elsewhere.load(Ordering::Relaxed) || self.spoiled.load(Ordering::Relaxed) {
            return Err(Error::ScopeLeft);
        }
        // Postgres answers this commit too, by rolling back.
        if self.failed.load(Ordering::Relaxed) {
            return Err(Error::TransactionFailed);
        }
        // An answer that does not come leaves open whether the changes are in, so it is waited for
        // longer than the rest.
        let committed = Box::pin(self.held()?.batch("COMMIT", QUERY_TIMEOUT)).await;
        // A refused commit has rolled back already.
        drop(self.held.take());
        committed
    }

    /// Lets the statements of one step reach every row, in a transaction a tenant opened. The
    /// reason is for whoever reads the call. Call `restore` when the step is done: a transaction
    /// whose step ended early refuses to go on.
    pub async fn elevate(&self, reason: &'static str) -> Result<Elevated<'_>, Error> {
        if self.system || self.elsewhere.load(Ordering::Relaxed) {
            return Ok(Elevated {
                transaction: self,
                previous: None,
            });
        }
        let row = self
            .first(
                "SELECT COALESCE(current_setting('app.rls_bypass', true), 'off'), COALESCE(current_setting('app.rls_bypass_key', true), '')",
                &[],
            )
            .await?
            .ok_or_else(|| Error::Mismatch("the session has no settings".into()))?;
        let previous = (row.try_get(0)?, row.try_get(1)?);
        self.elsewhere.store(true, Ordering::Relaxed);
        // Until the step holds its way back, an early end must not leave the bypass on.
        let elevated = Elevated {
            transaction: self,
            previous: Some(previous),
        };
        let scope = Scope::system(reason);
        let [_, _, bypass, key] = Settings::of(&scope, self.pool.bypass()).0;
        self.set_bypass(bypass, key).await?;
        Ok(elevated)
    }

    async fn set_bypass(&self, bypass: &str, key: &str) -> Result<(), Error> {
        self.rows(
            "SELECT set_config('app.rls_bypass', $1, true), set_config('app.rls_bypass_key', $2, true)",
            &[&bypass, &key],
        )
        .await?;
        Ok(())
    }
}

impl Queries for Transaction {
    async fn rows(&self, sql: &str, params: &[&dyn Param]) -> Result<Vec<Row>, Error> {
        let left = self.ready()?;
        self.told(Box::pin(self.held()?.rows(sql, params, left)).await)
    }

    async fn execute(&self, sql: &str, params: &[&dyn Param]) -> Result<u64, Error> {
        let left = self.ready()?;
        self.told(Box::pin(self.held()?.execute(sql, params, left)).await)
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            held.roll_back();
        }
    }
}

/// A step of a transaction that reaches every row.
pub struct Elevated<'a> {
    transaction: &'a Transaction,
    /// What to go back to; nothing when an outer step or the transaction itself reaches every row.
    previous: Option<(String, String)>,
}

impl Deref for Elevated<'_> {
    type Target = Transaction;

    fn deref(&self) -> &Transaction {
        self.transaction
    }
}

impl Elevated<'_> {
    pub async fn restore(mut self) -> Result<(), Error> {
        if let Some((bypass, key)) = &self.previous {
            self.transaction.set_bypass(bypass, key).await?;
            self.transaction.elsewhere.store(false, Ordering::Relaxed);
            self.previous = None;
        }
        Ok(())
    }
}

impl Drop for Elevated<'_> {
    fn drop(&mut self) {
        if self.previous.is_some() {
            self.transaction.spoiled.store(true, Ordering::Relaxed);
        }
    }
}
