//! Organizations and their members. Mirrors `apps/api/src/routes/organizations.ts`, except what
//! sends email or takes Spaces apart: `invitations/create`, `createMany`, `members/remove` and
//! `remove` stay with the TypeScript API.

use rakazo_contract::value::{Object, Value};
use serde_json::json;

use super::ok;
use crate::auth::audit::Change;
use crate::organizations::listing::POLICIES;
use crate::organizations::{inventory, invitations, joining, listing, manage, members};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};
use crate::spaces;
use rakazo_db::query::{Options, Queries, Scoped};

pub const PROCEDURES: [(&str, Handler); 13] = procedures![
    "organizations/integrations" => integrations,
    "organizations/list" => list,
    "organizations/create" => create,
    "organizations/rename" => rename,
    "organizations/setPolicy" => set_policy,
    "organizations/members/list" => list_members,
    "organizations/members/setBudget" => set_budget,
    "organizations/members/setRole" => set_role,
    "organizations/members/addAllowedDomain" => add_domain,
    "organizations/members/removeAllowedDomain" => remove_domain,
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

fn given<'a>(input: &'a Value, name: &str) -> &'a str {
    input.at(name).as_str().unwrap_or_default()
}

fn system(call: &Call, reason: &'static str) -> Scoped {
    call.services.db.system(reason)
}

async fn record(call: &Call, change: Change<'_>) {
    let services = &call.services;
    change
        .record(
            &services.db,
            &services.log,
            &call.actor.user_id,
            &call.caller,
        )
        .await;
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
        organization: &id,
        target: ("organization", &id),
        label: Some(name),
        metadata: json!({}),
    };
    record(&call, change).await;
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
        organization,
        target: ("organization", organization),
        label: Some(name),
        metadata: json!({}),
    };
    record(&call, change).await;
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
            organization,
            target: ("organization", organization),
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
        let mut url = call.services.site.web_origin.clone();
        url.set_path(&format!("/join/{}", invitation.id));
        let shown = [
            ("id", invitation.id),
            ("email", invitation.email),
            ("url", url.into()),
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
            organization,
            target: ("user", member),
            label: Some(&email),
            metadata: json!({ "previousRole": before.name(), "newRole": role }),
        };
        record(&call, change).await;
    }
    call.services.signals.organization_changed(organization);
    Ok(ok())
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

async fn cancel(call: Call, input: Value) -> Result<Value, Error> {
    let organization = given(&input, "organizationId");
    let invitation = given(&input, "invitationId");
    let db = system(&call, "cancel an organization invitation");
    if invitations::cancel(&call, &db, organization, invitation).await? {
        let change = Change {
            action: "organization.invitation.cancelled",
            organization,
            target: ("invitation", invitation),
            label: None,
            metadata: json!({}),
        };
        record(&call, change).await;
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
        organization,
        target: ("invitation", invitation),
        label: None,
        metadata: json!({}),
    };
    record(&call, change).await;
    let signals = &call.services.signals;
    signals.roster_changed(&joined.enrolled, &[&call.actor.user_id]);
    signals.organization_changed(organization);
    let shown: Object = [("spaceId", joined.space_id)].into_iter().collect();
    Ok(shown.into())
}
