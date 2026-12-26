//! Makes bots out of the agents of other assistants, of bots someone exported and of templates.
//! Mirrors `apps/api/src/bots/agent-import.ts` and the files beside it.
//!
//! Importing keys of model providers and files of a workspace is left to the TypeScript API, which
//! can check keys and write to computers.

mod apps;
mod build;
mod digest;
pub mod groups;
pub mod setup;
pub mod templates;
mod write;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{prefix, trim};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use rakazo_imports::plan::Plan;
use rakazo_imports::selection::Selection;

use crate::auth::session::Actor;
use crate::availability::Kind;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::skills;
use write::{Request, Written};

const BAD: (&str, u16) = ("BAD_REQUEST", 400);
const CONFLICT: (&str, u16) = ("CONFLICT", 409);
const FAILED: (&str, u16) = ("PRECONDITION_FAILED", 412);

const LONGEST_DESCRIPTION: usize = 4000;

/// A refusal with a reason that apps know, and the bot it is about.
fn refused(code: (&'static str, u16), reason: &str, message: &str, bot: Option<&str>) -> Error {
    let mut refused = Refused::new(code.0, code.1, message);
    let mut data = Object::from_iter([("reason", Value::from(reason))]);
    if let Some(bot) = bot {
        data.insert("botId", bot);
    }
    refused.data = data.into();
    refused.into()
}

fn mismatch() -> Error {
    let message = "The selection does not match the files.";
    refused(BAD, "selection_mismatch", message, None)
}

/// The names that something else has already, among what the member's bots reach here.
struct Taken {
    notes: Vec<String>,
    skills: Vec<String>,
    slugs: Vec<String>,
}

impl Taken {
    async fn read(db: &impl Queries, actor: &Actor) -> Result<Self, Error> {
        let Actor { space_id, user_id } = actor;
        let params: [&dyn Param; 2] = [user_id, space_id];
        let sql = r#"SELECT "path" FROM "memory_documents"
            WHERE "userId" = $1 AND "spaceId" = $2 AND "scope" = 'user' AND "botId" IS NULL"#;
        let notes = texts(db, sql, &params).await?;
        let here = Kind::Skill.is_in("skill", "$1", "$2");
        let sql = format!(r#"SELECT "name" FROM "agent_skills" AS skill WHERE {here}"#);
        let mut skills = texts(db, &sql, &params).await?;
        skills.extend(skills::builtin_names().map(str::to_owned));
        let slugs = Self::slugs(db, actor).await?;
        Ok(Self {
            notes,
            skills,
            slugs,
        })
    }

    async fn slugs(db: &impl Queries, actor: &Actor) -> Result<Vec<String>, Error> {
        let here = Kind::Server.is_in("server", "$1", "$2");
        let sql = format!(r#"SELECT "slug" FROM "mcp_servers" AS server WHERE {here}"#);
        texts(db, &sql, &[&actor.user_id, &actor.space_id]).await
    }

    /// Gives what the plan brings names that are free.
    fn resolve(&self, plan: &mut Plan) {
        let notes = self.notes.iter().map(String::as_str);
        plan.rename(notes, self.skills.iter().map(String::as_str));
    }

    /// Each name as one that stays, for text in which some skills are renamed.
    fn kept(&self) -> impl Iterator<Item = (String, String)> {
        self.skills.iter().map(|name| (name.clone(), name.clone()))
    }
}

async fn texts(db: &impl Queries, sql: &str, params: &[&dyn Param]) -> Result<Vec<String>, Error> {
    let rows = db.rows(sql, params).await?;
    let texts = rows.iter().map(|row| row.try_get(0));
    Ok(texts.collect::<Result<_, _>>()?)
}

pub async fn preview(call: &Call, input: &Value) -> Result<Value, Error> {
    Ok(build::of_files(call, input).await?.plan.value())
}

/// Reads the files again, as nothing is kept between the preview and this, and makes the bot.
pub async fn create(call: &Call, input: &Value) -> Result<Value, Error> {
    let chosen = Selection::given(input.at("selection"));
    if !chosen.keys.is_empty() || !chosen.workspace_files.is_empty() {
        return Err(Error::Elsewhere);
    }
    let request = Request {
        key: input.at("importKey").as_str(),
        digest: digest::of(input, &["importKey"]),
        name: given(input, "name"),
        description: given(input, "description"),
        dedicated: input
            .at("computerMode")
            .as_str()
            .map(|mode| mode == "dedicated"),
        color: input.at("color").as_str(),
        avatar_set: input.at("avatarSet").as_str(),
        template: None,
    };
    if let Some(bot) = request.already(call).await? {
        return Ok(bot);
    }
    let built = build::of_files(call, input).await?;
    Ok(request.write(call, &built, &chosen).await?.bot)
}

/// One after another, so that each takes a name those before it left. One that is refused does not
/// stop the rest.
pub async fn create_many(call: &Call, input: &Value) -> Result<Value, Error> {
    let agents = input.at("agents").as_array().unwrap_or_default();
    let has_files = |agent: &Value| {
        let files = agent.at("workspaceFiles").as_array();
        files.is_some_and(|files| !files.is_empty())
    };
    if agents.iter().any(has_files) {
        return Err(Error::Elsewhere);
    }
    let mut made = Vec::with_capacity(agents.len());
    for agent in agents {
        made.push(match one_of_many(call, agent).await {
            Ok(written) => Object::from_iter([("bot", written.bot)]).into(),
            Err(error) => told(error)?,
        });
    }
    Ok(made.into())
}

/// What a refusal says in the list of what was made. Anything that went wrong here ends the import,
/// and so does the address of a server that may not be asked.
fn told(error: Error) -> Result<Value, Error> {
    let mut told = Object::new();
    match error {
        Error::Client(error) => told.insert("error", error.message),
        Error::Refused(refused) if refused.status < 500 => {
            told.insert("error", refused.message);
            if refused.data.as_object().is_some() {
                told.insert("data", refused.data);
            }
        }
        error => return Err(error),
    }
    Ok(told.into())
}

/// Makes a bot of what is chosen unless someone looks.
async fn one_of_many(call: &Call, agent: &Value) -> Result<Written, Error> {
    let built = build::of_files(call, agent).await?;
    let creation = call.services.contract.procedure("bots/importCreate");
    let suggested = Value::from(built.plan.name.as_str());
    // The shape of its name is the one that a member's own choice of it must have.
    let name = creation.and_then(|creation| creation.field("name", &suggested));
    let Some(name) = name.as_ref().and_then(Value::as_str) else {
        let message = "This bot has no name.";
        return Err(refused(BAD, "name_required", message, None));
    };
    let request = Request {
        key: agent.at("importKey").as_str(),
        // The name changes once this bot has it, so the same request is known by its files.
        digest: digest::of(agent, &["importKey", "workspaceFiles"]),
        name,
        description: prefix(trim(&built.plan.description), LONGEST_DESCRIPTION),
        dedicated: Some(false),
        color: None,
        avatar_set: None,
        template: None,
    };
    if let Some(bot) = request.already(call).await? {
        let created = false;
        return Ok(Written { bot, created });
    }
    let chosen = Selection::usual(&built.plan, &[]);
    request.write(call, &built, &chosen).await
}
