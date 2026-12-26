//! Connections to Postgres and the scope each one is lent out with. Mirrors the pools of
//! `database/client.ts` and the checkout of `database/row-security.ts`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deadpool::managed::{
    Manager, Metrics, Object, Pool as Managed, PoolError, QueueMode, RecycleError, RecycleResult,
};
use postgres_types::ToSql;
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio_postgres::{Client, Config, Row};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::error::Error;
use crate::scope::{BypassKey, Scope, Settings};
use crate::value::{Bound, Param};

const CHECKOUT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_ATTEMPTS: u32 = 8;
const SLOW_CHECKOUT: Duration = Duration::from_secs(1);
const SATURATION_REPORT_INTERVAL: Duration = Duration::from_secs(10);
/// How long asking the server to give up on a statement, or rolling back, may take before its
/// connection is closed instead.
const CLEAN_UP: Duration = Duration::from_secs(5);
/// Probe a quiet connection after 10 seconds instead of the system's default of hours, so one a
/// failover cut without closing it is found dead soon instead of hanging the work that holds it.
const KEEPALIVE: Duration = Duration::from_secs(10);
/// A statement that never answers is on a connection that died with it. Longer than the longest
/// transaction any work may hold, so it only ends statements no server is running any more.
pub(crate) const QUERY_TIMEOUT: Duration = Duration::from_secs(330);

/// The settings the row-level security policies read. `false` keeps them for the whole session.
/// Those policies make Postgres expect more work than there is. Compiling a query for that takes
/// a second where running it takes a few milliseconds, so it is not to.
const SET_SESSION: &str = "SELECT set_config('jit', 'off', false), set_config('app.space_id', $1, false), set_config('app.user_id', $2, false), set_config('app.rls_bypass', $3, false), set_config('app.rls_bypass_key', $4, false), set_config('app.vault_access_version', '1', false)";

/// One session with the server.
pub(crate) struct Connection {
    pub client: Client,
    driver: JoinHandle<()>,
    /// The settings the session has, once they are known to be set.
    applied: Option<[String; 4]>,
    /// How long opening it took, until its first use is reported.
    opened_in: Option<Duration>,
    returned_at: Instant,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Closes the socket. The driver would otherwise wait for an answer still on its way.
        self.driver.abort();
    }
}

pub(crate) struct Opener {
    config: Config,
    tls: MakeRustlsConnect,
}

impl Manager for Opener {
    type Type = Connection;
    type Error = Error;

    async fn create(&self) -> Result<Connection, Error> {
        let started = Instant::now();
        let (client, connection) = self.config.connect(self.tls.clone()).await?;
        // A connection that ends says so to whoever uses it next.
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Connection {
            client,
            driver,
            applied: None,
            opened_in: Some(started.elapsed()),
            returned_at: Instant::now(),
        })
    }

    async fn recycle(&self, connection: &mut Connection, _: &Metrics) -> RecycleResult<Error> {
        if connection.client.is_closed() {
            return Err(RecycleError::message("the server closed the connection"));
        }
        Ok(())
    }
}

/// What a pool is for and how large it may get.
pub(crate) struct Shape {
    pub name: Option<String>,
    pub size: usize,
    /// Close a connection nobody used for this long. Without it they stay open: reopening them on
    /// the next burst is how a tight Postgres runs out of connections.
    pub idle: Option<Duration>,
    /// Say where a slow checkout spent its time.
    pub detailed: bool,
}

pub(crate) type OnSuccess = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Pool {
    managed: Managed<Opener>,
    shape: Shape,
    bypass: BypassKey,
    log: Logger,
    on_success: Option<OnSuccess>,
    reported_at: Mutex<Option<Instant>>,
    sweeper: Option<JoinHandle<()>>,
}

impl Drop for Pool {
    fn drop(&mut self) {
        if let Some(sweeper) = &self.sweeper {
            sweeper.abort();
        }
    }
}

/// Where one checkout spent its time.
#[derive(Default)]
struct Timing {
    acquire: Duration,
    /// How long opening the connection took, when it is a new one.
    opened_in: Option<Duration>,
    session: Duration,
    failure: Option<&'static str>,
}

fn millis(duration: Duration) -> Value {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Value::from((duration.as_secs_f64() * 1_000.0).round() as u64)
}

fn host_name() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

impl Pool {
    pub fn new(
        mut config: Config,
        tls: MakeRustlsConnect,
        bypass: BypassKey,
        shape: Shape,
        log: Logger,
        on_success: Option<OnSuccess>,
    ) -> Result<Arc<Self>, String> {
        if let Some(name) = &shape.name {
            config.application_name(name);
        }
        config.keepalives(true).keepalives_idle(KEEPALIVE);
        let managed = Managed::builder(Opener { config, tls })
            .max_size(shape.size)
            .queue_mode(QueueMode::Lifo)
            .build()
            .map_err(|error| error.to_string())?;
        let sweeper = shape.idle.map(|idle| {
            let weak = managed.weak();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep((idle / 2).max(Duration::from_millis(100))).await;
                    let Some(managed) = weak.upgrade() else {
                        return;
                    };
                    managed.retain(|connection, _| {
                        !connection.client.is_closed() && connection.returned_at.elapsed() < idle
                    });
                }
            })
        });
        Ok(Arc::new(Self {
            managed,
            shape,
            bypass,
            log,
            on_success,
            reported_at: Mutex::new(None),
            sweeper,
        }))
    }

    pub fn bypass(&self) -> &BypassKey {
        &self.bypass
    }

    pub fn close(&self) {
        self.managed.close();
    }

    fn succeeded(&self) {
        if let Some(on_success) = &self.on_success {
            on_success();
        }
    }

    async fn acquire(&self) -> Result<Object<Opener>, Error> {
        match tokio::time::timeout(CHECKOUT_TIMEOUT, self.managed.get()).await {
            Ok(Ok(object)) => Ok(object),
            Ok(Err(PoolError::Backend(error))) => Err(error),
            Ok(Err(PoolError::Closed)) => Err(Error::Closed),
            Ok(Err(other)) => Err(Error::Mismatch(other.to_string())),
            Err(_) => Err(Error::CheckoutTimeout),
        }
    }

    /// A connection, waiting for the server when it has none to give.
    async fn acquire_patiently(&self) -> Result<Object<Opener>, Error> {
        let mut attempt = 0;
        loop {
            match self.acquire().await {
                Err(error) if error.is_too_many_connections() && attempt + 1 < CONNECT_ATTEMPTS => {
                    let wait = Duration::from_millis(200 << attempt);
                    tokio::time::sleep(wait.min(Duration::from_secs(5))).await;
                    attempt += 1;
                }
                outcome => return outcome,
            }
        }
    }

    /// Lends a connection that reaches only the scope's rows. One only gets a round trip when its
    /// settings change.
    pub async fn checkout(self: &Arc<Self>, scope: &Scope) -> Result<Held, Error> {
        let started = Instant::now();
        let mut timing = Timing::default();
        let acquired = self.acquire_patiently().await;
        timing.acquire = started.elapsed();
        let mut object = match acquired {
            Ok(object) => object,
            Err(error) => {
                timing.failure = Some(match error {
                    Error::CheckoutTimeout => "pool_timeout",
                    _ => "acquire",
                });
                self.report(&timing);
                return Err(error);
            }
        };
        timing.opened_in = object.opened_in.take();
        let held = Held {
            object: Some(object),
            pool: self.clone(),
            broken: AtomicBool::new(false),
        };
        let applied = held.apply(scope).await;
        timing.session = started.elapsed().saturating_sub(timing.acquire);
        if applied.is_err() {
            timing.failure = Some("session");
        }
        self.report(&timing);
        applied
    }

    /// Warns about slow checkouts, at most once per interval.
    fn report(&self, timing: &Timing) {
        let waited = if self.shape.detailed {
            timing.acquire + timing.session
        } else {
            timing.acquire
        };
        if waited < SLOW_CHECKOUT {
            return;
        }
        {
            let mut reported_at = hold(&self.reported_at);
            if reported_at.is_some_and(|at| at.elapsed() < SATURATION_REPORT_INTERVAL) {
                return;
            }
            *reported_at = Some(Instant::now());
        }
        let status = self.managed.status();
        let mut fields = vec![
            ("db.pool.max", status.max_size.into()),
            ("db.pool.total", status.size.into()),
            ("db.pool.idle", status.available.into()),
            ("db.pool.waiting", status.waiting.into()),
            ("db.pool.wait_ms", millis(waited)),
        ];
        if let Some(name) = &self.shape.name {
            fields.insert(0, ("db.pool.name", name.as_str().into()));
        }
        if self.shape.detailed {
            fields.push(("db.pool.instance", host_name().into()));
            fields.push(("db.pool.acquire_ms", millis(timing.acquire)));
            if !matches!(timing.failure, Some("pool_timeout" | "acquire")) {
                let connect = timing.opened_in.unwrap_or_default();
                let kind = if timing.opened_in.is_some() {
                    "new"
                } else {
                    "reused"
                };
                let queue = timing.acquire.saturating_sub(connect);
                fields.push(("db.pool.connection", kind.into()));
                fields.push(("db.pool.queue_ms", millis(queue)));
                fields.push(("db.pool.connect_ms", millis(connect)));
                fields.push(("db.pool.session_ms", millis(timing.session)));
            }
            if let Some(failure) = timing.failure {
                fields.push(("db.pool.failure", failure.into()));
            }
        }
        self.log.warn("db.pool.saturated", &fields);
    }
}

/// A connection somebody uses. Dropped, it goes back to its pool, unless a statement on it was
/// abandoned: then the server is asked to stop it and the connection is closed, so nobody waits
/// behind work that nobody wants.
pub(crate) struct Held {
    object: Option<Object<Opener>>,
    pool: Arc<Pool>,
    broken: AtomicBool,
}

/// Marks the connection broken unless the statement on it got its answer.
struct Running<'a> {
    broken: &'a AtomicBool,
    answered: bool,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.broken.store(true, Ordering::Relaxed);
        }
    }
}

impl Held {
    fn client(&self) -> Result<&Client, Error> {
        if self.broken.load(Ordering::Relaxed) {
            return Err(Error::TransactionExpired);
        }
        let connection = self.object.as_deref().ok_or(Error::Closed)?;
        Ok(&connection.client)
    }

    async fn apply(mut self, scope: &Scope) -> Result<Self, Error> {
        let pool = self.pool.clone();
        let wanted = Settings::of(scope, &pool.bypass);
        let connection = self.object.as_deref_mut().ok_or(Error::Closed)?;
        if connection
            .applied
            .as_ref()
            .is_some_and(|own| own.iter().eq(wanted.0.iter()))
        {
            return Ok(self);
        }
        // Forget the old ones first: if this fails, nobody takes them for granted.
        connection.applied = None;
        let [space, user, bypass, key] = &wanted.0;
        let set = self
            .rows(SET_SESSION, &[space, user, bypass, key], QUERY_TIMEOUT)
            .await;
        if let Err(error) = set {
            self.broken.store(true, Ordering::Relaxed);
            return Err(error);
        }
        if let Some(connection) = self.object.as_deref_mut() {
            connection.applied = Some(wanted.0.map(str::to_owned));
        }
        Ok(self)
    }

    /// Runs one statement to its answer or its time limit.
    async fn answered<T>(
        &self,
        limit: Duration,
        statement: impl Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, Error> {
        let mut running = Running {
            broken: &self.broken,
            answered: false,
        };
        let outcome = tokio::time::timeout(limit, statement).await;
        running.answered = outcome.is_ok();
        Ok(outcome.map_err(|_| Error::QueryTimeout)??)
    }

    /// Every statement is sent without a name, as `pg` does. The server then keeps nothing that a
    /// migration running beside this release could make stale.
    pub async fn rows(
        &self,
        sql: &str,
        params: &[&dyn Param],
        limit: Duration,
    ) -> Result<Vec<Row>, Error> {
        let bound: Vec<_> = params
            .iter()
            .map(|param| (Bound(*param), param.kind()))
            .collect();
        let typed: Vec<_> = bound
            .iter()
            .map(|(value, kind)| (value as &(dyn ToSql + Sync), kind.clone()))
            .collect();
        let client = self.client()?;
        let rows = self
            .answered(limit, client.query_typed(sql, &typed))
            .await?;
        self.pool.succeeded();
        Ok(rows)
    }

    pub async fn execute(
        &self,
        sql: &str,
        params: &[&dyn Param],
        limit: Duration,
    ) -> Result<u64, Error> {
        let bound: Vec<_> = params
            .iter()
            .map(|param| (Bound(*param), param.kind()))
            .collect();
        let typed: Vec<_> = bound
            .iter()
            .map(|(value, kind)| (value as &(dyn ToSql + Sync), kind.clone()))
            .collect();
        let client = self.client()?;
        let count = self
            .answered(limit, client.execute_typed(sql, &typed))
            .await?;
        self.pool.succeeded();
        Ok(count)
    }

    /// Runs statements that take no values and give no rows.
    pub async fn batch(&self, sql: &str, limit: Duration) -> Result<(), Error> {
        let client = self.client()?;
        self.answered(limit, client.batch_execute(sql)).await
    }

    /// Ends the open transaction without its changes and gives the connection back. Until that is
    /// done nobody else gets it.
    pub fn roll_back(self) {
        if self.broken.load(Ordering::Relaxed) {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    if self.batch("ROLLBACK", CLEAN_UP).await.is_err() {
                        self.broken.store(true, Ordering::Relaxed);
                    }
                });
            }
            // Closing the connection makes the server roll back.
            Err(_) => self.broken.store(true, Ordering::Relaxed),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some(mut object) = self.object.take() else {
            return;
        };
        if !self.broken.load(Ordering::Relaxed) {
            object.returned_at = Instant::now();
            return;
        }
        let connection = Object::take(object);
        if connection.client.is_closed() {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let token = connection.client.cancel_token();
            let tls = self.pool.managed.manager().tls.clone();
            runtime.spawn(async move {
                let _ = tokio::time::timeout(CLEAN_UP, token.cancel_query(tls)).await;
                drop(connection);
            });
        }
    }
}
