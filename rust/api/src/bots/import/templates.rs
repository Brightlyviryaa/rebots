//! Bots made from a template: one that comes with the server, or one that someone here shared.
//! Mirrors `apps/api/src/bots/bot-templates.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use rakazo_connectors::App;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::skills;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;
use rakazo_imports::plan::{
    self, Instruction, Need, Plan, Role, Routine as PlannedRoutine, Skill, Status,
};
use rakazo_imports::selection::Selection;
use rakazo_imports::settings::Routine;
use rakazo_imports::{Source, Trigger, skill};
use tokio::time::Instant;

use super::build::{Built, routine, saved_zone};
use super::write::{Request, Written};
use super::{CONFLICT, FAILED, digest, refused};
use crate::auth::session::Actor;
use crate::availability::Kind;
use crate::bots::sharing;
use crate::integrations::apps::wanted;
use crate::integrations::connections::{Id, catalog};
use crate::onboarding::LISTING;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

/// How the import key of a template's bot starts, which no other import has.
const KEY: &str = "template:";

static BUILTINS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let templates: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../../generated/bot-templates.json"))
            .unwrap_or_default();
    templates.into_iter().map(Value::from).collect()
});

fn key(template: &Value) -> String {
    format!("{KEY}{}", given(template, "id"))
}

/// Every template, each with the bot that was made from it as long as that is there.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let shared = sharing::approved(call, None).await?;
    let builtin = BUILTINS.iter().map(|template| (template, false));
    let shared = shared.iter().map(|template| (template, true));
    let templates: Vec<_> = builtin.chain(shared).collect();
    let keys: Vec<String> = templates.iter().map(|(one, _)| key(one)).collect();
    let sql = r#"SELECT import."importKey", import."botId" FROM "agent_imports" AS import
        JOIN "bots" AS bot ON bot."id" = import."botId" AND bot."archivedAt" IS NULL
        WHERE import."spaceId" = $1 AND import."userId" = $2 AND import."source" = 'template'
            AND import."importKey" = ANY($3)"#;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let mut bots: HashMap<String, String> = HashMap::new();
    for row in call.db.rows(sql, &[space, user, &keys]).await? {
        bots.insert(row.try_get(0)?, row.try_get(1)?);
    }
    let listed = templates.into_iter().zip(&keys);
    let listed = listed.map(|((template, is_shared), key)| {
        let mut listed = template.as_object().cloned().unwrap_or_default();
        listed.insert("botId", bots.get(key).map(String::as_str));
        listed.insert("community", is_shared);
        Value::from(listed)
    });
    Ok(listed.collect::<Vec<_>>().into())
}

/// A skill of the member that a template's bot uses as it is.
struct Reused {
    id: String,
    name: String,
    content: String,
}

/// What has to be as it was once the bot is written.
pub struct Template {
    id: String,
    key: String,
    version: i32,
    reused: Vec<Reused>,
    /// The apps it works best with, of those this server connects.
    pub apps: Vec<(Id, App)>,
}

fn changed() -> Error {
    let message = "This template changed. Look at it again before creating the bot.";
    refused(FAILED, "template_changed", message, None)
}

impl Template {
    pub async fn assert_unchanged(&self, call: &Call, tx: &Transaction) -> Result<(), Error> {
        if self.id.starts_with(sharing::LISTED) {
            self.assert_listed(tx).await?;
        }
        self.keep_skills(tx).await?;
        // An archived bot is no longer the template's: its record makes way for the new one's.
        let sql = r#"DELETE FROM "agent_imports" AS import USING "bots" AS bot
            WHERE import."spaceId" = $1 AND import."userId" = $2 AND import."importKey" = $3
                AND bot."id" = import."botId" AND bot."archivedAt" IS NOT NULL"#;
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        tx.execute(sql, &[space, user, &self.key]).await?;
        Ok(())
    }

    /// Holds the listing, which others share across Spaces, until the bot is written.
    async fn assert_listed(&self, tx: &Transaction) -> Result<(), Error> {
        let reason = "verify shared bot template before creating bot";
        let system = tx.elevate(reason).await?;
        // The bot first, then the request, as reviewing and withdrawing take them, so none wait on
        // each other.
        let sql = r#"SELECT 1 FROM "bots" AS bot
            WHERE bot."archivedAt" IS NULL AND bot."id" IN (
                SELECT "botId" FROM "bot_template_shares" WHERE "templateId" = $1 AND "status" = 'approved'
            ) FOR SHARE OF bot"#;
        system.rows(sql, &[&self.id]).await?;
        let sql = r#"SELECT share."version" FROM "bot_template_shares" AS share
            JOIN "bots" AS bot ON bot."id" = share."botId"
            WHERE share."templateId" = $1 AND share."status" = 'approved' AND bot."archivedAt" IS NULL
            FOR SHARE OF share"#;
        let row = system.first(sql, &[&self.id]).await?;
        system.restore().await?;
        let version: Option<i32> = row.map(|row| row.try_get(0)).transpose()?.flatten();
        if version == Some(self.version) {
            Ok(())
        } else {
            Err(changed())
        }
    }

    /// Nobody changes or deletes a skill the bot uses before it is written.
    async fn keep_skills(&self, tx: &Transaction) -> Result<(), Error> {
        if self.reused.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = self.reused.iter().map(|skill| skill.id.clone()).collect();
        let sql =
            r#"SELECT "id", "name", "content" FROM "agent_skills" WHERE "id" = ANY($1) FOR SHARE"#;
        let mut kept: HashSet<(String, String, String)> = HashSet::new();
        for row in tx.rows(sql, &[&ids]).await? {
            kept.insert((row.try_get(0)?, row.try_get(1)?, row.try_get(2)?));
        }
        let mut reused = self.reused.iter();
        if reused.all(|Reused { id, name, content }| {
            kept.contains(&(id.clone(), name.clone(), content.clone()))
        }) {
            return Ok(());
        }
        let message = "A skill this bot uses just changed. Try again.";
        Err(refused(CONFLICT, "skill_changed", message, None))
    }
}

fn list_of<'a>(template: &'a Value, name: &str) -> &'a [Value] {
    template.at(name).as_array().unwrap_or_default()
}

/// The same plan that an import has. Its routines start switched off.
fn plan(call: &Call, template: &Value, zone: &str) -> Result<Built, Error> {
    let name = given(template, "name");
    let mut skills = Vec::new();
    for item in list_of(template, "skills") {
        let (name, description) = (given(item, "name"), given(item, "description"));
        skills.push(Skill {
            id: name.into(),
            title: name.into(),
            name: name.into(),
            description: description.into(),
            content: skills::write(name, description, given(item, "body"), None)?,
            warnings: Vec::new(),
            status: Status::Ready,
            has_key: false,
        });
    }
    let mut routines = Vec::new();
    let mut inputs = HashMap::new();
    for (at, item) in list_of(template, "routines").iter().enumerate() {
        let crons = list_of(item, "crons").iter().filter_map(Value::as_str);
        let crons: Vec<String> = crons.map(str::to_owned).collect();
        let content = format!("{} ({zone})\n\n{}", crons.join(", "), given(item, "prompt"));
        let one = Routine {
            id: format!("routine-{at}"),
            name: given(item, "name").into(),
            prompt: given(item, "prompt").into(),
            trigger: Trigger::Schedule(crons),
            zone: None,
            warnings: Vec::new(),
        };
        let input = routine(call, &one, zone);
        let wrong = || Failure::new("A routine of a bot template cannot be created");
        inputs.insert(one.id.clone(), input.ok_or_else(wrong)?);
        routines.push(PlannedRoutine {
            id: one.id,
            title: one.name,
            content,
            warnings: Vec::new(),
            status: Status::NeedsSetup(vec![Need::TurnOn]),
        });
    }
    let instructions = Instruction {
        id: "instructions".into(),
        title: name.into(),
        content: given(template, "instructions").into(),
        role: Role::Working,
        is_stock: false,
        has_key: false,
        mentions: Vec::new(),
    };
    let built = Built::of(Plan {
        source: Source::Template,
        name: name.into(),
        description: given(template, "description").into(),
        instructions: vec![instructions],
        memory: Vec::new(),
        skills,
        model: None,
        servers: Vec::new(),
        routines,
        keys: Vec::new(),
        leftovers: Vec::new(),
        workspace_files: Vec::new(),
        skipped: Vec::new(),
    });
    Ok(Built {
        routines: inputs,
        ..built
    })
}

/// Whether a skill has this name, or the one it got because this one was taken.
fn is_copy(name: &str, of: &str) -> bool {
    let (Some(start), Some(rest)) = (name.get(..of.len()), name.get(of.len()..)) else {
        return false;
    };
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    start.eq_ignore_ascii_case(of)
        && (rest.is_empty() || rest.strip_prefix('-').is_some_and(is_number))
}

/// The skills that an earlier bot of this template brought and that nobody changed since, each
/// with the name the template has for it.
async fn reusable(
    db: &impl Queries,
    actor: &Actor,
    planned: &[plan::Skill],
) -> Result<Vec<(String, Reused)>, Error> {
    if planned.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<String> = planned.iter().map(|skill| skill.name.clone()).collect();
    // One of a plugin can go away without this bot.
    let sql = format!(
        r#"SELECT skill."id", skill."name", skill."content" FROM "agent_skills" AS skill
        WHERE skill."source" = 'user' AND {} AND EXISTS (
            SELECT 1 FROM unnest($3::text[]) AS wanted("name")
            WHERE starts_with(lower(skill."name"), lower(wanted."name"))
        ) ORDER BY skill."createdAt""#,
        Kind::Skill.is_in("skill", "$1", "$2")
    );
    let params: [&dyn Param; 3] = [&actor.user_id, &actor.space_id, &names];
    let rows = db.rows(&sql, &params).await?;
    let mut reused = Vec::new();
    for skill in planned {
        for row in &rows {
            let (name, content): (&str, &str) = (row.try_get(1)?, row.try_get(2)?);
            if is_copy(name, &skill.name) && content == skill::rename(&skill.content, name) {
                let found = Reused {
                    id: row.try_get(0)?,
                    name: name.into(),
                    content: content.into(),
                };
                reused.push((skill.name.clone(), found));
                break;
            }
        }
    }
    Ok(reused)
}

/// Makes the template's bot like that of an import. Nothing is connected or run for the member.
pub async fn create(call: &Call, input: &Value) -> Result<Value, Error> {
    let id = given(input, "templateId");
    let known = BUILTINS.iter().find(|one| given(one, "id") == id);
    let template = match known {
        Some(template) => Some(template.clone()),
        None if id.starts_with(sharing::LISTED) => {
            sharing::approved(call, Some(id)).await?.into_iter().next()
        }
        None => None,
    };
    let missing = || Refused::new("NOT_FOUND", 404, "No template has that id.");
    let template = template.ok_or_else(missing)?;
    let key = key(&template);
    // The same for every version, so that its bot is found again whatever changed.
    let asked = Object::from_iter([("templateId", Value::from(id))]);
    let mut request = Request {
        key: Some(&key),
        digest: digest::of(&asked.into(), &[]),
        name: input
            .at("name")
            .as_str()
            .unwrap_or_else(|| given(&template, "name")),
        description: given(&template, "description"),
        dedicated: None,
        color: None,
        avatar_set: None,
        template: None,
    };
    let written = match request.already(call).await? {
        Some(bot) => {
            let created = false;
            Written { bot, created }
        }
        None => {
            let (built, chosen, unchanged) = build(call, input, &template, key.clone()).await?;
            request.template = Some(unchanged);
            request.write(call, &built, &chosen).await?
        }
    };
    let answer = Object::from_iter([("bot", written.bot), ("created", written.created.into())]);
    Ok(answer.into())
}

async fn build(
    call: &Call,
    input: &Value,
    template: &Value,
    key: String,
) -> Result<(Built, Selection, Template), Error> {
    let version = template.at("version").as_number();
    if version != input.at("version").as_number() {
        return Err(changed());
    }
    let names = list_of(template, "apps").iter().filter_map(Value::as_str);
    let names: Vec<&str> = names.collect();
    let mut apps = Vec::new();
    if !names.is_empty() {
        let offered = catalog::of_all(call, Instant::now() + LISTING).await;
        let found = names
            .iter()
            .filter_map(|name| wanted(&offered, name, |(_, app)| app));
        apps.extend(found.cloned());
    }
    let mut built = plan(call, template, &saved_zone(call).await?)?;
    let reused = reusable(&call.db, &call.actor, &built.plan.skills).await?;
    built.plan.skills.retain(|skill| {
        let mut reused = reused.iter();
        !reused.any(|(name, _)| *name == skill.name)
    });
    built.reused = reused
        .iter()
        .map(|(name, found)| (name.clone(), found.name.clone()))
        .collect();
    let chosen = Selection {
        instructions: vec!["instructions".into()],
        skills: built.plan.skills.iter().map(|one| one.id.clone()).collect(),
        routines: built
            .plan
            .routines
            .iter()
            .map(|one| one.id.clone())
            .collect(),
        ..Selection::default()
    };
    let unchanged = Template {
        id: given(template, "id").into(),
        key,
        #[expect(clippy::cast_possible_truncation, reason = "a version is an int4")]
        version: version.unwrap_or_default() as i32,
        reused: reused.into_iter().map(|(_, found)| found).collect(),
        apps,
    };
    Ok((built, chosen, unchanged))
}
