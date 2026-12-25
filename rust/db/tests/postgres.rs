//! Runs against the migrated database `RAKAZO_TEST_DATABASE_URL` names, through a login the
//! row-level security policies apply to. Without it these tests do nothing.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rakazo_core::logging::Logger;
use rakazo_db::error::Error;
use rakazo_db::lease::{Lease, LeaseError};
use rakazo_db::query::{Isolation, Options as Transactions, Queries, retry_conflicts};
use rakazo_db::{Database, Options, row_id};

fn quiet() -> Logger {
    Logger::to_sink("rakazo-test", |_| {})
}

fn database(pool_size: usize, name: &str) -> Option<Database> {
    let url = std::env::var("RAKAZO_TEST_DATABASE_URL").ok()?;
    let env = |name: &str| (name == "ENCRYPTION_KEY").then(|| "fixture-key".repeat(4));
    let options = Options {
        pool_size: Some(pool_size),
        application_name: Some(name.to_owned()),
        ..Options::default()
    };
    Some(Database::new(&url, &env, options, &quiet()).unwrap())
}

async fn number(db: &impl Queries, sql: &str) -> Result<i64, Error> {
    let row = db.first(sql, &[]).await?.unwrap();
    Ok(row.try_get(0)?)
}

/// Waits until something is so, for at most five seconds.
async fn until(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !check().await {
        assert!(started.elapsed() < Duration::from_secs(5), "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn abandoned_statements_stop_and_leave_the_pool_whole() {
    let Some(db) = database(2, "abandoned") else {
        return;
    };
    let system = db.system("test");
    for _ in 0..6 {
        let slow = system.execute("SELECT pg_sleep(30)", &[]);
        assert!(
            tokio::time::timeout(Duration::from_millis(60), slow)
                .await
                .is_err()
        );
    }
    let running = "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'abandoned' AND query LIKE '%pg_sleep(30)%' AND pid <> pg_backend_pid()";
    until("the statements go on", async || {
        number(&system, running).await == Ok(0)
    })
    .await;
    let connections = "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'abandoned'";
    assert!(number(&system, connections).await.unwrap() <= 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_statement_runs_in_the_scope_of_another() {
    let Some(db) = database(3, "scopes") else {
        return;
    };
    let work = (0..200).map(|turn| {
        let db = db.clone();
        tokio::spawn(async move {
            let (space, user) = (format!("space-{}", turn % 7), format!("user-{}", turn % 5));
            let own = db.tenant(space.as_str(), user.as_str());
            let sql = "SELECT current_setting('app.space_id') || '/' || current_setting('app.user_id') || '/' || current_setting('app.rls_bypass')";
            let expected = format!("{space}/{user}/off");
            if turn % 11 == 0 {
                // Work that is given up in a transaction with the bypass on.
                let transaction = own.begin(Transactions::default()).await.unwrap();
                let elevated = transaction.elevate("test").await.unwrap();
                let on: String = elevated.first(sql, &[]).await.unwrap().unwrap().get(0);
                assert_eq!(on, format!("{space}/{user}/on"));
                return;
            }
            let row = own.first(sql, &[]).await.unwrap().unwrap();
            assert_eq!(row.get::<_, String>(0), expected);
            if turn % 13 == 0 {
                let system = db.system("test").first(sql, &[]).await.unwrap().unwrap();
                assert_eq!(system.get::<_, String>(0), "//on");
            }
        })
    });
    for done in futures_util::future::join_all(work).await {
        done.unwrap();
    }
}

#[tokio::test]
async fn a_step_that_ended_early_ends_its_transaction() {
    let Some(db) = database(1, "elevated") else {
        return;
    };
    let tenant = db.tenant("none", "none");
    let transaction = tenant.begin(Transactions::default()).await.unwrap();
    drop(transaction.elevate("test").await.unwrap());
    assert_eq!(
        number(&transaction, "SELECT 1::int8").await,
        Err(Error::ScopeLeft)
    );
    assert_eq!(transaction.commit().await, Err(Error::ScopeLeft));

    // A refused statement leaves nothing to commit, which Postgres itself does not say.
    let transaction = tenant.begin(Transactions::default()).await.unwrap();
    assert!(number(&transaction, "SELECT 1/0::int8").await.is_err());
    assert_eq!(transaction.commit().await, Err(Error::TransactionFailed));
    assert_eq!(number(&tenant, "SELECT 1::int8").await, Ok(1));
}

#[tokio::test]
async fn conflicts_run_again() {
    let Some(db) = database(2, "conflicts") else {
        return;
    };
    let system = db.system("test");
    let key = row_id::create().unwrap();
    let insert =
        r#"INSERT INTO leases (key, fence, "expiresAt") VALUES ($1, 0, now() - interval '1 day')"#;
    system.execute(insert, &[&key]).await.unwrap();
    let runs = AtomicU32::new(0);
    let add = || async {
        runs.fetch_add(1, Ordering::Relaxed);
        let transaction = system
            .begin(Transactions {
                isolation: Isolation::Serializable,
                ..Transactions::default()
            })
            .await?;
        let read = "SELECT fence FROM leases WHERE key = $1";
        let fence: i64 = transaction.first(read, &[&key]).await?.unwrap().get(0);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let write = "UPDATE leases SET fence = $2 WHERE key = $1";
        transaction.execute(write, &[&key, &(fence + 1)]).await?;
        transaction.commit().await
    };
    let (one, two) = tokio::join!(retry_conflicts(add), retry_conflicts(add));
    assert_eq!((one, two), (Ok(()), Ok(())));
    assert_eq!(runs.load(Ordering::Relaxed), 3);
    let remove = "DELETE FROM leases WHERE key = $1 AND fence = 2";
    assert_eq!(system.execute(remove, &[&key]).await, Ok(1));
}

#[tokio::test]
async fn a_dropped_lease_is_given_back_and_a_refused_renewal_loses_it() {
    let Some(db) = database(2, "leases") else {
        return;
    };
    let system = db.system("test");
    let key = row_id::create().unwrap();
    let ttl = Duration::from_millis(500);
    let log = quiet();
    let take = |ttl, on_renew| Lease::take(&system, &log, &key, ttl, on_renew);
    let first = take(Duration::from_secs(60), None).await.unwrap();
    assert!(matches!(
        take(ttl, None).await.map(drop),
        Err(LeaseError::Held(_))
    ));
    drop(first);
    until("the lease stays", async || take(ttl, None).await.is_ok()).await;

    until("the lease stays", async || {
        let Ok(lease) = take(ttl, Some(Arc::new(|| Box::pin(async { Ok(false) })))).await else {
            return false;
        };
        let work = lease.run(std::future::pending::<()>());
        let lost = tokio::time::timeout(ttl, work).await.unwrap();
        assert_eq!(lost, Err(LeaseError::Lost(key.clone())));
        true
    })
    .await;
}

#[tokio::test]
async fn content_keys_are_made_once_and_rolled_back_with_their_space() {
    let Some(db) = database(2, "keys") else {
        return;
    };
    let space = row_id::create().unwrap();
    let ring = db.vault().ring();
    let keys = futures_util::future::join_all((0..20).map(|_| ring.current(&space))).await;
    let first = keys[0].as_ref().unwrap();
    assert!(keys.iter().all(|key| key.as_ref().unwrap().id == first.id));

    // The key of a member or Space that is gone is not made.
    let gone = ring.current("user:nobody").await.unwrap_err();
    assert!(gone.is("VaultKeyOwnerGoneError"), "{gone}");
    let remove = r#"DELETE FROM space_keys WHERE "spaceId" = $1"#;
    assert_eq!(db.system("test").execute(remove, &[&space]).await, Ok(1));
}

#[tokio::test]
async fn a_full_pool_gives_up_and_a_closed_one_refuses() {
    let Some(db) = database(1, "full") else {
        return;
    };
    let system = db.system("test");
    let held = system
        .begin(Transactions {
            budget: Duration::from_secs(20),
            ..Transactions::default()
        })
        .await
        .unwrap();
    let started = Instant::now();
    let refused = number(&system, "SELECT 1::int8").await.unwrap_err();
    assert_eq!(refused, Error::CheckoutTimeout);
    assert!(refused.is_unavailable());
    assert!((9..12).contains(&started.elapsed().as_secs()));
    drop(held);
    assert_eq!(number(&system, "SELECT 1::int8").await, Ok(1));
    db.close();
    assert_eq!(number(&system, "SELECT 1::int8").await, Err(Error::Closed));
}
