//! What an account's own changes hold on to. Mirrors `packages/db/src/account/bootstrap-user.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Transaction};

use crate::organizations::lock;
use crate::rpc::error::Error;

/// Keeps the account from being deleted until the transaction ends, and refuses one that is.
pub async fn lock_setup(tx: &Transaction, user_id: &str) -> Result<(), Error> {
    lock(tx, &format!("account-setup:{user_id}")).await?;
    let sql = r#"SELECT 1 FROM "user" WHERE "id" = $1 AND NOT "accountTeardownStarted"
        AND NOT EXISTS (SELECT 1 FROM "leases" WHERE "key" = $2 AND "expiresAt" > clock_timestamp() FOR SHARE)
        FOR SHARE"#;
    let deletion = format!("account-deletion:{user_id}");
    if tx.first(sql, &[&user_id, &deletion]).await?.is_none() {
        let refused = ClientError::new(Kind::Conflict, "Your account is being deleted");
        return Err(refused.with_code("ACCOUNT_BEING_DELETED").into());
    }
    Ok(())
}
