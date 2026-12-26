//! Organizations and their members. Mirrors `apps/api/src/routes/organizations.ts`, except
//! `remove`, which stays with the TypeScript API.

use rakazo_contract::value::{Object, Value};
use serde_json::json;

use super::{given, ok};
use crate::auth::audit::{Change, Place};
use crate::organizations::listing::POLICIES;
use crate::organizations::{
    GUEST, admin_required, inventory, invitations, joining, listing, manage, members,
};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};
use crate::spaces;
use crate::spaces::departure::{self, Way};
use rakazo_db::query::{Options, Queries, Scoped};

pub const PROCEDURES: [(&str, Handler); 16] = procedures![
    "organizations/integrations" => integrations,
    "organizations/list" => list,
    "organizations/create" => create,
    "organizations/rename" => rename,
    "organizations/setPolicy" => set_policy,
    "organizations/members/list" => list_members,
    "organizations/members/setBudget" => set_budget,
    "organizations/members/setRole" => set_role,
    "organizations/members/remove" => remove_member,
    "organizations/members/addAllowedDomain" => add_domain,
    "organizations/members/removeAllowedDomain" => remove_domain,
    "organizations/invitations/create" => invite,
    "organizations/invitations/createMany" => invite_many,
    "organizations/invitations/cancel" => cancel,
    "organizations/invitations/preview" => preview,
    "organizations/invitations/accept" => accept,
];

/// What managers allow that decides which integrations an organization's Spaces offer.
const CAPABILITIES: [&str; 3] = [
    "allowPersonalMcp",
    "allowPersonalPlugins",
    "allowCustomApis",
];

fn system(call: &Call, reason: &'static str) -> Scoped {
    call.services.db.system(reason)
}

async fn integrations(call: Call, _: Value) -> Result<Value, Error> {
    let db = system(
        &call,
        "summarize integration counts for an organization administrator",
    );
    inventory::integrations(&db, &call.actor).await
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    let db = system(&call, "list the organizations a user belongs to");
    listing::listed(&db, &call.actor).await
}

fn readable(name: &str) -> Result<&str, Error> {
    spaces::name(name)?.ok_or_else(|| {
        let message = "Organization name must be readable and between 1 and 60 characters";
        Refused::new("BAD_REQUEST", 400, message).into()
    })
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let name = readable(given(&input, "name"))?;
    let id = joining::create(&call, name).await?;
    let change = Change {
        action: "organization.created",
        place: Place::Organization(&id),
        target: Some(("organization", &id)),
        label: Some(name),
        metadata: json!({}),
    };
    call.record(change).await;
    let shown = [("id", id.as_str()), ("name", name), ("defaultSpaceId", &id)];
    Ok(shown.into_iter().collect::<Object>().into())
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    let name = readable(given(&input, "name"))?;
    let organization = given(&input, "organizationId");
    let db = system(&call, "rename an organization for its owner");
    if !joining::rename(&db, organization, &call.actor.user_id, name).await? {
        return Err(Error::Missing);
    }
    let change = Change {
        action: "organization.renamed",
        place: Place::Organization(organization),
        target: Some(("organization", organization)),
        label: Some(name),
        metadata: json!({}),
    };
    call.record(change).await;
    call.services.signals.organization_changed(organization);
    let shown = [("id", organization), ("name", name)];
    Ok(shown.into_iter().collect::<Object>().into())
}

async fn set_policy(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let user_id = &call.actor.user_id;
    let key = given(&input, "key");
    let key = POLICIES.into_iter().find(|known| *known == key);
    let key = key.ok_or(Error::Missing)?;
    let allowed = input.at("allowed").is_truthy();
    let db = system(&call, "change an organization's policy");
    let tx = db.begin(Options::default()).await?;
    manage(&tx, organization, user_id).await?;
    let sql =
        format!(r#"UPDATE "organization" SET "{key}" = $2 WHERE "id" = $1 AND "{key}" <> $2"#);
    let changed = tx.execute(&sql, &[&organization, &allowed]).await? > 0;
    if changed {
        let change = Change {
            action: "organization.policy.changed",
            place: Place::Organization(organization),
            target: Some(("organization", organization)),
            label: None,
            metadata: json!({ "key": key, "allowed": allowed }),
        };
        change.append(&tx, user_id, &call.caller).await?;
    }
    tx.commit().await?;
    if changed {
        let signals = &call.services.signals;
        signals.organization_changed(organization);
        if CAPABILITIES.contains(&key) {
            signals.organization_capabilities_changed(organization);
        }
    }
    Ok(ok())
}

async fn list_members(call: Call, input: Value) -> Result<Value, Error> {
    let db = system(&call, "list an organization's members for one of them");
    let listed = members::listed(&db, given(&input, "organizationId"), &call.actor.user_id).await?;
    let mut invitations = Vec::with_capacity(listed.invitations.len());
    for invitation in listed.invitations {
        let url = invitations::url(&call, &invitation.id);
        let shown = [
            ("id", invitation.id),
            ("email", invitation.email),
            ("url", url),
            ("expiresAt", invitation.expires_at.iso()),
        ];
        invitations.push(shown.into_iter().collect::<Object>());
    }
    let shown: Object = [
        ("members", Value::from(listed.members)),
        ("invitations", invitations.into()),
        ("canManage", listed.can_manage.into()),
        ("allowedDomains", listed.allowed_domains.into()),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}

async fn set_budget(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    #[allow(clippy::cast_possible_truncation)]
    let cents = input
        .at("budgetCents")
        .as_number()
        .map(|cents| cents as i32);
    let db = system(&call, "set a member's organization credit budget");
    members::set_budget(&call, &db, organization, given(&input, "userId"), cents).await?;
    call.services.signals.organization_changed(organization);
    Ok(ok())
}

async fn set_role(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let (member, role) = (given(&input, "userId"), given(&input, "role"));
    let db = system(&call, "change an organization member's role");
    let (email, before) = members::set_role(&call, &db, organization, member, role).await?;
    if before.name() != role {
        let change = Change {
            action: "organization.member.role_changed",
            place: Place::Organization(organization),
            target: Some(("user", member)),
            label: Some(&email),
            metadata: json!({ "previousRole": before.name(), "newRole": role }),
        };
        call.record(change).await;
    }
    call.services.signals.organization_changed(organization);
    Ok(ok())
}

async fn remove_member(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let (member, own) = (given(&input, "userId"), &call.actor.user_id);
    let db = system(&call, "remove someone from an organization");
    members::revoke(&db, organization, member, own).await?;
    let removed = depart(&call, &db, organization, member).await;
    // The TypeScript API finds a guest and goes on from there.
    if let Err(Error::Elsewhere) = removed {
        return Err(Error::Elsewhere);
    }
    // They are a guest by now, whatever became of the rest, and lose sight of the organization.
    let signals = &call.services.signals;
    signals.organization_left(organization, member);
    removed?;
    Ok(ok())
}

/// Takes a guest out of all Spaces of the organization, and with that out of the organization.
async fn depart(call: &Call, db: &Scoped, organization: &str, member: &str) -> Result<(), Error> {
    let sql = r#"SELECT "spaceId" FROM "space_members" WHERE "organizationId" = $1 AND "userId" = $2
        ORDER BY "createdAt", "id""#;
    let way = Way::Organization(&call.actor.user_id);
    for row in db.rows(sql, &[&organization, &member]).await? {
        let space: String = row.try_get(0)?;
        // Each is finished as it is committed, so that a failure in a later one loses nothing.
        if let Some(departure) = departure::depart(call, &space, member, way).await? {
            departure.finish().await;
            // Who took the Space over sees it change.
            call.services.signals.roster_changed(&[&space], &[]);
        }
    }
    departure::forget_guest(db, organization, member).await?;
    // Someone who accepted a new invitation meanwhile stays.
    let sql =
        r#"SELECT 1 FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 AND "role" <> $3"#;
    let stays = db.first(sql, &[&organization, &member, &GUEST]).await?;
    if stays.is_none() {
        let change = Change {
            action: "organization.member.removed",
            place: Place::Organization(organization),
            target: Some(("user", member)),
            label: None,
            metadata: json!({}),
        };
        call.record(change).await;
    }
    Ok(())
}

async fn change_domain(call: Call, input: Value, add: bool) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let domain = given(&input, "domain");
    let db = system(&call, "change an organization's allowed email domains");
    let (allowed, changed) = members::change_domain(&call, &db, organization, domain, add).await?;
    if changed {
        call.services.signals.organization_changed(organization);
    }
    let shown: Object = [("allowedDomains", allowed)].into_iter().collect();
    Ok(shown.into())
}

async fn add_domain(call: Call, input: Value) -> Result<Value, Error> {
    change_domain(call, input, true).await
}

async fn remove_domain(call: Call, input: Value) -> Result<Value, Error> {
    change_domain(call, input, false).await
}

async fn invited(call: &Call, organization: &str, email: &str) -> Result<String, Error> {
    let db = system(call, "invite someone to an organization");
    let id = invitations::create(call, &db, organization, email).await?;
    let change = Change {
        action: "organization.invitation.created",
        place: Place::Organization(organization),
        target: Some(("invitation", &id)),
        label: None,
        metadata: json!({}),
    };
    call.record(change).await;
    call.services.signals.organization_changed(organization);
    Ok(invitations::url(call, &id))
}

async fn invite(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let url = invited(&call, organization, given(&input, "email")).await?;
    let shown: Object = [("url", Value::from(url)), ("emailed", false.into())]
        .into_iter()
        .collect();
    Ok(shown.into())
}

/// Invites each address once. One that cannot be invited does not stop the others, but someone
/// who may invite nobody is told so.
async fn invite_many(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let mut emails: Vec<String> = Vec::new();
    for email in input.at("emails").as_array().unwrap_or_default() {
        let email = email.as_str().unwrap_or_default().to_lowercase();
        if !emails.contains(&email) {
            emails.push(email);
        }
    }
    let mut failed: Vec<String> = Vec::new();
    let mut manual: Vec<Object> = Vec::new();
    let only = emails.len() == 1;
    let admins = admin_required().message;
    for email in emails {
        match invited(&call, organization, &email).await {
            Ok(url) => manual.push([("email", email), ("url", url)].into_iter().collect()),
            Err(Error::Client(refused)) if !only && refused.message != admins => failed.push(email),
            Err(error) => return Err(error),
        }
    }
    let shown: Object = [("failed", Value::from(failed)), ("manual", manual.into())]
        .into_iter()
        .collect();
    Ok(shown.into())
}

async fn cancel(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let invitation = given(&input, "invitationId");
    let db = system(&call, "cancel an organization invitation");
    if invitations::cancel(&call, &db, organization, invitation).await? {
        let change = Change {
            action: "organization.invitation.cancelled",
            place: Place::Organization(organization),
            target: Some(("invitation", invitation)),
            label: None,
            metadata: json!({}),
        };
        call.record(change).await;
        call.services.signals.organization_changed(organization);
    }
    Ok(ok())
}

/// Whoever is invited is no member yet, so the organization is looked up by the invitation.
async fn preview(call: Call, input: Value) -> Result<Value, Error> {
    let db = system(&call, "preview an invitation for its invitee");
    let found = invitations::find(&call, &db, given(&input, "invitationId")).await?;
    let shown = [
        ("organizationName", found.organization_name),
        ("inviterName", found.inviter_name),
    ];
    Ok(shown.into_iter().collect::<Object>().into())
}

async fn accept(call: Call, input: Value) -> Result<Value, Error> {
    let invitation = given(&input, "invitationId");
    let joined = joining::accept(&call, invitation).await?;
    let organization = &joined.organization_id;
    let change = Change {
        action: "organization.member.joined",
        place: Place::Organization(organization),
        target: Some(("invitation", invitation)),
        label: None,
        metadata: json!({}),
    };
    call.record(change).await;
    let signals = &call.services.signals;
    signals.roster_changed(&joined.enrolled, &[&call.actor.user_id]);
    signals.organization_changed(organization);
    let shown: Object = [("spaceId", joined.space_id)].into_iter().collect();
    Ok(shown.into())
}
