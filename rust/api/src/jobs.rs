//! Background jobs, which commit or roll back with the change that asks for them. Mirrors the
//! writing half of `packages/adapters/src/runs/wakeups/wakeup.ts`.

use rakazo_db::error::Error;
use rakazo_db::query::{Queries, Transaction};

/// Takes back the job with this key, if it still waits.
pub async fn cancel(tx: &Transaction, key: &str) -> Result<(), Error> {
    tx.rows("SELECT graphile_worker.remove_job($1::text)", &[&key])
        .await?;
    Ok(())
}
