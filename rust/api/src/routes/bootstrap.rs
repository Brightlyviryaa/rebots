//! All an app needs to open: the person, their Spaces and roster, and the chat to show. Mirrors
//! `bootstrap` in `apps/api/src/routes/spaces.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::Queries;

use super::{me, routines, text};
use crate::inbox::GROUP_MIN;
use crate::roster::{bots, groups};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::spaces::navigation::{Asked, listed, name_files};
use crate::threads::snapshot;
use crate::threads::target::Target;

pub const PROCEDURES: [(&str, Handler); 1] = procedures!["bootstrap" => bootstrap];

/// The other Space holding one of the person's own bots, in any organization.
const SPACE_OF_BOT: &str = r#"SELECT space."id" FROM "bots" AS bot
    JOIN "spaces" AS space ON space."id" = bot."spaceId"
    JOIN "space_members" AS seat ON seat."spaceId" = space."id" AND seat."userId" = $2
    WHERE bot."id" = $1 AND bot."userId" = $2 AND bot."archivedAt" IS NULL
        AND space."id" <> $3 AND space."deletingAt" IS NULL"#;
/// The other Space where the person can open a group, in any organization. With fewer active bots
/// its own Space lists the group as archived, not as a chat.
const SPACE_OF_GROUP: &str = r#"SELECT space."id" FROM "chat_groups" AS held
    JOIN "spaces" AS space ON space."id" = held."spaceId"
    JOIN "space_members" AS seat ON seat."spaceId" = space."id" AND seat."userId" = $2
    WHERE held."id" = $1 AND held."archivedAt" IS NULL
        AND space."id" <> $3 AND space."deletingAt" IS NULL
        AND $4 <= (SELECT count(*) FROM "chat_group_members" AS member
            JOIN "bots" AS bot ON bot."id" = member."botId"
            WHERE member."groupId" = held."id" AND bot."archivedAt" IS NULL)"#;

fn holds(list: &[Value], id: &str) -> bool {
    list.iter().any(|entry| entry.at("id").as_str() == Some(id))
}

async fn bootstrap(call: Call, input: Value) -> Result<Value, Error> {
    let asked = Asked {
        avatar_files: true,
        inbox: input.at("inbox").is_truthy(),
    };
    let (me, mut navigation, mut archived_bots, mut archived_groups) = tokio::try_join!(
        me::shown(&call),
        listed(&call, asked),
        bots::list(&call, bots::Which::Archived),
        groups::list(&call, groups::Which::Closed),
    )?;
    let (user, space) = (&call.actor.user_id, &call.actor.space_id);
    let current = navigation.get("current").cloned().unwrap_or_default();
    let list = |name| current.at(name).as_array().unwrap_or_default();
    let named = |name| input.at(name).as_str().filter(|id| !id.is_empty());
    let mut elsewhere = Object::new();
    if let Some(bot) = named("botId").filter(|id| !holds(list("bots"), id)) {
        let db = call
            .services
            .db
            .system("find which of the caller's Spaces holds their bot");
        if let Some(row) = db.first(SPACE_OF_BOT, &[&bot, user, space]).await? {
            elsewhere.insert("botSpaceId", text(&row, 0)?);
        }
    }
    if let Some(group) = named("groupId").filter(|id| !holds(list("groups"), id)) {
        let db = call
            .services
            .db
            .system("find which of the caller's Spaces holds a group");
        let row = db
            .first(SPACE_OF_GROUP, &[&group, user, space, &GROUP_MIN])
            .await?;
        if let Some(row) = row {
            elsewhere.insert("groupSpaceId", text(&row, 0)?);
        }
    }
    let requested = named("botId").filter(|id| holds(list("bots"), id));
    let first = || list("bots").first()?.at("id").as_str();
    let (thread, routines) = match requested.or_else(first) {
        Some(bot) => {
            let chat = Object::from_iter([("botId", bot)]).into();
            tokio::try_join!(
                async {
                    let target = Target::get(&call, &chat).await?;
                    Ok(Value::from(snapshot::read(&call, &target).await?))
                },
                routines::of_bot(&call, bot),
            )?
        }
        None => (Value::Null, Vec::<Value>::new().into()),
    };
    name_files(space, &mut archived_bots, &mut archived_groups);
    let mut shown: Object = [
        ("me", me),
        ("bots", current.at("bots").clone()),
        ("groups", current.at("groups").clone()),
        ("botSections", current.at("botSections").clone()),
        ("archivedBots", archived_bots.into()),
        ("archivedGroups", archived_groups.into()),
        ("thread", thread),
        ("routines", routines),
    ]
    .into_iter()
    .collect();
    for name in ["spaces", "firstBotDue"] {
        if let Some(value) = navigation.get_mut(name) {
            shown.insert(name, std::mem::take(value));
        }
    }
    for (name, value) in elsewhere.iter() {
        shown.insert(name, value.clone());
    }
    Ok(shown.into())
}
