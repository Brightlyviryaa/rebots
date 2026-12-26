//! Makes the bot of an import with everything that was chosen, or nothing at all. Mirrors
//! `writeImportedBot` in `apps/api/src/bots/agent-import.ts`.

use std::collections::HashSet;

use indexmap::IndexMap;
use rakazo_connectors::App;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::length;
use rakazo_core::skills::{rename, rename_routine};
use rakazo_db::query::{Isolation, Options, Queries, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};
use rakazo_imports::plan::{
    self, Instruction, Leftover, Memory, Need, Plan, Routine, Skill, Status, Warning,
};
use rakazo_imports::selection::Selection;
use rakazo_imports::{combined, leftovers};

use super::build::{Built, RECONNECT, Server, free_slug, title};
use super::templates::Template;
use super::{BAD, CONFLICT, FAILED, Taken, apps, mismatch, refused};
use crate::bots::create::{New, assert_may, insert_in};
use crate::computers::assign;
use crate::integrations::apps::card;
use crate::integrations::connections::Id;
use crate::integrations::permits::assert_tool;
use crate::integrations::servers::create::{Config, bring, prepare};
use crate::integrations::servers::kept::Sealed;
use crate::memory;
use crate::models::bot::Saved;
use crate::roster::bots::{self as roster, Which};
use crate::routines::create::{self as routines, assert_schedule};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::skills::change as skills;
use crate::threads::{self, Event, Note};

const LONGEST_INSTRUCTIONS: usize = 20_000;
const TOO_LONG: &str = "Instructions can be at most 20000 characters. Import fewer files.";
const TOO_LONG_RENAMED: &str = "Instructions can be at most 20000 characters, and renaming a skill that shares a name with one of yours takes these past it. Rename your skill, then try again.";

/// The bot to make.
pub struct Request<'a> {
    /// Asked again with the same key, nothing more is made.
    pub key: Option<&'a str>,
    /// Tells whether what is asked with a key is the same.
    pub digest: String,
    pub name: &'a str,
    pub description: &'a str,
    pub dedicated: Option<bool>,
    pub color: Option<&'a str>,
    pub avatar_set: Option<&'a str>,
    /// What it is made from, where that can change.
    pub template: Option<Template>,
}

pub struct Written {
    pub bot: Value,
    /// Whether it is new, rather than what the key was used for before.
    pub created: bool,
}

/// Something of a plan that can be chosen.
trait Item {
    fn id(&self) -> &str;

    fn warnings(&self) -> &[Warning] {
        &[]
    }

    fn status(&self) -> Option<&Status> {
        None
    }
}

macro_rules! items {
    ($($item:ty),* ; $($checked:ty),*) => {
        $(impl Item for $item {
            fn id(&self) -> &str {
                &self.id
            }
        })*
        $(impl Item for $checked {
            fn id(&self) -> &str {
                &self.id
            }

            fn warnings(&self) -> &[Warning] {
                &self.warnings
            }

            fn status(&self) -> Option<&Status> {
                Some(&self.status)
            }
        })*
    };
}

items!(Instruction, Memory, Leftover; Skill, plan::Server, Routine);

/// What was chosen, in the plan's order.
fn selected<'a, T: Item>(items: &'a [T], ids: &[String]) -> Result<Vec<&'a T>, Error> {
    let known: HashSet<&str> = items.iter().map(Item::id).collect();
    let chosen: HashSet<&str> = ids.iter().map(String::as_str).collect();
    if chosen.len() != ids.len() || !chosen.is_subset(&known) {
        return Err(mismatch());
    }
    let picked: Vec<&T> = items
        .iter()
        .filter(|item| chosen.contains(item.id()))
        .collect();
    let refuse = |message| Err(refused(BAD, "cannot_run_here", message, None));
    let mut warnings = picked.iter().flat_map(|item| item.warnings());
    if warnings.any(|warning| *warning == Warning::UnsupportedCommand) {
        return refuse("That MCP server cannot run here.");
    }
    let mut states = picked.iter().filter_map(|item| item.status());
    if states.any(|status| matches!(status, Status::Unsupported(_))) {
        return refuse("That item cannot work here.");
    }
    Ok(picked)
}

/// A server that was checked, with its credentials sealed.
struct Prepared<'a> {
    config: Config,
    sealed: Option<Sealed>,
    needs: &'a [Need],
}

/// What was chosen and checked, before anything is written.
struct Chosen<'a> {
    instructions: String,
    /// The notes, by their id, that become the bot's own, and those of the Space.
    notes: IndexMap<&'a str, bool>,
    skills: HashSet<&'a str>,
    model: Option<&'a plan::Model>,
    servers: Vec<Prepared<'a>>,
    routines: Vec<&'a Value>,
    /// The title and the text of each.
    leftovers: Vec<(&'a str, &'a str)>,
    /// The names of servers that members may not have here.
    blocked: Vec<String>,
    apps: Vec<(Id, App)>,
}

impl<'a> Chosen<'a> {
    async fn of(call: &Call, built: &'a Built, asked: &'a Selection) -> Result<Self, Error> {
        let plan = &built.plan;
        let instructions = selected(&plan.instructions, &asked.instructions)?;
        let instructions = combined::instructions(plan.source, &instructions);
        if length(&instructions) > LONGEST_INSTRUCTIONS {
            return Err(refused(BAD, "instructions_too_long", TOO_LONG, None));
        }
        let ids: Vec<String> = asked.memory.iter().map(|(id, _)| id.clone()).collect();
        selected(&plan.memory, &ids)?;
        let skills = selected(&plan.skills, &asked.skills)?;
        let chosen = selected(&plan.servers, &asked.servers)?;
        let is_chosen = |server: &&Server| chosen.iter().any(|item| item.id == server.id);
        let chosen = built.servers.iter().filter(is_chosen).collect();
        let (apps, mut servers) = apps::split(call, chosen).await;
        let mut blocked = Vec::new();
        if !built.allows_servers {
            // The bot tells of those whose provider does not answer now.
            blocked = servers.iter().map(|server| title(&server.title)).collect();
            servers.clear();
        }
        let chosen = selected(&plan.routines, &asked.routines)?.into_iter();
        let routines: Vec<_> = chosen
            .filter_map(|item| built.routines.get(&item.id))
            .collect();
        let chosen = selected(&plan.leftovers, &asked.leftovers)?.into_iter();
        let leftovers = chosen.map(|item| {
            let read = built.leftovers.get(&item.id).unwrap_or(&item.content);
            (item.title.as_str(), read.as_str())
        });
        let model = plan.model.as_ref().filter(|_| asked.model);
        if asked.model && model.is_none_or(|model| model.status != "ready") {
            let message = "Connect this model's provider first.";
            return Err(refused(BAD, "model_needs_key", message, None));
        }
        for routine in &routines {
            assert_schedule(routine)?;
        }
        // Before any secret is stored.
        assert_may(&call.db, &call.actor).await?;
        if !servers.is_empty() {
            assert_tool(&call.db, &call.actor, &[]).await?;
        }
        let mut prepared = Vec::with_capacity(servers.len());
        for server in servers {
            let status = plan.servers.iter().find(|item| item.id == server.id);
            let config = named(&server.config, &server.slug);
            prepared.push(Prepared {
                sealed: prepare(call, &config.settings).await?,
                needs: status.map_or(&[], |item| item.status.needs()),
                config,
            });
        }
        Ok(Self {
            instructions,
            notes: asked
                .memory
                .iter()
                .map(|(id, to_bot)| (id.as_str(), *to_bot))
                .collect(),
            skills: skills.into_iter().map(Item::id).collect(),
            model,
            servers: prepared,
            routines,
            leftovers: leftovers.collect(),
            blocked,
            apps,
        })
    }
}

/// The server under a free slug, which is its name too where that is another one.
fn named(config: &Config, slug: &str) -> Config {
    let mut config = config.clone();
    if config.slug != slug {
        config.name = slug.to_owned();
        config.slug = slug.to_owned();
    }
    config
}

/// What bots read last of all notes has the oldest time: logs first, then what is known of the
/// member, and then the index.
fn rank(path: &str) -> u8 {
    match path {
        memory::INDEX => 2,
        "USER.md" => 1,
        _ => 0,
    }
}

/// The chat of the new bot while it is made.
struct Chat<'a> {
    call: &'a Call,
    tx: &'a Transaction,
    bot: &'a str,
    thread: String,
    /// Where each event stands that others hear of once everything is saved.
    events: Vec<i32>,
    /// What is left to do for what was imported.
    setup: Vec<Value>,
}

impl Chat<'_> {
    async fn say(&mut self, blocks: Vec<Value>) -> Result<(), Error> {
        let db = &self.call.services.db;
        let note = Note {
            thread_id: &self.thread,
            bot_id: None,
            role: "bot",
            unread: true,
            blocks: blocks.clone().into(),
        };
        let id = threads::note(db, self.tx, note).await?;
        let place = (
            self.call.actor.space_id.as_str(),
            self.thread.as_str(),
            self.bot,
        );
        let event = Event::of_message(place, "thread.message.created", (&id, blocks));
        self.events.push(threads::append(db, self.tx, event).await?);
        Ok(())
    }

    fn needs(&mut self, kind: &str, fields: &[(&str, &str)], needs: &[Need]) {
        if needs.is_empty() {
            return;
        }
        let needs: Vec<Value> = needs.iter().map(Need::value).collect();
        let mut item = Object::from_iter([("kind", Value::from(kind))]);
        for (name, value) in fields {
            item.insert(*name, *value);
        }
        item.insert("needs", needs);
        self.setup.push(item.into());
    }
}

/// What is told of the bot once it is saved.
struct Made {
    id: String,
    thread: String,
    events: Vec<i32>,
    /// The names of its routines.
    routines: Vec<String>,
}

fn just_taken(error: Error, what: &str) -> Error {
    if !error.is_unique_violation() {
        return error;
    }
    let message = format!("{what} with that name was just added. Try again.");
    refused(CONFLICT, "name_just_taken", &message, None)
}

impl Request<'_> {
    /// The bot this key made before. Another request with it is refused.
    pub async fn already(&self, call: &Call) -> Result<Option<Value>, Error> {
        let Some(key) = self.key.filter(|key| !key.is_empty()) else {
            return Ok(None);
        };
        let sql = r#"SELECT "botId", "requestDigest" FROM "agent_imports"
            WHERE "spaceId" = $1 AND "userId" = $2 AND "importKey" = $3"#;
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let Some(row) = call.db.first(sql, &[space, user, &key]).await? else {
            return Ok(None);
        };
        let bots = roster::list(call, Which::One(row.try_get(0)?)).await?;
        let bot = bots.into_iter().next();
        if row.try_get::<_, Option<&str>>(1)? != Some(&self.digest) {
            let message = "This import was already used with different files or choices.";
            let bot = bot.as_ref().and_then(|bot| bot.at("id").as_str());
            return Err(refused(FAILED, "import_reused", message, bot));
        }
        Ok(bot)
    }

    pub async fn write(
        &self,
        call: &Call,
        built: &Built,
        asked: &Selection,
    ) -> Result<Written, Error> {
        let chosen = Chosen::of(call, built, asked).await?;
        let kind = assign::kind(call).await?;
        let space = &call.actor.space_id;
        call.services.db.vault().load_keys(space).await;
        let made = retry_conflicts(|| self.write_once(call, &kind, built, &chosen)).await;
        let made = match made {
            // Another request with the same key was first.
            Err(error) if error.is_unique_violation() => {
                let bot = self.already(call).await?.ok_or(error)?;
                let created = false;
                return Ok(Written { bot, created });
            }
            made => made?,
        };
        let bot = roster::made(call, &made.id).await?;
        for seq in &made.events {
            call.services.signals.thread_changed(&made.thread, *seq);
        }
        // Everything is saved, so nothing that fails from here on fails the import.
        for name in &made.routines {
            let payload = [("name", name.as_str())].into_iter().collect();
            let said = threads::say(call, &made.thread, &made.id, "routine.created", payload);
            if let Err(error) = said.await {
                let log = &call.services.log;
                log.error("imported routine notice", &error.into_failure(), &[]);
            }
        }
        let created = true;
        Ok(Written { bot, created })
    }

    async fn write_once(
        &self,
        call: &Call,
        kind: &str,
        built: &Built,
        chosen: &Chosen<'_>,
    ) -> Result<Made, Error> {
        let options = Options {
            isolation: Isolation::Serializable,
            ..Options::default()
        };
        let tx = call.db.begin(options).await?;
        let avatar_set = self.avatar_set.or(built.avatar_set.as_deref());
        let new = New {
            id: None,
            key: None,
            name: self.name,
            description: self.description,
            instructions: &chosen.instructions,
            heard: true,
            checks_in: None,
            manages_fleet: None,
            reply_mode: None,
            private: false,
            avatar: self.color.or(built.color.as_deref()),
            family: None,
            style: avatar_set.map(|set| (set, None)),
            dedicated: self.dedicated,
            model: Saved {
                provider: chosen.model.map(|model| model.provider.clone()),
                model: chosen.model.map(|model| model.model.clone()),
                ..Saved::default()
            },
            disabled: &[],
        };
        let bot = Box::pin(insert_in(call, &tx, kind, &new)).await?;
        if let Some(template) = &self.template {
            template.assert_unchanged(call, &tx).await?;
        }
        let sql =
            r#"SELECT "id" FROM "threads" WHERE "spaceId" = $1 AND "userId" = $2 AND "botId" = $3"#;
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let row = tx.first(sql, &[space, user, &bot]).await?;
        let mut chat = Chat {
            call,
            tx: &tx,
            bot: &bot,
            thread: row.ok_or(Error::Missing)?.try_get(0)?,
            events: Vec::new(),
            setup: Vec::new(),
        };
        // Names may have been taken since the preview, and none more are until this is saved.
        let taken = Taken::read(&tx, &call.actor).await?;
        let mut plan = built.plan.clone();
        taken.resolve(&mut plan);
        chosen.add_notes(&chat, &plan).await?;
        chosen.add_skills(&mut chat, &plan).await?;
        let servers = chosen.add_servers(&mut chat, &taken).await?;
        // By every name that is known, so that no name is found inside of another.
        let renamed = plan.skills.iter().filter(|item| !item.title.is_empty());
        let renamed = renamed.map(|item| {
            let is_new = chosen.skills.contains(item.id.as_str());
            let name = if is_new { &item.name } else { &item.title };
            (item.title.clone(), name.clone())
        });
        let names: IndexMap<_, _> = taken
            .kept()
            .chain(renamed)
            .chain(built.reused.iter().cloned())
            .collect();
        let names: Vec<(String, String)> = names.into_iter().collect();
        chosen.rename_instructions(&chat, &names).await?;
        let routines = chosen.add_routines(&mut chat, &names).await?;
        if let Some(model) = plan.model.as_ref()
            && model.status == "needs_key"
            && chosen.model.is_none()
        {
            let item = Object::from_iter([
                ("kind", Value::from("model")),
                ("title", model.title.as_str().into()),
                ("provider", model.provider.as_str().into()),
                ("providerName", model.provider_name.as_str().into()),
            ]);
            chat.setup.push(item.into());
        }
        let template = self.template.iter().flat_map(|template| &template.apps);
        let apps = template.chain(&chosen.apps);
        let apps = apps.filter(|(_, app)| !app.connected);
        let cards: Vec<Value> = apps.map(|(id, app)| card(id.name(), app).into()).collect();
        if !cards.is_empty() {
            chat.say(cards).await?;
        }
        if !chat.setup.is_empty() {
            let items = std::mem::take(&mut chat.setup);
            let list = Object::from_iter([
                ("kind", Value::from("import_setup")),
                ("items", items.into()),
            ]);
            chat.say(vec![list.into()]).await?;
        }
        chosen.hand_over(&mut chat, &names).await?;
        let sql = r#"INSERT INTO "agent_imports"
            ("id", "spaceId", "userId", "botId", "source", "importKey", "requestDigest", "created")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#;
        let record = Object::from_iter([("mcpServers", Value::from(servers))]);
        let params: [&dyn Param; 8] = [
            &row_id::create()?,
            space,
            user,
            &bot,
            &plan.source.name(),
            &self.key,
            &self.digest,
            &serde_json::Value::from(Value::from(record)),
        ];
        tx.execute(sql, &params).await?;
        let Chat { thread, events, .. } = chat;
        tx.commit().await?;
        Ok(Made {
            id: bot,
            thread,
            events,
            routines,
        })
    }
}

impl Chosen<'_> {
    async fn add_notes(&self, chat: &Chat<'_>, plan: &Plan) -> Result<(), Error> {
        let notes = plan.memory.iter();
        let notes = notes.filter_map(|item| Some((item, *self.notes.get(item.id.as_str())?)));
        let mut notes: Vec<_> = notes.collect();
        notes.sort_by_key(|(item, _)| rank(&item.path));
        let (now, count) = (Timestamp::now().0, i64::try_from(notes.len()).unwrap_or(0));
        for (at, (item, to_bot)) in (1..).zip(notes) {
            let note = memory::store::Brought {
                bot: to_bot.then_some(chat.bot),
                path: if to_bot { &item.path } else { &item.space_path },
                content: &item.content,
                at: Timestamp(now - (count - at)),
            };
            memory::store::bring(chat.call, chat.tx, &note).await?;
        }
        Ok(())
    }

    async fn add_skills(&self, chat: &mut Chat<'_>, plan: &Plan) -> Result<(), Error> {
        for item in &plan.skills {
            if !self.skills.contains(item.id.as_str()) {
                continue;
            }
            let skill = (
                item.name.as_str(),
                item.description.as_str(),
                item.content.as_str(),
            );
            let added = skills::bring(chat.tx, &chat.call.actor, skill).await;
            let name = added.map_err(|error| just_taken(error, "A skill"))?;
            chat.needs("skill", &[("name", &name)], item.status.needs());
        }
        Ok(())
    }

    /// The bot gets none of the servers: a card in its chat asks for each. Answers what is kept to
    /// tell later whether they are set up.
    async fn add_servers(&self, chat: &mut Chat<'_>, taken: &Taken) -> Result<Vec<Value>, Error> {
        let mut slugs: HashSet<String> = taken.slugs.iter().cloned().collect();
        if !self.servers.is_empty() {
            assert_tool(chat.tx, &chat.call.actor, &[]).await?;
        }
        let mut kept = Vec::with_capacity(self.servers.len());
        for Prepared {
            config,
            sealed,
            needs,
        } in &self.servers
        {
            let config = named(config, &free_slug(&config.slug, &mut slugs));
            let added = bring(chat.call, chat.tx, &config, sealed.as_ref()).await;
            let server = added.map_err(|error| just_taken(error, "An MCP server"))?;
            let card = Object::from_iter([
                ("kind", Value::from("mcp_approval")),
                ("name", server.name.as_str().into()),
                ("serverId", server.id.as_str().into()),
                ("transport", config.settings.transport().into()),
                ("endpoint", server.endpoint.as_deref().into()),
                ("needsOAuth", apps::needs_sign_in(&config).into()),
                ("status", "pending".into()),
            ]);
            chat.say(vec![card.into()]).await?;
            let named = |wanted: fn(&Need) -> Option<&Vec<String>>| {
                let names = needs.iter().filter_map(wanted).flatten();
                names
                    .map(|name| Value::from(name.as_str()))
                    .collect::<Vec<_>>()
            };
            let credentials = named(|need| match need {
                Need::Credentials(names) => Some(names),
                _ => None,
            });
            let env = named(|need| match need {
                Need::Env(names) => Some(names),
                _ => None,
            });
            let mut all = needs.iter();
            let is_elsewhere = all.any(|need| matches!(need, Need::Program(_) | Need::LocalPaths));
            let record = Object::from_iter([
                ("id", Value::from(server.id.as_str())),
                ("credentials", credentials.into()),
                ("env", env.into()),
                ("unverifiable", is_elsewhere.into()),
            ]);
            kept.push(record.into());
            let fields = [("serverId", server.id.as_str()), ("name", &server.slug)];
            chat.needs("mcp", &fields, needs);
        }
        Ok(kept)
    }

    async fn rename_instructions(
        &self,
        chat: &Chat<'_>,
        names: &[(String, String)],
    ) -> Result<(), Error> {
        let renamed = rename(&self.instructions, names);
        // Whoever edits them sends them all back, which has the same limit.
        if length(&renamed) > LONGEST_INSTRUCTIONS {
            let reason = "instructions_too_long";
            return Err(refused(BAD, reason, TOO_LONG_RENAMED, None));
        }
        if renamed != self.instructions {
            let sql = r#"UPDATE "bots" SET "instructions" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
            let params: [&dyn Param; 3] = [&chat.bot, &renamed, &Timestamp::now()];
            chat.tx.execute(sql, &params).await?;
        }
        Ok(())
    }

    /// Adds the routines, all of them off, and answers their names.
    async fn add_routines(
        &self,
        chat: &mut Chat<'_>,
        names: &[(String, String)],
    ) -> Result<Vec<String>, Error> {
        let mut added = Vec::with_capacity(self.routines.len());
        for routine in &self.routines {
            let mut routine = routine.as_object().cloned().unwrap_or_default();
            let prompt = routine.get("prompt").and_then(Value::as_str);
            let prompt = rename_routine(prompt.unwrap_or_default(), names);
            routine.insert("prompt", prompt);
            let new = routines::New {
                bot: chat.bot,
                is_private: false,
                input: &routine.into(),
                next_run: None,
            };
            let routine = new.insert(chat.tx, &chat.call.actor).await?;
            let item = Object::from_iter([
                ("kind", Value::from("routine")),
                ("routineId", routine.id.into()),
                ("name", routine.name.as_str().into()),
            ]);
            chat.setup.push(item.into());
            added.push(routine.name);
        }
        Ok(added)
    }

    /// Tells in the chat what could not be set up.
    async fn hand_over(
        &self,
        chat: &mut Chat<'_>,
        names: &[(String, String)],
    ) -> Result<(), Error> {
        let mut items: Vec<(&str, String)> = Vec::new();
        for (title, content) in &self.leftovers {
            items.push((title, rename(content, names)));
        }
        for title in &self.blocked {
            items.push((title, RECONNECT.into()));
        }
        if items.is_empty() {
            return Ok(());
        }
        let items = items.iter().map(|(title, text)| (*title, text.as_str()));
        for text in leftovers::messages(items) {
            let block = Object::from_iter([("kind", Value::from("text")), ("text", text.into())]);
            chat.say(vec![block.into()]).await?;
        }
        Ok(())
    }
}
