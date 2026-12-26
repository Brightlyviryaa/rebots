//! Adds, changes and removes the skills of members and organizations.

use std::collections::BTreeMap;

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind as Refusal};
use rakazo_core::js;
use rakazo_core::skills::{SkillFile, key, write};
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::text;
use rakazo_db::value::{Name, Param, Timestamp};

use super::rename::{Reach, in_routines};
use super::{BUILTIN, Skill, WITH_CONTENT, builtins, builtins_for, columns, view, visible};
use crate::auth::session::Actor;
use crate::availability::{Availability, Kind, require_free_name};
use crate::organizations::{item_in, lock, require_managed};
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::stored::StoredShape;

const MOST_FILES: usize = 40;
const MOST_FILE_BYTES: usize = 400_000;
const LONGEST: usize = 100_000;
const FILES: StoredShape<'_> = StoredShape {
    table: "agent_skills",
    name: "files",
    shape: "",
};

/// What a member says about a skill: the whole `SKILL.md`, or parts of it.
#[derive(Default)]
pub struct Asked<'a> {
    pub content: Option<&'a str>,
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    pub body: Option<&'a str>,
}

struct Resolved {
    name: String,
    description: String,
    content: String,
}

fn bad(message: impl Into<String>) -> Error {
    Refused::new("BAD_REQUEST", 400, message).into()
}

fn taken() -> Error {
    Refused::new("CONFLICT", 409, "A skill with that name already exists.").into()
}

fn read_only() -> Error {
    bad("Builtin and plugin skills are read-only.")
}

impl Resolved {
    fn of(asked: &Asked<'_>, before: Option<&str>) -> Result<Self, Error> {
        if let Some(content) = asked
            .content
            .filter(|content| !js::trim(content).is_empty())
        {
            return Self::written(&SkillFile::read(content).map_err(bad)?);
        }
        let before = before.map(SkillFile::read).transpose().map_err(bad)?;
        let before = before.as_ref();
        let name = asked.name.or(before.map(|file| &*file.name));
        let description = asked.description.or(before.map(|file| &*file.description));
        let body = asked.body.or(before.map(|file| &*file.body));
        let name = js::trim(name.unwrap_or_default());
        let description = js::trim(description.unwrap_or_default());
        if name.is_empty() || description.is_empty() {
            let message = "Provide content (SKILL.md) or name + description (+ optional body)";
            return Err(bad(message));
        }
        let fields = before.map(|file| &file.fields);
        let content = write(name, description, body.unwrap_or_default(), fields)?;
        Self::written(&SkillFile::read(&content).map_err(bad)?)
    }

    fn written(file: &SkillFile) -> Result<Self, Error> {
        let SkillFile {
            name,
            description,
            body,
            fields,
        } = file;
        let content = write(name, description, body, Some(fields))?;
        if js::length(&content) > LONGEST {
            return Err(bad("Skill content must be at most 100000 characters."));
        }
        Ok(Self {
            // As it is stored, so that every check sees the same name.
            name: text::stored(name).into_owned(),
            description: description.clone(),
            content,
        })
    }

    fn is_named_like(&self, builtins: impl IntoIterator<Item = Skill>) -> bool {
        let name = self.name.to_lowercase();
        let mut builtins = builtins.into_iter();
        builtins.any(|skill| skill.name.to_lowercase() == name)
    }
}

/// Tells the clients that show skills.
fn signal(call: &Call, organization: Option<&str>) {
    let signals = &call.services.signals;
    match organization {
        Some(organization) => signals.organization_capabilities_changed(organization),
        None => signals.space_changed(&call.actor.space_id, "capabilities"),
    }
}

pub async fn create(call: &Call, asked: &Asked<'_>, shared: bool) -> Result<Value, Error> {
    let Call { db, actor, .. } = call;
    let resolved = Resolved::of(asked, None)?;
    let is_builtin = if shared {
        resolved.is_named_like(builtins())
    } else {
        resolved.is_named_like(builtins_for(db, &actor.user_id).await?)
    };
    if is_builtin {
        return Err(taken());
    }
    let skill = match insert(call, &resolved, shared).await {
        Err(error) if error.is_unique_violation() => return Err(taken()),
        made => made?,
    };
    signal(call, skill.organization.as_deref());
    Ok(skill.shown(skill.organization.as_deref()))
}

async fn insert(call: &Call, resolved: &Resolved, shared: bool) -> Result<Skill, Error> {
    let actor = &call.actor;
    let tx = call.db.begin(Options::default()).await?;
    let organization = if shared {
        Some(require_managed(&tx, actor).await?)
    } else {
        // What someone adds themselves follows them into every Space.
        let everywhere = Availability::new(Some(&actor.space_id), true, Vec::new());
        require_free_name(&tx, actor, Kind::Skill, &resolved.name, "", &everywhere).await?;
        None
    };
    let sql = format!(
        r#"INSERT INTO "agent_skills" AS skill ("id", "organizationId", "spaceId", "userId", "name",
            "description", "content", "source", "allSpaces", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, 'user', $8, $9, $9) RETURNING {}"#,
        columns(WITH_CONTENT)
    );
    let own = |id: &String| (!shared).then(|| id.clone());
    let (space, user) = (own(&actor.space_id), own(&actor.user_id));
    let params: [&dyn Param; 9] = [
        &row_id::create()?,
        &organization,
        &space,
        &user,
        &Name(&resolved.name),
        &resolved.description,
        &resolved.content,
        &!shared,
        &Timestamp::now(),
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let skill = Skill::read(&row)?;
    tx.commit().await?;
    Ok(skill)
}

/// Adds a skill that came with a bot, which its member has in this Space only. Answers its name.
pub async fn bring(
    tx: &Transaction,
    actor: &Actor,
    (name, description, content): (&str, &str, &str),
) -> Result<String, Error> {
    let sql = r#"INSERT INTO "agent_skills"
            ("id", "spaceId", "userId", "name", "description", "content", "source", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, 'user', $7) RETURNING "name""#;
    let params: [&dyn Param; 7] = [
        &row_id::create()?,
        &actor.space_id,
        &actor.user_id,
        &Name(name),
        &description,
        &content,
        &Timestamp::now(),
    ];
    let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    Ok(row.try_get(0)?)
}

/// Holds for a row the member can change here: their own, and what the organization shares when
/// they manage it. The parameters are the member, the Space and that organization.
fn changeable() -> String {
    let here = Kind::Skill.is_in(r#""agent_skills""#, "$2", "$3");
    format!(r#""id" = $1 AND ({here} OR "organizationId" = $4) AND "source" = 'user'"#)
}

/// The organization of a skill that is one's, for someone who manages it.
async fn managed(tx: &Transaction, actor: &Actor, skill: &Skill) -> Result<Option<String>, Error> {
    match skill.organization {
        Some(_) => Ok(Some(require_managed(tx, actor).await?)),
        None => Ok(None),
    }
}

pub async fn update(call: &Call, id: &str, asked: &Asked<'_>) -> Result<Value, Error> {
    let Call { db, actor, .. } = call;
    let before = visible(db, actor, id).await?;
    if before.is_fixed() {
        return Err(read_only());
    }
    let resolved = Resolved::of(asked, Some(&before.content))?;
    let renamed = key(&before.name).is_empty() || key(&before.name) != key(&resolved.name);
    if renamed {
        let is_builtin = if before.organization.is_some() {
            resolved.is_named_like(builtins())
        } else {
            resolved.is_named_like(builtins_for(db, &actor.user_id).await?)
        };
        if is_builtin {
            return Err(taken());
        }
    }
    let spaces = match save(call, &before, &resolved, renamed).await {
        Err(error) if error.is_unique_violation() => return Err(taken()),
        saved => saved?,
    };
    for space in spaces {
        call.services.signals.space_changed(&space, "routines");
    }
    signal(call, before.organization.as_deref());
    view(call, &visible(db, actor, &before.id).await?).await
}

/// Writes a changed skill, and the routines that use it when its name changes. Gives the Spaces of
/// those routines.
async fn save(
    call: &Call,
    before: &Skill,
    resolved: &Resolved,
    renamed: bool,
) -> Result<Vec<String>, Error> {
    let actor = &call.actor;
    let nowhere = Availability::new(None, false, Vec::new());
    let availability = before.availability.as_ref().unwrap_or(&nowhere);
    let tx = call.db.begin(Options::default()).await?;
    let organization = managed(&tx, actor, before).await?;
    if renamed && organization.is_none() {
        let name = &resolved.name;
        require_free_name(&tx, actor, Kind::Skill, name, &before.id, availability).await?;
    }
    // A rename that lost a race must not leave routines pointing at a stale name.
    let sql = format!(
        r#"UPDATE "agent_skills" SET "name" = $5, "description" = $6, "content" = $7, "updatedAt" = $8
        WHERE {} AND "name" = $9"#,
        changeable()
    );
    let params: [&dyn Param; 9] = [
        &before.id,
        &actor.user_id,
        &actor.space_id,
        &organization,
        &Name(&resolved.name),
        &resolved.description,
        &resolved.content,
        &Timestamp::now(),
        &before.name,
    ];
    if tx.execute(&sql, &params).await? == 0 {
        let message = "This skill changed. Reload and try again.";
        return Err(ClientError::new(Refusal::Conflict, message).into());
    }
    let mut spaces = Vec::new();
    if renamed {
        let some = (!availability.all_spaces).then_some(&*availability.spaces);
        let reach = match &before.organization {
            Some(organization) => Reach::Organization(organization),
            None => Reach::Owner(&actor.user_id, some),
        };
        let elevated = tx
            .elevate("routines in the spaces a renamed skill is available in")
            .await?;
        let (from, to) = (&before.name, &resolved.name);
        spaces = in_routines(&*elevated, reach, &before.id, from, to).await?;
        elevated.restore().await?;
    }
    tx.commit().await?;
    Ok(spaces)
}

/// Adds or replaces one of the files a skill comes with.
pub async fn update_file(call: &Call, id: &str, path: &str, content: &str) -> Result<Value, Error> {
    let actor = &call.actor;
    let tx = call.db.begin(Options::default()).await?;
    let here = Kind::Skill.is_in("skill", "$2", "$3");
    let shared = item_in("skill", "$3", "$2");
    let sql = format!(
        r#"SELECT {} FROM "agent_skills" AS skill WHERE skill."id" = $1 AND ({here} OR {shared})"#,
        columns(WITH_CONTENT)
    );
    let params: [&dyn Param; 3] = [&id, &actor.user_id, &actor.space_id];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let mut skill = Skill::read(&row)?;
    let organization = managed(&tx, actor, &skill).await?;
    if skill.is_fixed() {
        let message = "Only custom skills can have files updated.";
        return Err(ClientError::new(Refusal::BadRequest, message).into());
    }
    // Held until the change commits, so of two files saved at once neither is lost.
    let sql = format!(
        r#"SELECT "files" FROM "agent_skills" WHERE {} FOR UPDATE"#,
        changeable()
    );
    let params: [&dyn Param; 4] = [&id, &actor.user_id, &actor.space_id, &organization];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let mut files = files(row.try_get(0)?).ok_or_else(|| FILES.refused(id))?;
    let is_same = files.get(path).is_some_and(|kept| kept == content);
    if !is_same {
        files.insert(path.into(), content.into());
        assert_fits(&files)?;
        let sql = r#"UPDATE "agent_skills" SET "files" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
        let files = serde_json::json!(files);
        tx.execute(sql, &[&id, &files, &Timestamp::now()]).await?;
        skill = visible(&tx, actor, id).await?;
    }
    tx.commit().await?;
    signal(call, skill.organization.as_deref());
    Ok(skill.shown(organization.as_deref()))
}

/// The files that are kept, or nothing when they are none.
fn files(stored: Option<serde_json::Value>) -> Option<BTreeMap<String, String>> {
    let Some(stored) = stored.filter(|stored| !stored.is_null()) else {
        return Some(BTreeMap::new());
    };
    let files: BTreeMap<String, String> = serde_json::from_value(stored).ok()?;
    (!files.contains_key("__proto__")).then_some(files)
}

fn assert_fits(files: &BTreeMap<String, String>) -> Result<(), ClientError> {
    let message = if files.len() > MOST_FILES {
        format!("A skill can have at most {MOST_FILES} files.")
    } else if files.values().map(String::len).sum::<usize>() > MOST_FILE_BYTES {
        format!("Skill files can use at most {MOST_FILE_BYTES} UTF-8 bytes in total.")
    } else {
        return Ok(());
    };
    Err(ClientError::new(Refusal::BadRequest, message))
}

pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let Call { db, actor, .. } = call;
    if id.starts_with(BUILTIN) {
        return hide(call, id).await;
    }
    let skill = visible(db, actor, id).await?;
    if skill.is_fixed() {
        return Err(read_only());
    }
    let tx = db.begin(Options::default()).await?;
    let organization = managed(&tx, actor, &skill).await?;
    let sql = format!(r#"DELETE FROM "agent_skills" WHERE {}"#, changeable());
    let params: [&dyn Param; 4] = [&id, &actor.user_id, &actor.space_id, &organization];
    if tx.execute(&sql, &params).await? == 0 {
        return Err(Error::Missing);
    }
    tx.commit().await?;
    signal(call, skill.organization.as_deref());
    Ok(())
}

/// Hides a skill that comes with the server from a member.
async fn hide(call: &Call, id: &str) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let skill = builtins().find(|skill| skill.id == id);
    let name = skill.ok_or(Error::Missing)?.name.to_lowercase();
    let tx = call.db.begin(Options::default()).await?;
    lock(&tx, &format!("hidden-builtin-skills:{user}")).await?;
    let sql = r#"SELECT "hiddenBuiltinSkills" FROM "user" WHERE "id" = $1"#;
    let row = tx.first(sql, &[user]).await?.ok_or(Error::Missing)?;
    let mut hidden: Vec<String> = row.try_get(0)?;
    if hidden.iter().any(|known| known.to_lowercase() == name) {
        return Ok(tx.commit().await?);
    }
    hidden.push(name);
    let sql = r#"UPDATE "user" SET "hiddenBuiltinSkills" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
    tx.execute(sql, &[user, &hidden, &Timestamp::now()]).await?;
    tx.commit().await?;
    signal(call, None);
    Ok(())
}
