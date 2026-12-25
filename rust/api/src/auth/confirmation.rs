//! Whether the person at the keyboard is the account's own. Mirrors
//! `apps/api/src/auth/identity-confirmation.ts` and the reading half of
//! `packages/auth/src/identity-confirmation.ts`.

use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

/// Guards what reveals sensitive data: this sign-in must have confirmed its identity within the
/// last few minutes, by password, emailed code or a fresh single sign-on.
pub async fn require(call: &Call) -> Result<(), Error> {
    let session = &call.session_id;
    let system = call.services.db.system("read a sign-in's identity proof");
    let sql = r#"SELECT DISTINCT ON ("identifier") "value", "expiresAt" FROM "verification"
        WHERE "identifier" IN ($1, $2) ORDER BY "identifier", "createdAt" DESC"#;
    let confirmed = format!("identity-confirmed-{session}");
    let signed_in = format!("oidc-reauth-{session}");
    for row in system.rows(sql, &[&confirmed, &signed_in]).await? {
        let until: Timestamp = row.try_get(1)?;
        if row.try_get::<_, &str>(0)? == call.actor.user_id && until > Timestamp::now() {
            return Ok(());
        }
    }
    Err(Refused::new("IDENTITY_CONFIRMATION_REQUIRED", 403, "Confirm it's you").into())
}
