//! Spaces, their people and the settings they replace. Mirrors `apps/api/src/routes/spaces.ts`,
//! except `remove`, which stays with the TypeScript API.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use serde_json::json;

use super::availability::not_found;
use super::{given, ok};
use crate::auth::audit::{Change, Place};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::spaces::enrollment::Enrollment;
use crate::spaces::overrides::{self, Setting};
use crate::spaces::{self, departure, enter, invites, members, navigation, policy};

pub const PROCEDURES: [(&str, Handler); 16] = procedures![
    "spaces/list" => list,
    "spaces/create" => create,
    "spaces/rename" => rename,
    "spaces/members/list" => list_members,
    "spaces/members/setEnrollment" => set_enrollment,
    "spaces/members/add" => add_member,
    "spaces/members/remove" => remove_member,
    "spaces/members/leave" => leave,
    "spaces/invites/create" => invite,
    "spaces/invites/preview" => preview,
    "spaces/invites/accept" => accept,
    "spaces/invites/cancel" => cancel,
    "spacePolicy/get" => policy,
    "spacePolicy/save" => save_policy,
    "spaceSettings/overrides" => list_overrides,
    "spaceSettings/setOverride" => set_override,
];

async fn policy(call: Call, _: Value) -> Result<Value, Error> {
    policy::view(&call).await
}

async fn save_policy(call: Call, input: Value) -> Result<Value, Error> {
    policy::save(&call, &input).await?;
    let signals = &call.services.signals;
    // Members' open chats read the policy for their limits.
    signals.space_changed(&call.actor.space_id, "capabilities");
    policy::view(&call).await
}

fn readable(name: &str) -> Result<&str, Error> {
    spaces::name(name)?.ok_or_else(|| {
        let message = "Space name must be readable and between 1 and 60 characters";
        ClientError::new(Kind::BadRequest, message).into()
    })
}

/// Something done in a Space, without a target of its own.
fn done_in<'a>(action: &'static str, space_id: &'a str) -> Change<'a> {
    Change {
        action,
        place: Place::Space(space_id),
        target: None,
        label: None,
        metadata: json!({}),
    }
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let asked = navigation::Asked {
        avatar_files: input.at("avatarFiles").is_truthy(),
        inbox: input.at("inbox").is_truthy(),
    };
    Ok(navigation::listed(&call, asked).await?.into())
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let name = readable(given(&input, "name"))?;
    let id = spaces::create(&call, name).await?;
    let change = Change {
        target: Some(("space", &id)),
        label: Some(name),
        ..done_in("space.created", &id)
    };
    call.record(change).await;
    let nothing = || Value::from(Vec::<Value>::new());
    let shown: Object = [
        ("id", Value::from(id)),
        ("name", name.into()),
        ("isDefault", false.into()),
        ("hasContent", false.into()),
        ("canRename", true.into()),
        ("canDelete", true.into()),
        ("botCount", 0.into()),
        ("bots", nothing()),
        ("groups", nothing()),
        ("externalConversations", nothing()),
        ("botSections", nothing()),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    let space_id = given(&input, "spaceId");
    let db = enter(&call, space_id).await?;
    let name = readable(given(&input, "name"))?;
    spaces::rename(&call, &db, space_id, name).await?;
    let change = Change {
        target: Some(("space", space_id)),
        label: Some(name),
        ..done_in("space.renamed", space_id)
    };
    call.record(change).await;
    let shown = [("id", space_id), ("name", name)];
    Ok(shown.into_iter().collect::<Object>().into())
}

async fn list_members(call: Call, input: Value) -> Result<Value, Error> {
    let space_id = given(&input, "spaceId");
    let db = enter(&call, space_id).await?;
    members::listed(&db, space_id, &call.actor.user_id).await
}

async fn set_enrollment(call: Call, input: Value) -> Result<Value, Error> {
    let space_id = given(&input, "spaceId");
    let db = enter(&call, space_id).await?;
    let enrollment = Enrollment {
        space_id,
        space_name: given(&input, "spaceName"),
        enabled: input.at("enabled").is_truthy(),
    };
    if let Some(added) = enrollment.save(&call, &db).await? {
        let added: Vec<&str> = added.iter().map(String::as_str).collect();
        call.services.signals.roster_changed(&[space_id], &added);
    }
    Ok(ok())
}

async fn add_member(call: Call, input: Value) -> Result<Value, Error> {
    let (space_id, user_id) = (given(&input, "spaceId"), given(&input, "userId"));
    let db = enter(&call, space_id).await?;
    if members::add(&db, space_id, &call.actor.user_id, user_id).await? {
        let change = Change {
            target: Some(("user", user_id)),
            ..done_in("space.member.added", space_id)
        };
        call.record(change).await;
    }
    Ok(ok())
}

async fn remove_member(call: Call, input: Value) -> Result<Value, Error> {
    let (space, member) = (given(&input, "spaceId"), given(&input, "userId"));
    enter(&call, space).await?;
    let departure = departure::remove(&call, space, member).await?;
    let change = Change {
        target: Some(("user", member)),
        ..done_in("space.member.removed", space)
    };
    call.record(change).await;
    departure.finish().await;
    Ok(ok())
}

async fn leave(call: Call, input: Value) -> Result<Value, Error> {
    let space = given(&input, "spaceId");
    let db = enter(&call, space).await?;
    let departure = departure::leave(&call, space).await?;
    call.record(done_in("space.member.left", space)).await;
    departure.finish().await;
    let seen = &call.actor.space_id;
    let seen = if space == seen {
        departure::fallback(&db, &call.actor.user_id, None).await?
    } else {
        Some(seen.clone())
    };
    let seen = seen.ok_or_else(not_found)?;
    let shown = [("ok", Value::from(true)), ("activeSpaceId", seen.into())];
    Ok(Object::from_iter(shown).into())
}

async fn invite(call: Call, input: Value) -> Result<Value, Error> {
    let space_id = given(&input, "spaceId");
    enter(&call, space_id).await?;
    let db = call.services.db.system("invite someone to a Space");
    let email = input.at("email").as_str().filter(|email| !email.is_empty());
    let link = invites::create(&db, space_id, &call.actor.user_id, email).await?;
    call.record(done_in("space.invite.created", space_id)).await;
    let url = call.services.site.page(&format!("/invite/{}", link.token));
    let mut shown: Object = [("url", url), ("expiresAt", link.expires_at.iso())]
        .into_iter()
        .collect();
    if email.is_some() {
        shown.insert("emailed", false);
    }
    Ok(shown.into())
}

/// Whoever holds a link is no member yet, so the Space is looked up by the link alone.
async fn preview(call: Call, input: Value) -> Result<Value, Error> {
    invites::preview(&call, given(&input, "token")).await
}

async fn accept(call: Call, input: Value) -> Result<Value, Error> {
    let accepted = invites::accept(&call, given(&input, "token")).await?;
    if accepted.joined {
        let signals = &call.services.signals;
        signals.organization_changed(&accepted.organization_id);
        let joined = done_in("space.member.joined", &accepted.space_id);
        call.record(joined).await;
    }
    let shown: Object = [("spaceId", accepted.space_id)].into_iter().collect();
    Ok(shown.into())
}

async fn cancel(call: Call, input: Value) -> Result<Value, Error> {
    let space_id = given(&input, "spaceId");
    let db = enter(&call, space_id).await?;
    invites::cancel(&db, space_id, &call.actor.user_id).await?;
    call.record(done_in("space.invites.cancelled", space_id))
        .await;
    Ok(ok())
}

async fn list_overrides(call: Call, _: Value) -> Result<Value, Error> {
    Ok(overrides::saved(&call.db, &call.actor).await?.into())
}

async fn set_override(call: Call, input: Value) -> Result<Value, Error> {
    let setting = Setting::named(given(&input, "setting")).ok_or(Error::Missing)?;
    let enabled = input.at("enabled").is_truthy();
    let saved = overrides::set(&call.db, &call.actor, setting, enabled).await?;
    let scope = format!("preferences:{}", call.actor.user_id);
    call.services.signals.space_changed(&scope, "preferences");
    Ok(saved.into())
}
