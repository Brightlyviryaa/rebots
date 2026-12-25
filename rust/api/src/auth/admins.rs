//! Who administers this server. Mirrors `apps/api/src/auth/admins.ts`.

use rakazo_db::query::Queries;

use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

/// Whether the account is one of the server's admins, with an address it has proved.
pub async fn is_admin(call: &Call) -> Result<bool, Error> {
    let sql = r#"SELECT "serverAdmin", "email" FROM "user" WHERE "id" = $1
        AND "emailVerified" AND "deactivatedAt" IS NULL AND NOT "accountTeardownStarted""#;
    let Some(row) = call.db.first(sql, &[&call.actor.user_id]).await? else {
        return Ok(false);
    };
    let email: String = row.try_get(1)?;
    let admins = &call.services.site.admins;
    Ok(row.try_get(0)? || admins.contains(&email.to_lowercase()))
}

pub async fn require_admin(call: &Call) -> Result<(), Error> {
    if is_admin(call).await? {
        Ok(())
    } else {
        Err(Refused::new("FORBIDDEN", 403, "Admins only").into())
    }
}
