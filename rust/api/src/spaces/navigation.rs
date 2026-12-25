//! Every Space a member belongs to, with its chats. Mirrors `memberSpaceNavigation` in
//! `apps/api/src/routes/spaces.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::sealed::digest;
use rakazo_db::Row;
use rakazo_db::query::{Queries, Scoped};
use rakazo_db::value::{Param, Timestamp};

use super::home_organization;
use crate::organizations::listing::hidden;
use crate::organizations::{GUEST, Role, live, role};
use crate::roster::elsewhere::{self, Places};
use crate::roster::{bots, groups};
use crate::routes::text;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// A deletion that got no further for this long may be started again.
const DELETION_CLAIM: i64 = 5 * 60_000;
/// The longest avatar an app may save.
const AVATAR_MAX: usize = 200_000;

/// Whether an avatar is a photo an app may save, and not drawn from a color.
fn is_photo(color: &str) -> bool {
    let kind = color.strip_prefix("data:image/");
    let Some((kind, data)) = kind.and_then(|rest| rest.split_once(";base64,")) else {
        return false;
    };
    let digits = data.trim_end_matches('=');
    color.len() <= AVATAR_MAX
        && ["png", "jpeg", "webp", "gif"].contains(&kind)
        && data.len() - digits.len() <= 2
        && !digits.is_empty()
        && digits
            .bytes()
            .all(|digit| digit.is_ascii_alphanumeric() || matches!(digit, b'+' | b'/'))
}

pub struct Asked {
    /// Name the file of a photo instead of answering the photo.
    pub avatar_files: bool,
    /// Show the Spaces of every organization the person is in, if they turned that on.
    pub inbox: bool,
}

struct Placed {
    id: String,
    organization: String,
    owner: bool,
    row: Row,
}

/// The organizations whose Spaces one inbox shows, when the person wants one for all of theirs.
async fn organizations(
    db: &Scoped,
    user: &str,
    active: &str,
) -> Result<Option<HashMap<String, Value>>, Error> {
    let sql = format!(
        r#"SELECT made."id", made."name" FROM "member" AS own
        JOIN "organization" AS made ON made."id" = own."organizationId"
        JOIN "user" AS person ON person."id" = own."userId" AND person."unifiedInbox"
        WHERE own."userId" = $1 AND own."role" <> $2 AND {}"#,
        live(r#"made."id""#)
    );
    let mut shown = HashMap::new();
    for row in db.rows(&sql, &[&user, &GUEST]).await? {
        let organization = [("id", text(&row, 0)?), ("name", text(&row, 1)?)];
        let organization = organization.into_iter().collect::<Object>();
        shown.insert(row.try_get(0)?, organization.into());
    }
    // A deletion in progress can leave the selected Space open until cleanup finishes.
    if shown.len() < 2 || !shown.contains_key(active) {
        return Ok(None);
    }
    if let Some(hidden) = hidden(db, user).await?.filter(|hidden| hidden != active) {
        shown.remove(&hidden);
    }
    Ok(Some(shown).filter(|shown| shown.len() > 1))
}

async fn placed(call: &Call, db: &Scoped, organizations: &[String]) -> Result<Vec<Placed>, Error> {
    let sql = r#"SELECT placed."spaceId", placed."organizationId", placed."role", space."name", space."isDefault",
            space."deletingAt", space."pausedAt" IS NOT NULL,
            (SELECT count(*)::int4 FROM "bots" WHERE "spaceId" = space."id"),
            EXISTS (SELECT 1 FROM "bots" WHERE "spaceId" = space."id")
                OR EXISTS (SELECT 1 FROM "chat_groups" WHERE "spaceId" = space."id")
                OR EXISTS (SELECT 1 FROM "bot_deletions" WHERE "spaceId" = space."id"),
            (SELECT count(*) > 1 FROM "space_members" WHERE "spaceId" = space."id"),
            EXISTS (SELECT 1 FROM "space_members" AS other JOIN "member" AS known
                ON known."organizationId" = other."organizationId" AND known."userId" = other."userId"
                WHERE other."spaceId" = space."id" AND known."role" = $3)
        FROM "space_members" AS placed JOIN "spaces" AS space ON space."id" = placed."spaceId"
        JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
        WHERE placed."userId" = $1 AND (placed."organizationId" = ANY($2) OR member."role" = $3)
        ORDER BY placed."createdAt", placed."id""#;
    let params: [&dyn Param; 3] = [&call.actor.user_id, &organizations, &GUEST];
    let rows = db.rows(sql, &params).await?.into_iter().map(|row| {
        Ok(Placed {
            id: row.try_get(0)?,
            organization: row.try_get(1)?,
            owner: role(row.try_get(2)?) == Role::Owner,
            row,
        })
    });
    rows.collect()
}

/// Whether the person has chatted before in this Space or in one they made and still belong to. A
/// Space they were invited to says nothing: they get a first bot of their own.
async fn has_history(call: &Call) -> Result<bool, Error> {
    let reason = "first bot checks the person's own Spaces for chats";
    let sql = r#"SELECT 1 FROM "spaces" AS space WHERE (space."id" = $1 OR space."createdByUserId" = $2
            AND EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = space."id" AND "userId" = $2))
        AND (EXISTS (SELECT 1 FROM "bots" WHERE "spaceId" = space."id")
            OR EXISTS (SELECT 1 FROM "chat_groups" WHERE "spaceId" = space."id")
            OR EXISTS (SELECT 1 FROM "bot_deletions" WHERE "spaceId" = space."id")) LIMIT 1"#;
    let params: [&dyn Param; 2] = [&call.actor.space_id, &call.actor.user_id];
    let db = call.services.db.system(reason);
    Ok(db.first(sql, &params).await?.is_some())
}

async fn sections(db: &Scoped, spaces: &[String]) -> Result<BySpace, Error> {
    let sql = r#"SELECT "id", "name", "position", "createdAt", "updatedAt", "spaceId" FROM "bot_sections"
        WHERE "spaceId" = ANY($1) ORDER BY "position", "createdAt""#;
    let mut sections = BySpace::new();
    for row in db.rows(sql, &[&spaces]).await? {
        let of = sections.entry(row.try_get(5)?).or_default();
        of.push(crate::routes::sections::section(&row)?);
    }
    Ok(sections)
}

type BySpace = HashMap<String, Vec<Value>>;

fn by_space(items: Vec<Value>) -> BySpace {
    let mut spaces = BySpace::new();
    for item in items {
        let space = item.at("spaceId").as_str().unwrap_or_default().to_owned();
        spaces.entry(space).or_default().push(item);
    }
    spaces
}

/// The address a photo is read from, which changes with the photo.
fn avatar_file(space: &str, bot: &str, color: &str) -> Option<String> {
    let safe = |id: &str| {
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        !id.is_empty() && id.bytes().all(safe)
    };
    if !is_photo(color) || !safe(space) || !safe(bot) {
        return None;
    }
    let version = digest(color);
    let version = version.get(..32)?;
    Some(format!("/api/v1/bot-avatars/{space}/{bot}/{version}"))
}

/// Names the files of the photos of a Space's bots, wherever the roster shows them.
pub fn name_files(space: &str, bots: &mut [Value], groups: &mut [Value]) {
    let name = |bot: &mut Object, id: &str| {
        let id = bot.get(id).and_then(Value::as_str).unwrap_or_default();
        let color = bot.get("color").and_then(Value::as_str).unwrap_or_default();
        if let Some(file) = avatar_file(space, id, color) {
            bot.insert("color", file);
        }
    };
    for bot in bots {
        if let Value::Object(bot) = bot {
            name(bot, "id");
        }
    }
    for group in groups {
        if let Value::Object(group) = group
            && let Some(Value::Array(members)) = group.get_mut("members")
        {
            for member in members {
                if let Value::Object(member) = member {
                    name(member, "botId");
                }
            }
        }
    }
}

/// The parts of a bot or group that a Space's own list shows.
fn parts(full: &Value, names: &[&'static str]) -> Value {
    let parts = names.iter().map(|name| (*name, full.at(name).clone()));
    parts.collect::<Object>().into()
}

const BOT: [&str; 21] = [
    "id",
    "parentBotId",
    "spaceId",
    "name",
    "title",
    "color",
    "avatarSet",
    "notifyOnFinish",
    "pinned",
    "sectionId",
    "unread",
    "snoozedUntil",
    "muted",
    "preview",
    "status",
    "threadStatus",
    "runErrorId",
    "updatedAt",
    "conversationMode",
    "canEdit",
    "canManageAccess",
];
const GROUP: [&str; 11] = [
    "id",
    "spaceId",
    "name",
    "pinned",
    "sectionId",
    "members",
    "preview",
    "unread",
    "snoozedUntil",
    "muted",
    "updatedAt",
];

pub async fn listed(call: &Call, asked: Asked) -> Result<Object, Error> {
    let (space, user) = (&call.actor.space_id, call.actor.user_id.as_str());
    let reason = "space navigation across the member's Spaces";
    let db = &call.services.db.system(reason);
    let home = home_organization(db, &call.actor).await?;
    let inbox = match asked.inbox {
        true => organizations(db, user, &home).await?,
        false => None,
    };
    let around = match &inbox {
        Some(inbox) => inbox.keys().cloned().collect(),
        None => vec![home.clone()],
    };
    let placed = placed(call, db, &around).await?;
    let ids: Vec<_> = placed.iter().map(|at| at.id.clone()).collect();
    let elsewhere: Vec<_> = ids.iter().filter(|id| *id != space).cloned().collect();
    let owned = placed.iter().filter(|at| at.owner).map(|at| at.id.clone());
    let owned: Vec<_> = owned.collect();
    let places = |ids| Places { ids, owned: &owned };
    let (all, others) = (places(&ids), places(&elsewhere));
    let (mut current, mut bots, mut groups, external, sections) = tokio::try_join!(
        bots::list(call, bots::Which::Active),
        async { Ok(by_space(elsewhere::bots(call, db, &others).await?)) },
        async {
            Ok(by_space(
                groups::read(call, db, &ids, groups::Which::Active).await?,
            ))
        },
        async { Ok(by_space(elsewhere::conversations(call, db, &all).await?)) },
        sections(db, &ids),
    )?;
    let here = placed.iter().find(|at| at.id == *space);
    let here = here.ok_or(Error::Missing)?;
    if asked.avatar_files {
        for at in &placed {
            // The roster can be read in a paused Space, but its avatar files cannot.
            if at.row.try_get(6)? {
                continue;
            }
            let bots = match at.id == *space {
                true => current.as_mut_slice(),
                false => bots.get_mut(&at.id).map_or(&mut [][..], Vec::as_mut_slice),
            };
            let groups = groups.get_mut(&at.id);
            name_files(&at.id, bots, groups.map_or(&mut [][..], Vec::as_mut_slice));
        }
    }
    let mut used = false;
    let mut spaces = Vec::with_capacity(placed.len());
    let stale = Timestamp::now().0 - DELETION_CLAIM;
    let of = |lists: &BySpace, id: &str| lists.get(id).cloned().unwrap_or_default();
    for at in &placed {
        let row = &at.row;
        let flag = |index: usize| Ok::<bool, Error>(row.try_get(index)?);
        let deleting: Option<Timestamp> = row.try_get(5)?;
        let default = flag(4)?;
        used |= flag(8)?;
        let more = placed.iter();
        let more = more.filter(|other| other.organization == at.organization);
        let deletes = at.owner
            && !default
            && more.count() > 1
            && deleting.is_none_or(|since| since.0 < stale);
        let bots = match at.id == *space {
            true => current.iter().map(|bot| parts(bot, &BOT)).collect(),
            false => bots.remove(&at.id).unwrap_or_default(),
        };
        let groups = groups.get(&at.id).map_or(&[][..], Vec::as_slice);
        let groups: Vec<_> = groups.iter().map(|group| parts(group, &GROUP)).collect();
        let mut shown: Object = [
            ("id", Value::from(at.id.as_str())),
            ("name", text(row, 3)?),
            // Another person's default Space is not this member's.
            ("isDefault", (default && at.owner).into()),
            ("hasContent", flag(8)?.into()),
            ("shared", flag(9)?.into()),
            ("hasGuests", flag(10)?.into()),
            ("inHomeOrganization", (at.organization == home).into()),
            ("paused", flag(6)?.into()),
            ("botCount", row.try_get::<_, i32>(7)?.into()),
            ("canRename", (at.owner && deleting.is_none()).into()),
            ("canDelete", deletes.into()),
            ("bots", bots.into()),
            ("groups", groups.into()),
            ("externalConversations", of(&external, &at.id).into()),
            ("botSections", of(&sections, &at.id).into()),
        ]
        .into_iter()
        .collect();
        let organization = inbox.as_ref().and_then(|inbox| inbox.get(&at.organization));
        if asked.inbox && (at.organization == home || organization.is_some()) {
            shown.insert("inboxOrganizationId", at.organization.as_str());
        }
        if let Some(organization) = organization {
            shown.insert("inboxOrganization", organization.clone());
        }
        spaces.push(shown);
    }
    let mut shown: Object = [
        ("id", Value::from(space.as_str())),
        ("name", text(&here.row, 3)?),
        ("bots", current.into()),
        ("groups", groups.remove(space).unwrap_or_default().into()),
        ("externalConversations", of(&external, space).into()),
        ("botSections", of(&sections, space).into()),
    ]
    .into_iter()
    .collect();
    if here.row.try_get(6)? {
        shown.insert("paused", true);
    }
    // Only an account with nothing in sight is worth the wider look at its own Spaces.
    let due = !used && !has_history(call).await?;
    let navigation = [
        ("firstBotDue", Value::from(due)),
        ("current", shown.into()),
        ("spaces", spaces.into()),
    ];
    Ok(navigation.into_iter().collect())
}
