//! What a procedure tells open apps to read again once it returns. Mirrors
//! `apps/api/src/bots/roster-procedures.ts` and `spaces/space-change-procedures.ts`, for the
//! procedures answered here and those still to come.

use rakazo_contract::value::Value;

use crate::auth::session::Actor;

/// Who sees another list of Spaces and chats.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Roster<'a> {
    pub spaces: Vec<&'a str>,
    pub users: Vec<&'a str>,
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.at(name).as_str()
}

pub fn roster<'a>(
    path: &str,
    actor: &'a Actor,
    given: &'a Value,
    output: &'a Value,
) -> Option<Roster<'a>> {
    let here = actor.space_id.as_str();
    let own = actor.user_id.as_str();
    let space = || Vec::from_iter(field(given, "spaceId"));
    let other = || field(given, "userId");
    let (spaces, users) = match path {
        "bots/update" => updated_bot(here, own, given),
        "bots/create"
        | "botAvatars/createDesigner"
        | "bots/importCreate"
        | "bots/importMany"
        | "bots/importGroups"
        | "bots/createFromTemplate"
        | "bots/duplicate"
        | "bots/reorder"
        | "bots/setAccess"
        | "bots/restoreInstructions"
        | "bots/setComputer"
        | "bots/archive"
        | "bots/restore"
        | "bots/remove"
        | "bots/rotateWebhookSecret"
        | "bots/ensureWebhookSecret"
        | "onboarding/firstBot"
        | "groups/create"
        | "groups/duplicate"
        | "groups/update"
        | "groups/archive"
        | "groups/restore"
        | "groups/remove"
        | "botSections/create"
        | "botSections/update"
        | "botSections/remove"
        | "externalConversations/updatePolicy" => (vec![here], Vec::new()),
        "bots/distribute" => (vec![here], Vec::from_iter(other())),
        "organizations/create"
        | "organizations/remove"
        | "organizations/invitations/accept"
        | "threads/markRead"
        | "threads/markUnread"
        | "threads/snooze"
        | "threads/mute"
        | "spaces/create" => (Vec::new(), vec![own]),
        "spaces/rename" | "spaces/remove" | "spaces/members/leave" => (space(), vec![own]),
        "spaces/members/add" | "spaces/members/remove" => {
            (space(), [own].into_iter().chain(other()).collect())
        }
        "organizations/members/remove" => (Vec::new(), [own].into_iter().chain(other()).collect()),
        "spaces/invites/accept" => (Vec::from_iter(field(output, "spaceId")), vec![own]),
        _ => return None,
    };
    Some(Roster { spaces, users })
}

/// A bot's notify switch is each member's own mute, so a save of only that tells only them. A
/// mixed save tells the Space about the shared fields and the member about their own mute.
fn updated_bot<'a>(here: &'a str, own: &'a str, given: &Value) -> (Vec<&'a str>, Vec<&'a str>) {
    let fields = given.as_object().into_iter().flat_map(|given| given.iter());
    let changed = fields.filter(|(_, value)| !value.is_undefined());
    let (mut mutes, mut shares) = (false, false);
    for (name, _) in changed {
        match name {
            "notifyOnFinish" => mutes = true,
            "botId" => {}
            _ => shares = true,
        }
    }
    match (mutes, shares) {
        (false, _) => (vec![here], Vec::new()),
        (true, false) => (Vec::new(), vec![own]),
        (true, true) => (vec![here], vec![own]),
    }
}

/// The kinds of thing that changed in the caller's Space. Work outside a request signals where it
/// commits.
pub fn space_changes(path: &str) -> &'static [&'static str] {
    match path {
        "artifacts/create" | "artifacts/markUp" | "artifacts/remove" | "artifacts/removeMany" => {
            &["artifacts"]
        }
        "routines/create" | "routines/update" | "routines/remove" => &["routines"],
        // These can queue a run.
        "routines/testRun"
        | "routines/runFromPage"
        | "threads/sendWithRoutines"
        | "threads/react"
        | "threads/followUp"
        | "skills/testRun" => &["runs"],
        "threads/setPin" => &["messagePins"],
        "threads/addCartItem" | "threads/clearCart" => &["cart"],
        "threads/clear" => &["messagePins", "cart"],
        "bots/distribute" | "bots/setAccess" => &["runs", "routines", "artifacts", "memory"],
        // Activity leaves out archived bots.
        "bots/restore" | "bots/remove" => &["runs", "routines"],
        _ => &[],
    }
}
