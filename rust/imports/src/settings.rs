//! What the settings of another assistant come to here: its model, tool servers, scheduled jobs and
//! keys of model providers.

use std::collections::HashSet;

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{self, trim};
use rakazo_core::zones;

use crate::config::{entries, items, json, text};
use crate::dotenv::Variables;
use crate::folder::{Config, Folder, Home, JOBS};
use crate::plan::{Reason, Skipped, Warning};
use crate::routines::{every, has_run};
use crate::servers::Server;
use crate::stock::TABLES;
use crate::text::last_name;
use crate::triggers::Trigger;
use crate::{LONGEST_NAME, openclaw};

/// The model providers this server knows.
pub trait Providers {
    /// The name people know a provider by.
    fn name(&self, provider: &str) -> Option<String>;
    fn has_model(&self, provider: &str, model: &str) -> bool;
    /// Whether this is an address of the provider itself, not of something between.
    fn is_at(&self, provider: &str, address: &str) -> bool;
}

#[derive(Debug, Clone)]
pub struct Model {
    pub title: String,
    pub provider: String,
    pub provider_name: String,
    pub model: String,
    /// Whether the catalog lists it.
    pub is_known: bool,
}

#[derive(Debug, Clone)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub trigger: Trigger,
    /// Its own time zone, if it has one.
    pub zone: Option<String>,
    pub warnings: Vec<Warning>,
}

/// A key that could be used here. What it is is not told.
#[derive(Debug, Clone)]
pub struct Key {
    pub id: String,
    pub provider: String,
    pub title: String,
    /// The file or variable it is in.
    pub source: String,
}

#[derive(Debug, Default)]
pub struct Settings {
    pub model: Option<Model>,
    pub servers: Vec<Server>,
    pub routines: Vec<Routine>,
    pub keys: Vec<Key>,
    pub skipped: Vec<Skipped>,
    pub color: Option<String>,
    pub avatar_set: Option<String>,
}

pub(crate) fn of_folder(
    folder: &Folder,
    contract: &Contract,
    providers: &dyn Providers,
    may_run: &dyn Fn(&str) -> bool,
) -> Settings {
    let path = folder.home.config();
    let mut settings = Settings::default();
    let config = match &folder.config {
        Config::Read(config) => Value::from(config.clone()),
        Config::Unreadable => {
            settings
                .skipped
                .push(Skipped::new(path, Reason::InvalidFile));
            Value::Undefined
        }
        Config::Missing => Value::Undefined,
    };
    let named = match folder.home {
        Home::OpenClaw => openclaw_model(&config, &folder.root),
        Home::Hermes => hermes_model(&config),
    };
    settings.model = named.map(|(title, provider, model)| {
        let provider = provider_id(provider);
        Model {
            provider_name: providers
                .name(&provider)
                .unwrap_or_else(|| provider.clone()),
            is_known: providers.has_model(&provider, model),
            model: model.into(),
            title,
            provider,
        }
    });
    let (holder, key) = match folder.home {
        Home::OpenClaw => (config.at("mcp"), "servers"),
        Home::Hermes => (&config, "mcp_servers"),
    };
    for (name, entry) in entries(holder, key) {
        match Server::read(contract, format!("mcp:{name}"), name, entry, may_run) {
            Some(server) => settings.servers.push(server),
            None => {
                let path = format!("{path}: {name}");
                settings
                    .skipped
                    .push(Skipped::new(path, Reason::Unsupported));
            }
        }
    }
    read_jobs(folder, text(config.at("timezone")), &mut settings);
    settings.keys = Keys::of(folder, &config, providers);
    settings
}

/// A provider as the catalog calls it.
fn provider_id(name: &str) -> String {
    let id = trim(name).to_lowercase();
    TABLES.providers.get(&id).cloned().unwrap_or(id)
}

/// The model of the agent whose workspace this is, or the one all agents have: its whole name, the
/// provider and the model.
fn openclaw_model<'a>(config: &'a Value, root: &str) -> Option<(String, &'a str, &'a str)> {
    fn name(value: &Value) -> Option<&str> {
        value.as_str().or_else(|| value.at("primary").as_str())
    }
    let agents = config.at("agents");
    let agent = openclaw::agent(root).unwrap_or("main");
    let is_own = |id: Option<&str>, entry: &Value| {
        let folder = entry.at("workspace").as_str().map(last_name);
        entry.at("id").as_str().or(id) == Some(agent) || folder == Some(root)
    };
    let named = entries(agents, "entries").map(|(id, entry)| (Some(id), entry));
    let listed = items(agents, "list").iter().map(|entry| (None, entry));
    let own = named.chain(listed).find(|(id, entry)| is_own(*id, entry));
    let model = own.and_then(|(_, entry)| name(entry.at("model")));
    let model = trim(model.or_else(|| name(agents.at("defaults").at("model")))?);
    let (provider, id) = model.split_once('/')?;
    (!provider.is_empty() && !id.is_empty()).then(|| (model.to_owned(), provider, id))
}

fn hermes_model(config: &Value) -> Option<(String, &str, &str)> {
    let model = config.at("model");
    let provider = text(model.at("provider"));
    let mut names = ["default", "model"]
        .into_iter()
        .map(|key| text(model.at(key)));
    let name = names.find(|name| !name.is_empty())?;
    (!provider.is_empty()).then(|| (format!("{provider}/{name}"), provider, name))
}

/// A job, or why there is no routine for it.
type Job = Result<Routine, Reason>;

fn read_jobs(folder: &Folder, zone: &str, settings: &mut Settings) {
    let Some(file) = &folder.jobs else {
        return;
    };
    let file = Value::from(json(file).unwrap_or_default());
    let Some(jobs) = file.at("jobs").as_array() else {
        settings
            .skipped
            .push(Skipped::new(JOBS, Reason::InvalidFile));
        return;
    };
    let agent = openclaw::agent(&folder.root).unwrap_or("main");
    for (index, job) in jobs.iter().enumerate() {
        // A job of another agent belongs to the import of that agent.
        let owner = text(job.at("agentId"));
        if job.as_object().is_none() || !(owner.is_empty() || owner == agent) {
            continue;
        }
        let read = match folder.home {
            Home::OpenClaw => openclaw_job(job),
            Home::Hermes => hermes_job(job, zone),
        };
        let id = text(job.at("id"));
        match read {
            Ok(routine) => settings.routines.push(Routine {
                id: match id {
                    "" => format!("routine:{index}"),
                    id => format!("routine:{id}"),
                },
                ..routine
            }),
            Err(reason) => {
                let label = match (text(job.at("name")), id) {
                    ("", "") => (index + 1).to_string(),
                    ("", id) => id.into(),
                    (name, _) => name.into(),
                };
                settings
                    .skipped
                    .push(Skipped::new(format!("{JOBS}: {label}"), reason));
            }
        }
    }
}

fn openclaw_job(job: &Value) -> Job {
    let payload = job.at("payload");
    let message = text(payload.at("message"));
    // Its own heartbeat and memory jobs are in the same list.
    let is_own = job.at("declarationKey").is_truthy()
        || payload.at("kind").as_str() != Some("agentTurn")
        || message.starts_with("__openclaw");
    if is_own {
        return Err(Reason::Builtin);
    }
    let tools = items(payload, "toolsAllow");
    let is_limited = !tools.is_empty() && !tools.iter().any(|tool| tool.as_str() == Some("*"));
    let schedule = job.at("schedule");
    let kind = schedule.at("kind").as_str();
    let cron = match kind {
        Some("cron") => Some(text(schedule.at("expr")).to_owned()),
        Some("every") => {
            let time = schedule.at("everyMs").as_number();
            time.and_then(|time| every(time / 60_000.0))
        }
        _ => None,
    };
    let mut routine = scheduled(
        job,
        message,
        cron,
        text(schedule.at("tz")),
        kind == Some("every"),
    )?;
    // A routine has neither a limit of its tools nor a model of its own.
    if is_limited || !text(payload.at("model")).is_empty() {
        routine.warnings.insert(0, Warning::DroppedSettings);
    }
    Ok(routine)
}

fn hermes_job(job: &Value, profile_zone: &str) -> Job {
    let has = |key: &str| !text(job.at(key)).is_empty();
    if has("script") || *job.at("no_agent") == Value::Bool(true) {
        return Err(Reason::Unsupported);
    }
    let schedule = job.at("schedule");
    let kind = schedule.at("kind").as_str();
    let cron = match kind {
        Some("cron") => Some(text(schedule.at("expr")).to_owned()),
        Some("interval") => schedule.at("minutes").as_number().and_then(every),
        _ => None,
    };
    let zone = match text(job.at("timezone")) {
        "" => profile_zone,
        zone => zone,
    };
    let prompt = text(job.at("prompt"));
    let mut routine = scheduled(job, prompt, cron, zone, kind == Some("interval"))?;
    let lists = ["skills", "enabled_toolsets"]
        .iter()
        .any(|key| !items(job, key).is_empty());
    if lists
        || ["skill", "model", "provider", "base_url", "workdir"]
            .into_iter()
            .any(has)
    {
        routine.warnings.insert(0, Warning::DroppedSettings);
    }
    Ok(routine)
}

fn scheduled(
    job: &Value,
    prompt: &str,
    cron: Option<String>,
    zone: &str,
    is_interval: bool,
) -> Job {
    let mut names = ["name", "displayName"]
        .into_iter()
        .map(|key| text(job.at(key)));
    let name = names.find(|name| !name.is_empty()).unwrap_or_default();
    on_schedule(name, prompt, cron, zone, is_interval)
}

/// A routine that runs on this schedule. An interval becomes times of the clock, so it no longer
/// counts from when it was set up.
pub(crate) fn on_schedule(
    name: &str,
    prompt: &str,
    cron: Option<String>,
    zone: &str,
    is_interval: bool,
) -> Job {
    let cron = cron.filter(|cron| !prompt.is_empty() && has_run([cron.as_str()]));
    let own = Some(zone).filter(|zone| is_zone(zone));
    let is_changed = is_interval || (!zone.is_empty() && own.is_none());
    Ok(Routine {
        id: String::new(),
        name: routine_name(name),
        prompt: prompt.into(),
        trigger: Trigger::Schedule(vec![cron.ok_or(Reason::Unsupported)?]),
        zone: own.map(ToOwned::to_owned),
        warnings: is_changed
            .then_some(Warning::ChangedSchedule)
            .into_iter()
            .collect(),
    })
}

pub(crate) fn routine_name(name: &str) -> String {
    let name = if name.is_empty() { "Routine" } else { name };
    js::prefix(name, LONGEST_NAME).into()
}

/// Whether this names a time zone. Offsets such as `+02:00` do not.
pub fn is_zone(name: &str) -> bool {
    !name.starts_with(['+', '-']) && zones::find(name).is_some()
}

/// The keys found so far.
struct Keys<'a> {
    providers: &'a dyn Providers,
    /// Variables that keys may refer to.
    variables: Variables,
    /// Providers that are reached through something between. Their keys must never be checked
    /// against, or sent to, the provider itself.
    between: HashSet<String>,
    found: Vec<Key>,
}

/// A key of a provider in the settings, and the address it is for.
struct Configured<'a> {
    provider: &'a str,
    key: &'a Value,
    address: &'a str,
}

impl Keys<'_> {
    fn of(folder: &Folder, config: &Value, providers: &dyn Providers) -> Vec<Key> {
        let Some(secrets) = &folder.secrets else {
            return Vec::new();
        };
        let configured = configured(folder.home, config);
        let referred: HashSet<&str> = configured
            .iter()
            .flat_map(|one| references(one.key))
            .collect();
        let kept = secrets.env.iter().filter(|(name, _)| {
            let key = name
                .strip_suffix("_BASE_URL")
                .map(|name| format!("{name}_API_KEY"));
            let is_address = key.is_some_and(|key| {
                TABLES.keys.contains_key(&key) && secrets.env.contains_key(&key)
            });
            TABLES.keys.contains_key(*name) || is_address || referred.contains(name.as_str())
        });
        let mut keys = Keys {
            providers,
            variables: kept
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            between: HashSet::new(),
            found: Vec::new(),
        };
        for one in &configured {
            let id = provider_id(one.provider);
            if !one.address.is_empty() && !providers.is_at(&id, one.address) {
                keys.between.insert(id);
            }
        }
        for one in &configured {
            keys.offer(one.provider, one.key, folder.home.config(), one.address);
        }
        if folder.home == Home::Hermes {
            let auth = Value::from(secrets.auth.clone());
            for (provider, held) in entries(&auth, "credential_pool") {
                // Only keys someone entered by hand, never what a sign-in gave.
                let is_manual = |one: &&Value| {
                    one.at("auth_type").as_str() == Some("api_key")
                        && one.at("source").as_str() == Some("manual")
                        && one.at("access_token").as_str().is_some()
                };
                for one in held.as_array().unwrap_or_default().iter().filter(is_manual) {
                    if is_for_keys(provider) {
                        keys.offer(provider, one.at("access_token"), "auth.json", "");
                    }
                }
            }
        }
        let own = match folder.home {
            Home::OpenClaw => openclaw_variables(config),
            Home::Hermes => Object::new(),
        };
        let variables = secrets.env.iter();
        let variables: Object = variables
            .map(|(name, value)| (name.clone(), Value::from(value.as_str())))
            .collect();
        for variables in [own, variables] {
            let variables = Value::from(variables);
            for (name, value) in variables.as_object().into_iter().flat_map(Object::iter) {
                if let Some(provider) = TABLES.keys.get(name) {
                    let address = name
                        .strip_suffix("_API_KEY")
                        .map(|name| format!("{name}_BASE_URL"));
                    let address = address.map_or("", |name| text(variables.at(&name)));
                    keys.offer(provider, value, name, address);
                }
            }
        }
        keys.found
    }

    fn offer(&mut self, provider: &str, key: &Value, source: &str, address: &str) {
        let provider = provider_id(provider);
        let Some(title) = self.providers.name(&provider) else {
            return;
        };
        let is_between = self.between.contains(&provider)
            || (!address.is_empty() && !self.providers.is_at(&provider, address));
        let is_found = self.found.iter().any(|key| key.provider == provider);
        if is_between || is_found || !self.is_usable(key) {
            return;
        }
        self.found.push(Key {
            id: format!("key:{provider}"),
            title,
            source: source.into(),
            provider,
        });
    }

    /// Whether there is a key here once the variables it refers to are filled in. What only another
    /// file, a program or a store knows cannot be read.
    fn is_usable(&self, key: &Value) -> bool {
        if let Some(name) = variable_of(key) {
            return self
                .variables
                .get(name)
                .is_some_and(|value| !value.is_empty());
        }
        let Some(mut rest) = key.as_str() else {
            return false;
        };
        let mut has_text = false;
        while let Some((before, name, after)) = reference(rest) {
            let Some(value) = self.variables.get(name) else {
                return false;
            };
            has_text = has_text || !trim(before).is_empty() || !trim(value).is_empty();
            rest = after;
        }
        has_text || !trim(rest).is_empty()
    }
}

/// Whether keys of this provider are imported at all.
fn is_for_keys(provider: &str) -> bool {
    let id = provider_id(provider);
    TABLES.keys.values().any(|provider| *provider == id)
}

/// The keys and addresses of providers in the settings, those first that count most.
fn configured(home: Home, config: &Value) -> Vec<Configured<'_>> {
    let (key, address) = match home {
        Home::OpenClaw => ("apiKey", "baseUrl"),
        Home::Hermes => ("api_key", "base_url"),
    };
    let mut all: Vec<(&str, &Value)> = Vec::new();
    match home {
        Home::OpenClaw => all.extend(entries(config.at("models"), "providers")),
        Home::Hermes => {
            let model = config.at("model");
            all.push((text(model.at("provider")), model));
            all.extend(entries(config, "providers"));
            let own = items(config, "custom_providers").iter();
            all.extend(own.map(|entry| (text(entry.at("name")), entry)));
        }
    }
    let read = all.into_iter().map(|(provider, entry)| Configured {
        provider,
        key: entry.at(key),
        address: text(entry.at(address)),
    });
    read.filter(|one| is_for_keys(one.provider)).collect()
}

/// The variable a `{source: "env", id}` stands for.
fn variable_of(key: &Value) -> Option<&str> {
    let is_variable = key.at("source").as_str() == Some("env");
    key.at("id").as_str().filter(|_| is_variable)
}

/// The first `${NAME}` in a text: what is before it, its name and what is after it.
fn reference(text: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    loop {
        let at = from + text.get(from..)?.find("${")?;
        let name = text.get(at + 2..)?;
        let end = name.find(|letter| !crate::text::is_word(letter))?;
        let (name, after) = name.split_at_checked(end)?;
        let is_name = !name.is_empty() && !name.starts_with(|letter: char| letter.is_ascii_digit());
        if let Some(after) = after.strip_prefix('}').filter(|_| is_name) {
            return Some((text.get(..at)?, name, after));
        }
        from = at + 2;
    }
}

fn references(key: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = variable_of(key).into_iter().collect();
    let mut rest = key.as_str().unwrap_or_default();
    while let Some((_, name, after)) = reference(rest) {
        names.push(name);
        rest = after;
    }
    names
}

/// The variables in OpenClaw's settings: those under `env.vars`, before those next to it.
fn openclaw_variables(config: &Value) -> Object {
    let env = config.at("env");
    let direct = env.as_object().into_iter().flat_map(Object::iter);
    let mut all = Object::new();
    for (name, value) in direct.chain(entries(env, "vars")) {
        all.insert(name, value.clone());
    }
    all.into_iter()
        .filter(|(_, value)| value.as_str().is_some())
        .collect()
}
