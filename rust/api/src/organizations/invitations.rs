//! Invitations to an organization, as its managers and the people invited see them. Mirrors the
//! invitation half of `packages/db/src/spaces/organization-members.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::query::{Options, Queries, Scoped, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};
use uuid::Uuid;

use super::{GUEST, Role, domains, live, manage, role};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::invites::LASTS;

/// How many pending invitations an organization has at once.
const MAX_PENDING: usize = 50;

/// One answer for unknown, expired, cancelled and used invitations, so none can be told apart.
pub fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "This invitation is invalid or has expired").into()
}

fn refused(message: &str, code: &'static str) -> Error {
    let refused = ClientError::new(Kind::Forbidden, message);
    refused.with_code(code).into()
}

pub fn unproven() -> Error {
    let message = "Verify your email address to accept this invitation";
    refused(message, "EMAIL_NOT_VERIFIED")
}

pub fn already_member() -> Error {
    let refused = ClientError::new(Kind::Conflict, "They are already a member");
    refused.with_code("ALREADY_MEMBER").into()
}

/// The page that accepts an invitation, for sharing by hand.
pub fn url(call: &Call, invitation: &str) -> String {
    call.services.site.page(&format!("/join/{invitation}"))
}

/// Invites an address, in place of the invitation it has. Answers the new one's id. Emailing it
/// stays with the TypeScript API, and so do the daily limits on that.
pub async fn create(
    call: &Call,
    db: &Scoped,
    organization: &str,
    email: &str,
) -> Result<String, Error> {
    let user_id = &call.actor.user_id;
    let email = trim(email).to_lowercase();
    let id = Uuid::new_v4().to_string();
    retry_conflicts(|| async {
        let tx = db.begin(Options::default()).await?;
        manage(&tx, organization, user_id).await?;
        let sql = r#"SELECT 1 FROM "member" JOIN "user" AS person ON person."id" = member."userId"
            WHERE member."organizationId" = $1 AND member."role" <> $2 AND lower(person."email") = lower($3) LIMIT 1"#;
        let params: [&dyn Param; 3] = [&organization, &GUEST, &email];
        if tx.first(sql, &params).await?.is_some() {
            return Err(already_member());
        }
        let sql = r#"SELECT "allowedDomains" FROM "organization" WHERE "id" = $1"#;
        let row = tx.first(sql, &[&organization]).await?;
        let allowed: Vec<String> = row.ok_or(Error::Missing)?.try_get(0)?;
        if !domains::allow(&allowed, &email) {
            return Err(domains::not_invitable());
        }
        let now = Timestamp::now();
        let sql = r#"SELECT "email" FROM "invitation"
            WHERE "organizationId" = $1 AND "status" = 'pending' AND "expiresAt" > $2"#;
        let rows = tx.rows(sql, &[&organization, &now]).await?;
        let mut pending = false;
        for row in &rows {
            pending |= row.try_get::<_, &str>(0)? == email;
        }
        if !pending && rows.len() >= MAX_PENDING {
            let message = "Too many pending invitations; cancel some or wait for them to expire";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        let sql = r#"UPDATE "invitation" SET "status" = 'canceled'
            WHERE "organizationId" = $1 AND "email" = $2 AND "status" = 'pending'"#;
        tx.execute(sql, &[&organization, &email]).await?;
        let sql = r#"INSERT INTO "invitation" ("id", "organizationId", "email", "role", "status", "expiresAt", "createdAt", "inviterId")
            VALUES ($1, $2, $3, 'member', 'pending', $4, $5, $6)"#;
        let expires_at = Timestamp(now.0 + LASTS);
        let params: [&dyn Param; 6] =
            [&id, &organization, &email, &expires_at, &now, user_id];
        tx.execute(sql, &params).await?;
        tx.commit().await?;
        Ok(())
    })
    .await?;
    Ok(id)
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
        return Err(unproven());
    }
    let allowed: Vec<String> = row.try_get(5)?;
    if !domains::allow(&allowed, &email) {
        return Err(domains::not_joinable());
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
