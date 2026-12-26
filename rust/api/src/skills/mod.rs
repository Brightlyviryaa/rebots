//! Skills that members, organizations and plugins keep, and those that come with the server.
//! Mirrors `apps/api/src/bots/agent-skills.ts` and the listing half of
//! `packages/adapters/src/tools/skill-tools.ts`.

pub mod change;
mod rename;

use std::collections::HashSet;
use std::sync::LazyLock;

use rakazo_contract::value::{Object, Value};
use rakazo_core::skills;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use crate::auth::session::Actor;
use crate::availability::{Availability, Kind};
use crate::organizations::{self, Sharing};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How the id of a skill that comes with the server starts.
const BUILTIN: &str = "builtin:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    User,
    Builtin,
    Plugin,
}

impl Source {
    fn of(stored: &str) -> Self {
        match stored {
            "builtin" => Self::Builtin,
            "plugin" => Self::Plugin,
            _ => Self::User,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Builtin => "builtin",
            Self::Plugin => "plugin",
        }
    }
}

pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The whole `SKILL.md`, where it was asked for.
    pub content: String,
    source: Source,
    organization: Option<String>,
    install: Option<String>,
    /// Nothing for one that comes with the server, which is everywhere.
    availability: Option<Availability>,
    created: Timestamp,
    updated: Timestamp,
}

/// The name, the description and the content of each skill that comes with the server.
static BUILTINS: LazyLock<Vec<[String; 3]>> = LazyLock::new(|| {
    let skills: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../generated/skills.json")).unwrap_or_default();
    let skills = skills.iter().map(|skill| {
        ["name", "description", "content"]
            .map(|field| {
                skill
                    .get(field)
                    .and_then(|text| text.as_str())
                    .unwrap_or_default()
            })
            .map(str::to_owned)
    });
    skills.collect()
});

/// Whether a skill that comes with the server has this name.
pub fn is_builtin(name: &str) -> bool {
    let name = name.to_lowercase();
    BUILTINS.iter().any(|[own, ..]| own.to_lowercase() == name)
}

pub fn builtin_names() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().map(|[name, ..]| name.as_str())
}

fn builtins() -> impl Iterator<Item = Skill> {
    BUILTINS.iter().map(|[name, description, content]| Skill {
        id: format!("{BUILTIN}{name}"),
        name: name.clone(),
        description: description.clone(),
        content: content.clone(),
        source: Source::Builtin,
        organization: None,
        install: None,
        availability: None,
        created: Timestamp(0),
        updated: Timestamp(0),
    })
}

/// The skills that come with the server, without those the member does not want.
async fn builtins_for(db: &impl Queries, user_id: &str) -> Result<Vec<Skill>, Error> {
    let sql = r#"SELECT "hiddenBuiltinSkills" FROM "user" WHERE "id" = $1"#;
    let row = db.first(sql, &[&user_id]).await?;
    let hidden: Vec<String> = row
        .map(|row| row.try_get(0))
        .transpose()?
        .unwrap_or_default();
    let hidden: HashSet<_> = hidden.iter().map(|name| name.to_lowercase()).collect();
    let shown = builtins().filter(|skill| !hidden.contains(&skill.name.to_lowercase()));
    Ok(shown.collect())
}

/// What a row of `skill` holds. `content` is what is read as its content.
fn columns(content: &str) -> String {
    let (placed, id) = Kind::Skill.placed();
    format!(
        r#"skill."id", skill."name", skill."description", {content}, skill."source",
            skill."organizationId", skill."installId", skill."spaceId", skill."allSpaces",
            ARRAY(SELECT placed."spaceId" FROM {placed} AS placed WHERE placed.{id} = skill."id" ORDER BY placed."spaceId"),
            skill."createdAt", skill."updatedAt""#
    )
}

impl Skill {
    fn read(row: &Row) -> Result<Self, Error> {
        let source: String = row.try_get(4)?;
        let home: Option<String> = row.try_get(7)?;
        let home = home.filter(|home| !home.is_empty());
        let further = row.try_get(9)?;
        Ok(Self {
            id: row.try_get(0)?,
            name: row.try_get(1)?,
            description: row.try_get(2)?,
            content: row.try_get(3)?,
            source: Source::of(&source),
            organization: row.try_get(5)?,
            install: row.try_get(6)?,
            availability: Some(Availability::new(home.as_deref(), row.try_get(8)?, further)),
            created: row.try_get(10)?,
            updated: row.try_get(11)?,
        })
    }

    /// Whether only what brought it changes it.
    fn is_fixed(&self) -> bool {
        self.source != Source::User
    }

    /// Whether a member wrote it for themselves.
    pub fn is_written_by_member(&self) -> bool {
        self.source == Source::User && self.organization.is_none()
    }

    /// Whether an organization that does without its members' own plugins does without it.
    pub fn is_personal_plugin(&self) -> bool {
        self.source == Source::Plugin && self.organization.is_none()
    }

    /// What a list says of it. `managed` is the organization whose skills the member can change.
    fn listed(&self, managed: Option<&str>) -> Object {
        let is_others = self
            .organization
            .as_deref()
            .is_some_and(|own| managed != Some(own));
        let mut shown: Object = [
            ("id", Value::from(&*self.id)),
            ("name", self.name.as_str().into()),
            ("description", self.description.as_str().into()),
            ("source", self.source.name().into()),
            ("readOnly", (self.is_fixed() || is_others).into()),
        ]
        .into_iter()
        .collect();
        if let Some(install) = &self.install {
            shown.insert("installId", Value::from(install.as_str()));
        }
        if self.organization.is_some() {
            shown.insert("organization", Value::from(true));
        } else if let Some(availability) = &self.availability {
            shown.insert("availability", availability.clone().shown());
        }
        shown
    }

    fn shown(&self, managed: Option<&str>) -> Value {
        let mut shown = self.listed(managed);
        shown.insert("content", Value::from(self.content.as_str()));
        shown.insert("createdAt", Value::from(self.created.iso()));
        shown.insert("updatedAt", Value::from(self.updated.iso()));
        shown.into()
    }
}

/// The skills a member can use in a Space besides those that come with the server, in the order
/// runs look them up: of two with one name, the first is the one that is used.
async fn available(
    db: &impl Queries,
    actor: &Actor,
    content: &str,
    id: Option<&str>,
) -> Result<Vec<Skill>, Error> {
    let Sharing {
        organization,
        personal_plugins,
    } = organizations::sharing(db, actor).await?;
    let here = Kind::Skill.is_in("skill", "$1", "$2");
    let sql = format!(
        r#"SELECT {} FROM "agent_skills" AS skill
        WHERE ({here} OR skill."organizationId" = $3)
            AND ($4 OR NOT (skill."source" = 'plugin' AND skill."organizationId" IS NULL))
            AND ($5::text IS NULL OR skill."id" = $5)
        ORDER BY skill."organizationId" ASC NULLS FIRST, skill."name", skill."id""#,
        columns(content)
    );
    let params: [&dyn Param; 5] = [
        &actor.user_id,
        &actor.space_id,
        &organization,
        &personal_plugins,
        &id,
    ];
    let rows = db.rows(&sql, &params).await?;
    rows.iter().map(Skill::read).collect()
}

/// What [`available`] finds, with what each skill says.
pub async fn kept(db: &impl Queries, actor: &Actor) -> Result<Vec<Skill>, Error> {
    available(db, actor, WITH_CONTENT, None).await
}

const WITH_CONTENT: &str = r#"skill."content""#;
const WITHOUT_CONTENT: &str = "''";

/// A member's own skill comes before one of that name that comes with the server.
fn merged<T>(builtins: Vec<T>, own: Vec<T>, name_of: impl Fn(&T) -> &str) -> Vec<T> {
    let names: HashSet<_> = own
        .iter()
        .map(|skill| skills::key(name_of(skill)))
        .collect();
    let builtins = builtins.into_iter();
    let builtins = builtins.filter(|skill| !names.contains(&skills::key(name_of(skill))));
    builtins.chain(own).collect()
}

/// Every skill that a run of the member can use, with what it says.
pub async fn usable(db: &impl Queries, actor: &Actor) -> Result<Vec<Skill>, Error> {
    let own = available(db, actor, WITH_CONTENT, None).await?;
    let builtins = builtins_for(db, &actor.user_id).await?;
    Ok(merged(builtins, own, |skill| &skill.name))
}

async fn visible(db: &impl Queries, actor: &Actor, id: &str) -> Result<Skill, Error> {
    let found = available(db, actor, WITH_CONTENT, Some(id)).await?;
    found.into_iter().next().ok_or(Error::Missing)
}

async fn view(call: &Call, skill: &Skill) -> Result<Value, Error> {
    let managed = match skill.organization {
        Some(_) => organizations::managed(&call.db, &call.actor).await?,
        None => None,
    };
    Ok(skill.shown(managed.as_deref()))
}

pub async fn list(call: &Call) -> Result<Value, Error> {
    let Call { db, actor, .. } = call;
    let own = available(db, actor, WITHOUT_CONTENT, None).await?;
    let managed = if own.iter().any(|skill| skill.organization.is_some()) {
        organizations::managed(db, actor).await?
    } else {
        None
    };
    let skills = merged(builtins_for(db, &actor.user_id).await?, own, |skill| {
        &skill.name
    });
    let skills = skills.iter().map(|skill| skill.listed(managed.as_deref()));
    Ok(skills.collect::<Vec<_>>().into())
}

/// A skill by its id, or by its name as a prompt gives it.
pub async fn get(call: &Call, id: Option<&str>, name: &str) -> Result<Value, Error> {
    let Call { db, actor, .. } = call;
    if let Some(id) = id.filter(|id| !id.is_empty()) {
        if !id.starts_with(BUILTIN) {
            return view(call, &visible(db, actor, id).await?).await;
        }
        let builtins = builtins_for(db, &actor.user_id).await?;
        let found = builtins.iter().find(|skill| skill.id == id);
        return Ok(found.ok_or(Error::Missing)?.shown(None));
    }
    let own = available(db, actor, WITH_CONTENT, None).await?;
    if let Some(skill) = skills::find(&own, name, |skill| &skill.name) {
        return view(call, skill).await;
    }
    let builtins = builtins_for(db, &actor.user_id).await?;
    let found = skills::find(&builtins, name, |skill| &skill.name);
    Ok(found.ok_or(Error::Missing)?.shown(None))
}
