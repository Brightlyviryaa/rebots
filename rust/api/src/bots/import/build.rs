//! What an import offers, before anything is kept. Mirrors `buildPlan` in
//! `apps/api/src/bots/agent-import.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::{is_space, prefix};
use rakazo_core::messages::credentials::looks_like_one;
use rakazo_core::skills::{rename, rename_routine};
use rakazo_db::query::Queries;
use rakazo_imports::plan::{self, Leftover, Need, Plan, Reason, Skipped, Status};
use rakazo_imports::settings::{Providers, Routine, Settings, is_zone};
use rakazo_imports::{Available, Files, Found, NOTHING_FOUND, Siblings, Source, Trigger, read};

use super::{Taken, apps};
use crate::integrations::servers::create::Config;
use crate::messaging;
use crate::models::bot::{Saved, Update};
use crate::models::{Connections, catalog};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Services};

/// What to tell of an app or server that is to be connected again.
pub const RECONNECT: &str = "A connected app. Connect it again.";
const LONGEST_TITLE: usize = 80;
const LONGEST_SLUG: usize = 64;

/// A server as it is written unless its name is taken meanwhile.
pub struct Server {
    pub id: String,
    pub title: String,
    pub config: Config,
    pub slug: String,
}

/// A plan with what it does not show.
pub struct Built {
    pub plan: Plan,
    /// What the leftovers say as they were read, without the names of this preview, by their id.
    pub leftovers: HashMap<String, String>,
    /// What makes each routine, by its id.
    pub routines: HashMap<String, Value>,
    pub servers: Vec<Server>,
    /// Skills that are not in the plan, as the member has the same one, with the name theirs has.
    pub reused: Vec<(String, String)>,
    /// Whether members may have servers of their own here.
    pub allows_servers: bool,
    pub color: Option<String>,
    pub avatar_set: Option<String>,
}

impl Built {
    pub fn of(plan: Plan) -> Self {
        Self {
            plan,
            leftovers: HashMap::new(),
            routines: HashMap::new(),
            servers: Vec::new(),
            reused: Vec::new(),
            allows_servers: true,
            color: None,
            avatar_set: None,
        }
    }
}

struct Known<'a>(&'a Services);

impl Providers for Known<'_> {
    fn name(&self, provider: &str) -> Option<String> {
        let models = &self.0.site.models.catalog;
        models.provider_name(provider).map(str::to_owned)
    }

    fn has_model(&self, provider: &str, model: &str) -> bool {
        self.0.site.models.catalog.has(provider, model)
    }

    fn is_at(&self, provider: &str, address: &str) -> bool {
        catalog::is_at(provider, address)
    }
}

/// The first of `slug`, `slug-2`, `slug-3` and so on that is free, which it is not from then on.
pub fn free_slug(slug: &str, used: &mut HashSet<String>) -> String {
    let mut free = slug.to_owned();
    let mut number = 2;
    while !used.insert(free.clone()) {
        let end = format!("-{number}");
        free = format!("{}{end}", prefix(slug, LONGEST_SLUG - end.len()));
        number += 1;
    }
    free
}

/// What can start a routine on this server.
async fn available(call: &Call) -> Result<Available, Error> {
    let providers = call.services.messaging.connected(call).await?.providers;
    let named = providers.into_iter().map(|provider| {
        let name = messaging::name(&provider);
        (provider, name)
    });
    Ok(Available {
        apps: named.collect(),
        email: call.services.site.mail_domain.is_some(),
    })
}

/// Reads what was sent, which may be several megabytes.
async fn found(call: &Call, input: &Value) -> Result<Option<(Found, Option<Settings>)>, Error> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let files = input.at("files").as_array().unwrap_or_default().iter();
    let files: Files = files
        .map(|file| (text(file.at("path")), text(file.at("content"))))
        .collect();
    let siblings = input.at("skillFiles").as_object();
    let siblings = siblings.into_iter().flat_map(Object::iter);
    let siblings: Siblings = siblings
        .map(|(path, names)| {
            let names = names.as_array().unwrap_or_default().iter();
            (path.to_owned(), names.map(text).collect())
        })
        .collect();
    let with_keys = input.at("includeSecrets").is_truthy();
    let available = available(call).await?;
    let services = Arc::clone(&call.services);
    let reading = tokio::task::spawn_blocking(move || {
        let contract = &services.contract;
        let found = read(contract, &files, &siblings, &available, with_keys)?;
        // No server runs commands here: `Rpc::is_ported` leaves those that do to the TypeScript
        // API.
        let settings = found.settings(contract, &available, &Known(&services), &|_| false);
        Some((found, settings))
    });
    Ok(reading
        .await
        .map_err(|error| Failure::new(format!("The files could not be read: {error}")))?)
}

pub async fn of_files(call: &Call, input: &Value) -> Result<Built, Error> {
    let Some((Found { mut plan, .. }, settings)) = found(call, input).await? else {
        return Err(Refused::new("BAD_REQUEST", 400, NOTHING_FOUND).into());
    };
    let taken = Taken::read(&call.db, &call.actor).await?;
    let before: Vec<String> = plan.skills.iter().map(|skill| skill.name.clone()).collect();
    taken.resolve(&mut plan);
    let Some(settings) = settings else {
        return Ok(Built::of(plan));
    };
    // The skills as the bot would know them, for texts that name one.
    let now = plan.skills.iter().map(|skill| skill.name.clone());
    let renamed = before.into_iter().zip(now);
    let renamed = renamed.filter(|(before, _)| !before.is_empty());
    let names: IndexMap<_, _> = taken.kept().chain(renamed).collect();
    let names: Vec<_> = names.into_iter().collect();
    let mut built = Built {
        color: settings.color.clone(),
        avatar_set: settings.avatar_set.clone(),
        ..Built::of(plan)
    };
    if let Some(model) = settings.model {
        let status = match runs(call, &model.provider, &model.model).await? {
            true => "ready",
            false if model.is_known => "needs_key",
            false => "unknown",
        };
        built.plan.model = Some(plan::Model {
            title: model.title,
            provider: model.provider,
            provider_name: model.provider_name,
            model: model.model,
            status,
        });
    }
    let plan = &mut built.plan;
    plan.skipped.extend(settings.skipped);
    let is_app = |skipped: &mut Skipped| skipped.reason == Reason::Reconnect;
    // Something the new bot can help with, so its chat tells of it.
    let apps: Vec<_> = plan.skipped.extract_if(.., is_app).collect();
    for key in settings.keys {
        let connections = Connections::new(call, &call.db);
        if connections.choose(&key.provider, None).await?.is_some() {
            let skipped = Skipped::new(key.source, Reason::Connected);
            plan.skipped.push(skipped);
        } else {
            plan.keys.push(plan::Key {
                id: key.id,
                title: key.title,
                provider: key.provider,
            });
        }
    }
    if !settings.servers.is_empty() {
        built.allows_servers = allows_servers(call).await?;
    }
    built.add_servers(settings.servers, taken.slugs);
    let zone = saved_zone(call).await?;
    built.add_routines(call, settings.routines, &zone, &names);
    built.add_leftovers(&apps, &names);
    Ok(built)
}

/// Whether the member can run a bot on this model.
async fn runs(call: &Call, provider: &str, model: &str) -> Result<bool, Error> {
    let asked = Object::from_iter([
        ("modelProvider", Value::from(provider)),
        ("modelId", model.into()),
    ]);
    match Update::of(call, &Saved::default(), &asked.into()).await {
        Ok(_) => Ok(true),
        Err(Error::Client(_)) => Ok(false),
        Err(Error::Refused(refused)) if refused.status == 400 => Ok(false),
        Err(error) => Err(error),
    }
}

async fn allows_servers(call: &Call) -> Result<bool, Error> {
    let sql = r#"SELECT organization."allowPersonalMcp" FROM "spaces" AS space
        JOIN "organization" AS organization ON organization."id" = space."organizationId" WHERE space."id" = $1"#;
    let row = call.db.first(sql, &[&call.actor.space_id]).await?;
    Ok(row.ok_or(Error::Missing)?.try_get(0)?)
}

/// The time zone of routines that name none.
pub async fn saved_zone(call: &Call) -> Result<String, Error> {
    let sql = r#"SELECT "timezone" FROM "user" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&call.actor.user_id]).await?;
    let saved: Option<String> = row.map(|row| row.try_get(0)).transpose()?.flatten();
    Ok(saved
        .filter(|zone| is_zone(zone))
        .unwrap_or_else(|| "UTC".into()))
}

/// What makes the routine, switched off, unless this server cannot have it.
pub fn routine(call: &Call, routine: &Routine, zone: &str) -> Option<Value> {
    let crons = match &routine.trigger {
        Trigger::Schedule(crons) => crons.iter().map(|cron| cron.as_str().into()).collect(),
        _ => Vec::<Value>::new(),
    };
    let mut asked = Object::from_iter([
        ("botId", Value::from("pending")),
        ("name", routine.name.as_str().into()),
        ("prompt", routine.prompt.as_str().into()),
        ("crons", crons.into()),
        ("timezone", routine.zone.as_deref().unwrap_or(zone).into()),
        ("active", false.into()),
    ]);
    match &routine.trigger {
        Trigger::Schedule(_) => {}
        Trigger::Webhook => asked.insert("webhookEnabled", true),
        Trigger::Git => asked.insert("githubEnabled", true),
        Trigger::Message(app) => asked.insert("messageProvider", app.as_str()),
        Trigger::Email => asked.insert("emailSenders", "owner"),
    }
    let creation = call.services.contract.procedure("routines/create")?;
    creation.input(asked.into()).ok()
}

impl Built {
    fn add_servers(&mut self, servers: Vec<rakazo_imports::Server>, slugs: Vec<String>) {
        let mut slugs: HashSet<String> = slugs.into_iter().collect();
        for server in servers {
            let config = Config::read(&server.config);
            // One that is an app of a provider is connected there, which the organization allows.
            if !self.allows_servers && apps::preset(&config).is_none() {
                let mut skipped = Skipped::new(server.title, Reason::Unsupported);
                skipped.is_blocked_by_organization = true;
                self.plan.skipped.push(skipped);
                continue;
            }
            let slug = free_slug(&config.slug, &mut slugs);
            self.servers.push(Server {
                id: server.id.clone(),
                title: server.title.clone(),
                config,
                slug: slug.clone(),
            });
            self.plan.servers.push(plan::Server {
                id: server.id,
                title: server.title,
                name: slug,
                content: server.content,
                warnings: server.warnings,
                status: server.status,
            });
        }
    }

    fn add_routines(
        &mut self,
        call: &Call,
        routines: Vec<Routine>,
        zone: &str,
        names: &[(String, String)],
    ) {
        let place = match self.plan.source {
            Source::Grok | Source::Rakazo => "routines",
            _ => "cron/jobs.json",
        };
        for one in routines {
            let Some(asked) = routine(call, &one, zone) else {
                let path = format!("{place}: {}", one.name);
                let skipped = Skipped::new(path, Reason::Unsupported);
                self.plan.skipped.push(skipped);
                continue;
            };
            let prompt = rename_routine(&one.prompt, names);
            let content = match &one.trigger {
                Trigger::Schedule(crons) if !crons.is_empty() => {
                    let zone = one.zone.as_deref().unwrap_or(zone);
                    format!("{} ({zone})\n\n{prompt}", crons.join(", "))
                }
                _ => prompt,
            };
            let mut needs = vec![Need::TurnOn];
            needs.extend(match &one.trigger {
                Trigger::Schedule(_) => None,
                Trigger::Webhook | Trigger::Git => Some(Need::Webhook),
                Trigger::Email => Some(Need::EmailAddress),
                Trigger::Message(app) => Some(Need::ChatApp(messaging::name(app))),
            });
            self.plan.routines.push(plan::Routine {
                id: one.id.clone(),
                title: one.name,
                content,
                warnings: one.warnings,
                status: Status::NeedsSetup(needs),
            });
            self.routines.insert(one.id, asked);
        }
    }

    /// Leftovers go to the chat of the bot. No one ticks them, so one that may hold a key is not
    /// handed over.
    fn add_leftovers(&mut self, apps: &[Skipped], names: &[(String, String)]) {
        let read = std::mem::take(&mut self.plan.leftovers);
        let (keys, mut shown): (Vec<_>, Vec<_>) = read.into_iter().partition(|item| item.has_key);
        for item in keys {
            let title = match looks_like_one(&item.title) {
                true => "Routine",
                false => &item.title,
            };
            let path = format!("routines: {title}");
            let skipped = Skipped::new(path, Reason::ContainsKey);
            self.plan.skipped.push(skipped);
        }
        for item in &mut shown {
            let read = rename(&item.content, names);
            let read = std::mem::replace(&mut item.content, read);
            self.leftovers.insert(item.id.clone(), read);
        }
        shown.extend(apps.iter().enumerate().map(|(at, app)| {
            let name = app.path.strip_prefix("apps: ").unwrap_or(&app.path);
            Leftover {
                id: format!("leftover:app:{at}"),
                title: title(name),
                content: RECONNECT.into(),
                has_key: false,
            }
        }));
        self.plan.leftovers = shown;
    }
}

/// What something to connect again is called in the chat.
pub fn title(name: &str) -> String {
    let mut title = String::with_capacity(name.len());
    for letter in name.chars() {
        if !is_space(letter) {
            title.push(letter);
        } else if !title.ends_with(' ') {
            title.push(' ');
        }
    }
    prefix(&title, LONGEST_TITLE).to_owned()
}
