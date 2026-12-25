//! Invitations to an organization, as its managers and the people invited see them. Mirrors the
//! invitation half of `packages/db/src/spaces/organization-members.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::query::{Options, Queries, Scoped};
use rakazo_db::value::Timestamp;

use super::{Role, domains, live, manage, role};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// One answer for unknown, expired, cancelled and used invitations, so none can be told apart.
pub fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "This invitation is invalid or has expired").into()
}

fn refused(message: &str, code: &'static str) -> Error {
    let refused = ClientError::new(Kind::Forbidden, message);
    refused.with_code(code).into()
}

/// Withdraws a pending invitation. Answers whether there was one.
pub async fn cancel(
    call: &Call,
    db: &Scoped,
    organization: &str,
    invitation: &str,
) -> Result<bool, Error> {
    let tx = db.begin(Options::default()).await?;
    manage(&tx, organization, &call.actor.user_id).await?;
    let sql = r#"UPDATE "invitation" SET "status" = 'canceled'
        WHERE "id" = $1 AND "organizationId" = $2 AND "status" = 'pending'"#;
    let cancelled = tx.execute(sql, &[&invitation, &organization]).await?;
    tx.commit().await?;
    Ok(cancelled > 0)
}

/// An invitation the signed-in person can accept.
pub struct Invitation {
    pub id: String,
    pub organization_id: String,
    pub role: Role,
    pub organization_name: String,
    pub inviter_name: String,
}

/// Finds an invitation for the person it was sent to. While the server sends email, they must have
/// proved they receive the address's mail; without it nobody can, and holding the link that only
/// the address was given stands in for the proof.
pub async fn find(call: &Call, db: &impl Queries, id: &str) -> Result<Invitation, Error> {
    let sql = format!(
        r#"SELECT sent."id", sent."organizationId", sent."role", sent."email", made."name", made."allowedDomains", inviter."name"
        FROM "invitation" AS sent JOIN "organization" AS made ON made."id" = sent."organizationId"
        JOIN "user" AS inviter ON inviter."id" = sent."inviterId"
        WHERE sent."id" = $1 AND sent."status" = 'pending' AND sent."expiresAt" > $2 AND {}"#,
        live(r#"made."id""#)
    );
    let row = db.first(&sql, &[&id, &Timestamp::now()]).await?;
    let row = row.ok_or_else(not_found)?;
    let sql = r#"SELECT "email", "emailVerified" FROM "user" WHERE "id" = $1"#;
    let person = db.first(sql, &[&call.actor.user_id]).await?;
    let person = person.ok_or(Error::Missing)?;
    let email = trim(person.try_get(0)?).to_lowercase();
    if email != row.try_get::<_, &str>(3)? {
        // Never names the address it went to: whoever holds the link may not own it.
        let message = "Sign in with the email address this invitation was sent to";
        return Err(refused(message, "INVITATION_EMAIL_MISMATCH"));
    }
    if call.services.site.sends_email && !person.try_get::<_, bool>(1)? {
        let message = "Verify your email address to accept this invitation";
        return Err(refused(message, "EMAIL_NOT_VERIFIED"));
    }
    let allowed: Vec<String> = row.try_get(5)?;
    if !domains::allow(&allowed, &email) {
        // Only the organization's managers learn which domains it allows.
        let message = "Your email domain is not allowed to join this organization";
        return Err(refused(message, "EMAIL_DOMAIN_NOT_ALLOWED"));
    }
    let stored: Option<&str> = row.try_get(2)?;
    Ok(Invitation {
        id: row.try_get(0)?,
        organization_id: row.try_get(1)?,
        role: role(stored.unwrap_or("member")),
        organization_name: row.try_get(4)?,
        inviter_name: row.try_get(6)?,
    })
}
