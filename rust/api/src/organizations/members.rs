//! Who belongs to an organization, what they may spend, and what its managers change about that.
//! Mirrors `packages/db/src/spaces/organization-members.ts` and `billing/member-budget.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;

use super::{GUEST, Role, admin_required, domains, manage, member_role, role};
use crate::auth::audit::{Change, Place};
use crate::rpc::Call;
use crate::rpc::error::Error;

fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Member not found").into()
}

fn owner_stays() -> Error {
    let message = "The organization's owner cannot be removed or given another role";
    ClientError::new(Kind::BadRequest, message).into()
}

/// Credits are counted in millionths of a dollar.
#[allow(clippy::cast_precision_loss)]
fn dollars(micros: i64) -> f64 {
    -micros as f64 / 1_000_000.0
}

/// What each member used this month, in UTC, of the organization's credits and keys.
struct Usage {
    figures: HashMap<String, Object>,
    settled: HashMap<String, f64>,
    reserved: HashMap<String, f64>,
}

const FIGURES: [&str; 6] = [
    "calls",
    "tokens",
    "missingTokens",
    "measuredUsd",
    "estimatedUsd",
    "unpriced",
];

impl Usage {
    async fn load(db: &Scoped, organization: &str) -> Result<Self, Error> {
        let now = Timestamp::now();
        let sql = r#"SELECT usage."userId", count(*)::float8,
                coalesce(sum(usage."totalTokens"), 0)::float8,
                (count(*) FILTER (WHERE usage."totalTokens" IS NULL))::float8,
                coalesce(sum(usage."costUsd") FILTER (WHERE measured), 0)::float8,
                coalesce(sum(usage."costUsd") FILTER (WHERE NOT measured), 0)::float8,
                (count(*) FILTER (WHERE usage."costUsd" IS NULL))::float8
            FROM "usage_records" AS usage JOIN "spaces" AS space ON space."id" = usage."spaceId"
            CROSS JOIN LATERAL (SELECT coalesce(usage."costSource" IN
                ('provider-reported', 'deployment-tariff', 'free-endpoint', 'provider-rejection'), false) AS measured) AS source
            WHERE space."organizationId" = $1 AND usage."fundingSource" = 'customer'
                AND usage."createdAt" >= date_trunc('month', $2::timestamp)
                AND usage."createdAt" < date_trunc('month', $2::timestamp) + interval '1 month'
            GROUP BY usage."userId""#;
        let mut figures = HashMap::new();
        for row in db.rows(sql, &[&organization, &now]).await? {
            let mut own = Object::new();
            for (index, name) in (1..).zip(FIGURES) {
                own.insert(name, row.try_get::<_, f64>(index)?);
            }
            figures.insert(row.try_get(0)?, own);
        }
        let sql = r#"SELECT "userId", "pending", sum("amountMicros")::int8 FROM "model_credit_entries"
            WHERE "organizationId" = $1 AND "callId" IS NOT NULL AND "userId" <> ''
                AND "createdAt" >= date_trunc('month', $2::timestamp)
                AND "createdAt" < date_trunc('month', $2::timestamp) + interval '1 month'
            GROUP BY "userId", "pending""#;
        let (mut settled, mut reserved) = (HashMap::new(), HashMap::new());
        for row in db.rows(sql, &[&organization, &now]).await? {
            let spent = if row.try_get(1)? {
                &mut reserved
            } else {
                &mut settled
            };
            spent.insert(row.try_get(0)?, dollars(row.try_get(2)?));
        }
        Ok(Self {
            figures,
            settled,
            reserved,
        })
    }

    fn of(&self, user_id: &str, budget: Option<i32>, editable: bool) -> Object {
        let spent = |by: &HashMap<String, f64>| by.get(user_id).copied().unwrap_or_default();
        let nothing = || FIGURES.map(|name| (name, 0)).into_iter().collect();
        let mut shown = self.figures.get(user_id).cloned().unwrap_or_else(nothing);
        shown.insert("settledUsd", spent(&self.settled));
        shown.insert("reservedUsd", spent(&self.reserved));
        shown.insert("budgetCents", budget);
        shown.insert("editable", editable);
        shown
    }
}

/// An invitation somebody can still accept.
pub struct Pending {
    pub id: String,
    pub email: String,
    pub expires_at: Timestamp,
}

pub struct Listed {
    pub members: Vec<Object>,
    /// Empty for someone who cannot manage members, as guests are left out for them.
    pub invitations: Vec<Pending>,
    pub can_manage: bool,
    pub allowed_domains: Vec<String>,
}

/// The members with their owner first, for one of them.
pub async fn listed(db: &Scoped, organization: &str, viewer: &str) -> Result<Listed, Error> {
    let own = member_role(db, organization, viewer).await?;
    let own = own.ok_or(Error::Missing)?;
    let can_manage = own != Role::Member;
    let sql = r#"SELECT member."userId", member."role", member."monthlyCreditBudgetCents", person."name", person."email", person."image"
        FROM "member" JOIN "user" AS person ON person."id" = member."userId"
        WHERE member."organizationId" = $1 AND ($2 OR member."role" <> $3)
        ORDER BY member."createdAt", member."id""#;
    let params: [&dyn Param; 3] = [&organization, &can_manage, &GUEST];
    let rows = db.rows(sql, &params).await?;
    let sql = r#"SELECT "allowedDomains" FROM "organization" WHERE "id" = $1"#;
    let row = db.first(sql, &[&organization]).await?;
    let allowed_domains = row.ok_or(Error::Missing)?.try_get(0)?;
    let mut invitations = Vec::new();
    let mut usage = None;
    if can_manage {
        let sql = r#"SELECT "id", "email", "expiresAt" FROM "invitation"
            WHERE "organizationId" = $1 AND "status" = 'pending' AND "expiresAt" > $2 ORDER BY "createdAt""#;
        for row in db.rows(sql, &[&organization, &Timestamp::now()]).await? {
            invitations.push(Pending {
                id: row.try_get(0)?,
                email: row.try_get(1)?,
                expires_at: row.try_get(2)?,
            });
        }
        usage = Some(Usage::load(db, organization).await?);
    }
    let mut members = Vec::with_capacity(rows.len());
    for row in &rows {
        let user_id: String = row.try_get(0)?;
        let stored: &str = row.try_get(1)?;
        let (guest, role) = (stored == GUEST, role(stored));
        let manageable = can_manage && role != Role::Owner && user_id != viewer;
        let mut shown: Object = [
            ("name", Value::from(row.try_get::<_, String>(3)?)),
            ("email", row.try_get::<_, String>(4)?.into()),
            ("image", row.try_get::<_, Option<String>>(5)?.into()),
            ("role", role.name().into()),
            ("manageable", manageable.into()),
            // Removing a guest again also finishes a removal that stopped part way.
            ("roleChangeable", (manageable && !guest).into()),
        ]
        .into_iter()
        .collect();
        if guest {
            shown.insert("guest", true);
        } else if let Some(usage) = &usage {
            let editable = own == Role::Owner || manageable;
            shown.insert(
                "monthlyUsage",
                usage.of(&user_id, row.try_get(2)?, editable),
            );
        }
        shown.insert("userId", user_id);
        let rank = match role {
            _ if guest => 3,
            Role::Owner => 0,
            Role::Admin => 1,
            Role::Member => 2,
        };
        members.push((rank, shown));
    }
    members.sort_by_key(|(rank, _)| *rank);
    Ok(Listed {
        members: members.into_iter().map(|(_, shown)| shown).collect(),
        invitations,
        can_manage,
        allowed_domains,
    })
}

/// Limits what a member may spend of the organization's credits each month.
pub async fn set_budget(
    call: &Call,
    db: &Scoped,
    organization: &str,
    member: &str,
    cents: Option<i32>,
) -> Result<(), Error> {
    let user_id = &call.actor.user_id;
    let tx = db.begin(Options::default()).await?;
    let own = manage(&tx, organization, user_id).await?;
    let target = member_role(&tx, organization, member).await?;
    let target = target.ok_or_else(not_found)?;
    if own != Role::Owner && (target == Role::Owner || user_id == member) {
        let message = "Only the owner can change this budget";
        return Err(ClientError::new(Kind::Forbidden, message).into());
    }
    // The wallet's lock: a charge checked against the old budget is recorded before the new one.
    let sql = r#"SELECT 1 FROM "model_credit_accounts" WHERE "organizationId" = $1 FOR UPDATE"#;
    tx.rows(sql, &[&organization]).await?;
    let sql = r#"UPDATE "member" SET "monthlyCreditBudgetCents" = $3 WHERE "organizationId" = $1 AND "userId" = $2"#;
    tx.execute(sql, &[&organization, &member, &cents]).await?;
    let change = Change {
        action: "organization.member.budget_changed",
        place: Place::Organization(organization),
        target: Some(("user", member)),
        label: None,
        metadata: json!({ "budgetCents": cents }),
    };
    change.append(&tx, user_id, &call.caller).await?;
    tx.commit().await?;
    Ok(())
}

/// Makes a member an admin or an admin a member. Answers their address and the role they had.
pub async fn set_role(
    call: &Call,
    db: &Scoped,
    organization: &str,
    member: &str,
    next: &str,
) -> Result<(String, Role), Error> {
    let tx = db.begin(Options::default()).await?;
    manage(&tx, organization, &call.actor.user_id).await?;
    let before = member_role(&tx, organization, member).await?;
    let before = before.ok_or_else(not_found)?;
    if before == Role::Owner {
        return Err(owner_stays());
    }
    let sql = r#"UPDATE "member" SET "role" = $3 WHERE "organizationId" = $1 AND "userId" = $2
        RETURNING (SELECT "email" FROM "user" WHERE "id" = $2)"#;
    let row = tx.first(sql, &[&organization, &member, &next]).await?;
    let email = row.ok_or(Error::Missing)?.try_get(0)?;
    if next == "member" {
        cancel_invitations_by(&tx, organization, member).await?;
    }
    tx.commit().await?;
    Ok((email, before))
}

/// The first step of removing someone, before any of their Spaces changes hands: they become a
/// guest at once, who cannot create Spaces there, be added to others, or spend its credits. Leaving
/// their Spaces finishes it. A removal that stopped part way is finished by asking again, which
/// finds them a guest.
pub async fn revoke(db: &Scoped, organization: &str, member: &str, by: &str) -> Result<(), Error> {
    let tx = db.begin(Options::default()).await?;
    manage(&tx, organization, by).await?;
    if member == by {
        return Err(admin_required().into());
    }
    let sql = r#"SELECT "role" FROM "member" WHERE "organizationId" = $1 AND "userId" = $2"#;
    let row = tx.first(sql, &[&organization, &member]).await?;
    if role(row.ok_or_else(not_found)?.try_get(0)?) == Role::Owner {
        return Err(owner_stays());
    }
    // Written only once, or asking again would disturb the departures that have begun.
    let sql = r#"UPDATE "member" SET "role" = $3 WHERE "organizationId" = $1 AND "userId" = $2 AND "role" <> $3"#;
    tx.execute(sql, &[&organization, &member, &GUEST]).await?;
    cancel_invitations_by(&tx, organization, member).await?;
    // Nor can an invitation they got before bring them back.
    let sql = r#"SELECT "email" FROM "user" WHERE "id" = $1"#;
    if let Some(row) = tx.first(sql, &[&member]).await? {
        let email = trim(row.try_get(0)?).to_lowercase();
        let sql = r#"UPDATE "invitation" SET "status" = 'canceled'
            WHERE "organizationId" = $1 AND "email" = $2 AND "status" = 'pending'"#;
        tx.execute(sql, &[&organization, &email]).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Someone who can no longer invite leaves no invitation of theirs open.
async fn cancel_invitations_by(
    tx: &Transaction,
    organization: &str,
    member: &str,
) -> Result<(), Error> {
    let sql = r#"UPDATE "invitation" SET "status" = 'canceled'
        WHERE "organizationId" = $1 AND "inviterId" = $2 AND "status" = 'pending'"#;
    tx.execute(sql, &[&organization, &member]).await?;
    Ok(())
}

fn invalid_domain(message: String) -> Error {
    let refused = ClientError::new(Kind::BadRequest, message);
    refused.with_code("INVALID_ALLOWED_DOMAIN").into()
}

/// Adds or removes one domain of those new members may come from. People who already belong stay,
/// and an invitation to an address outside the list is refused when it is opened. Answers the
/// domains now, and whether they changed.
pub async fn change_domain(
    call: &Call,
    db: &Scoped,
    organization: &str,
    given: &str,
    add: bool,
) -> Result<(Vec<String>, bool), Error> {
    let user_id = &call.actor.user_id;
    let domain = match domains::normalized(given) {
        Some(domain) => domain,
        None if add => return Err(invalid_domain("Enter a domain such as example.com".into())),
        // A stored value that would not pass today's rules can still be removed.
        None => trim(given).to_lowercase(),
    };
    let tx = db.begin(Options::default()).await?;
    manage(&tx, organization, user_id).await?;
    let sql = r#"SELECT "allowedDomains" FROM "organization" WHERE "id" = $1"#;
    let row = tx.first(sql, &[&organization]).await?;
    let mut allowed: Vec<String> = row.ok_or(Error::Missing)?.try_get(0)?;
    if allowed.contains(&domain) == add {
        tx.commit().await?;
        return Ok((allowed, false));
    }
    if !add {
        allowed.retain(|one| *one != domain);
    } else if allowed.len() >= domains::MAX {
        let most = domains::MAX;
        return Err(invalid_domain(format!(
            "Add at most {most} allowed domains"
        )));
    } else {
        allowed.push(domain.clone());
    }
    let sql = r#"UPDATE "organization" SET "allowedDomains" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&organization, &allowed]).await?;
    let change = Change {
        action: "organization.allowed_domains.updated",
        place: Place::Organization(organization),
        target: Some(("organization", organization)),
        label: None,
        metadata: json!({
            "operation": if add { "add" } else { "remove" },
            "domain": domain,
            "domains": allowed.len(),
        }),
    };
    change.append(&tx, user_id, &call.caller).await?;
    tx.commit().await?;
    Ok((allowed, true))
}
