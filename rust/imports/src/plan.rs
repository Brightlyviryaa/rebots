//! What an import offers, as the API answers it.

use rakazo_contract::value::{Object, Value};
use rakazo_core::messages::credentials::looks_like_one;

use crate::names::Names;
use crate::skill;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    OpenClaw,
    Hermes,
    Document,
    Template,
    Grok,
    Rakazo,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenClaw => "openclaw",
            Self::Hermes => "hermes",
            Self::Document => "document",
            Self::Template => "template",
            Self::Grok => "grok_bot",
            Self::Rakazo => "rakazo",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Persona,
    Working,
}

/// Why something may not work here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    NeedsSetup,
    BundledFiles,
    RunsCode,
    UnsupportedCommand,
    LocalPath,
    DroppedSettings,
    ChangedSchedule,
}

impl Warning {
    fn name(self) -> &'static str {
        match self {
            Self::NeedsSetup => "needs_setup",
            Self::BundledFiles => "bundled_files",
            Self::RunsCode => "runs_code",
            Self::UnsupportedCommand => "unsupported_command",
            Self::LocalPath => "local_path",
            Self::DroppedSettings => "dropped_settings",
            Self::ChangedSchedule => "changed_schedule",
        }
    }
}

/// What has to be done before something works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    Credentials(Vec<String>),
    Env(Vec<String>),
    Program(String),
    LocalPaths,
    Requires(Vec<String>),
    TurnOn,
    Webhook,
    EmailAddress,
    ChatApp(String),
    BundledFiles,
}

impl Need {
    pub fn value(&self) -> Value {
        let named = |kind: &str, names: &[String]| {
            let names: Vec<Value> = names.iter().map(|name| name.as_str().into()).collect();
            Object::from_iter([("kind", Value::from(kind)), ("names", names.into())])
        };
        let one = |kind: &str, key: &str, value: &str| {
            Object::from_iter([("kind", Value::from(kind)), (key, value.into())])
        };
        let only = |kind: &str| Object::from_iter([("kind", Value::from(kind))]);
        let object = match self {
            Self::Credentials(names) => named("credentials", names),
            Self::Env(names) => named("env", names),
            Self::Requires(names) => named("requires", names),
            Self::Program(name) => one("program", "name", name),
            Self::ChatApp(provider) => one("chat_app", "provider", provider),
            Self::LocalPaths => only("local_paths"),
            Self::TurnOn => only("turn_on"),
            Self::Webhook => only("webhook"),
            Self::EmailAddress => only("email_address"),
            Self::BundledFiles => only("bundled_files"),
        };
        object.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Ready,
    NeedsSetup(Vec<Need>),
    /// It runs code.
    NeedsReview,
    Unsupported(&'static str),
}

impl Status {
    /// Ready unless something is needed.
    pub fn of(needs: Vec<Need>) -> Self {
        if needs.is_empty() {
            Self::Ready
        } else {
            Self::NeedsSetup(needs)
        }
    }

    pub fn needs(&self) -> &[Need] {
        match self {
            Self::NeedsSetup(needs) => needs,
            _ => &[],
        }
    }

    fn value(&self) -> Value {
        let kind = |kind: &str| ("kind", Value::from(kind));
        let object = match self {
            Self::Ready => Object::from_iter([kind("ready")]),
            Self::NeedsSetup(needs) => {
                let needs: Vec<_> = needs.iter().map(Need::value).collect();
                Object::from_iter([kind("needs_setup"), ("needs", needs.into())])
            }
            Self::NeedsReview => {
                Object::from_iter([kind("needs_review"), ("reason", "runs_code".into())])
            }
            Self::Unsupported(reason) => {
                Object::from_iter([kind("unsupported"), ("reason", (*reason).into())])
            }
        };
        object.into()
    }
}

/// Why something is left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Runtime,
    InvalidSkill,
    Builtin,
    Unsupported,
    Connected,
    InvalidFile,
    Default,
    Reconnect,
    ContainsKey,
    NotCopied,
}

impl Reason {
    fn name(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::InvalidSkill => "invalid_skill",
            Self::Builtin => "builtin",
            Self::Unsupported => "unsupported",
            Self::Connected => "connected",
            Self::InvalidFile => "invalid_file",
            Self::Default => "default",
            Self::Reconnect => "reconnect",
            Self::ContainsKey => "contains_key",
            Self::NotCopied => "not_copied",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Skipped {
    pub path: String,
    pub reason: Reason,
    pub is_blocked_by_organization: bool,
}

impl Skipped {
    pub fn new(path: impl Into<String>, reason: Reason) -> Self {
        Self {
            path: path.into(),
            reason,
            is_blocked_by_organization: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Instruction {
    pub id: String,
    pub title: String,
    pub content: String,
    pub role: Role,
    /// Unchanged from the template the source writes for a new agent.
    pub is_stock: bool,
    pub has_key: bool,
    /// What the text refers to of the source's own runtime.
    pub mentions: Vec<String>,
}

impl Instruction {
    pub fn of_file(path: &str, content: &str, role: Role) -> Self {
        Self {
            id: format!("instructions:{path}"),
            title: path.into(),
            content: content.into(),
            role,
            is_stock: false,
            has_key: false,
            mentions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Memory {
    pub id: String,
    pub title: String,
    pub path: String,
    /// The path among the notes of the Space, where the other may be taken.
    pub space_path: String,
    pub content: String,
    pub is_stock: bool,
    pub has_key: bool,
}

impl Memory {
    pub fn new(id: &str, title: &str, path: &str, content: String) -> Self {
        Self {
            id: format!("memory:{id}"),
            title: title.into(),
            path: path.into(),
            space_path: path.into(),
            content,
            is_stock: false,
            has_key: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Skill {
    pub id: String,
    /// Its name in the source.
    pub title: String,
    /// The name it is saved under.
    pub name: String,
    pub description: String,
    pub content: String,
    pub warnings: Vec<Warning>,
    pub status: Status,
    pub has_key: bool,
}

/// What an import cannot create itself. It is told in the chat of the new bot.
#[derive(Debug, Clone)]
pub struct Leftover {
    pub id: String,
    pub title: String,
    pub content: String,
    pub has_key: bool,
}

#[derive(Debug, Clone)]
pub struct WorkspaceFile {
    pub id: String,
    pub path: String,
    pub content: String,
}

/// The model the source used.
#[derive(Debug, Clone)]
pub struct Model {
    pub title: String,
    pub provider: String,
    pub provider_name: String,
    pub model: String,
    pub status: &'static str,
}

#[derive(Debug, Clone)]
pub struct Server {
    pub id: String,
    pub title: String,
    pub name: String,
    pub content: String,
    pub warnings: Vec<Warning>,
    pub status: Status,
}

#[derive(Debug, Clone)]
pub struct Routine {
    pub id: String,
    pub title: String,
    pub content: String,
    pub warnings: Vec<Warning>,
    pub status: Status,
}

/// A key the source holds for a provider of models. The key itself is not kept here.
#[derive(Debug, Clone)]
pub struct Key {
    pub id: String,
    pub title: String,
    pub provider: String,
}

/// What a source was found to hold.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub name: String,
    pub description: String,
    pub instructions: Vec<Instruction>,
    pub memory: Vec<Memory>,
    pub skills: Vec<Skill>,
    pub leftovers: Vec<Leftover>,
    pub workspace_files: Vec<WorkspaceFile>,
    pub skipped: Vec<Skipped>,
}

impl Parsed {
    pub fn is_empty(&self) -> bool {
        self.instructions.is_empty() && self.memory.is_empty() && self.skills.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub source: Source,
    pub name: String,
    pub description: String,
    pub instructions: Vec<Instruction>,
    pub memory: Vec<Memory>,
    pub skills: Vec<Skill>,
    pub model: Option<Model>,
    pub servers: Vec<Server>,
    pub routines: Vec<Routine>,
    pub keys: Vec<Key>,
    pub leftovers: Vec<Leftover>,
    pub workspace_files: Vec<WorkspaceFile>,
    pub skipped: Vec<Skipped>,
}

fn holds_key(texts: &[&str]) -> bool {
    texts.iter().any(|text| looks_like_one(text))
}

impl Plan {
    /// Text that looks like a key is marked and never changed.
    pub(crate) fn new(source: Source, mut parsed: Parsed) -> Self {
        for item in &mut parsed.instructions {
            item.has_key = holds_key(&[&item.content, &item.title]);
        }
        for item in &mut parsed.memory {
            item.has_key = holds_key(&[&item.content, &item.title]);
        }
        for item in &mut parsed.skills {
            item.has_key = holds_key(&[&item.content, &item.title, &item.description]);
        }
        for item in &mut parsed.leftovers {
            item.has_key = holds_key(&[&item.content, &item.title]);
        }
        let mut plan = Self {
            source,
            name: parsed.name,
            description: parsed.description,
            instructions: parsed.instructions,
            memory: parsed.memory,
            skills: parsed.skills,
            model: None,
            servers: Vec::new(),
            routines: Vec::new(),
            keys: Vec::new(),
            leftovers: parsed.leftovers,
            workspace_files: parsed.workspace_files,
            skipped: parsed.skipped,
        };
        plan.rename([], []);
        plan
    }

    /// Gives notes and skills names that are free, where these are taken.
    pub fn rename<'a>(
        &mut self,
        notes: impl IntoIterator<Item = &'a str>,
        skills: impl IntoIterator<Item = &'a str>,
    ) {
        let mut paths = Names::taken(notes);
        for item in &mut self.memory {
            item.space_path = paths.free(&item.path, ".md");
        }
        let mut names = Names::taken(skills.into_iter().map(rakazo_core::js::trim));
        for item in &mut self.skills {
            let name = names.free(&item.title, "");
            if name != item.name {
                item.content = skill::rename(&item.content, &name);
                item.name = name;
            }
        }
    }

    pub fn value(&self) -> Value {
        Object::from_iter([
            ("source", Value::from(self.source.name())),
            ("suggestedName", self.name.as_str().into()),
            ("suggestedDescription", self.description.as_str().into()),
            ("instructions", all(&self.instructions, instruction)),
            ("memory", all(&self.memory, memory)),
            ("skills", all(&self.skills, skill)),
            ("model", self.model.as_ref().map_or(Value::Null, model)),
            ("mcpServers", all(&self.servers, server)),
            ("routines", all(&self.routines, routine)),
            ("apiKeys", all(&self.keys, key)),
            ("leftovers", all(&self.leftovers, leftover)),
            ("workspaceFiles", all(&self.workspace_files, file)),
            ("skipped", all(&self.skipped, skipped)),
        ])
        .into()
    }
}

fn all<T>(items: &[T], shown: impl Fn(&T) -> Value) -> Value {
    items.iter().map(shown).collect::<Vec<_>>().into()
}

fn with_key(mut object: Object, has_key: bool) -> Value {
    if has_key {
        object.insert("containsKey", true);
    }
    object.into()
}

fn warnings(warnings: &[Warning]) -> Value {
    all(warnings, |warning| warning.name().into())
}

fn instruction(item: &Instruction) -> Value {
    let role = match item.role {
        Role::Persona => "persona",
        Role::Working => "working",
    };
    let object = Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("content", item.content.as_str().into()),
        ("role", role.into()),
        ("stock", item.is_stock.into()),
        ("mentions", all(&item.mentions, |one| one.as_str().into())),
    ]);
    with_key(object, item.has_key)
}

fn memory(item: &Memory) -> Value {
    let object = Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("content", item.content.as_str().into()),
        ("path", item.path.as_str().into()),
        ("spacePath", item.space_path.as_str().into()),
        ("stock", item.is_stock.into()),
    ]);
    with_key(object, item.has_key)
}

fn skill(item: &Skill) -> Value {
    let object = Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("name", item.name.as_str().into()),
        ("description", item.description.as_str().into()),
        ("content", item.content.as_str().into()),
        ("warnings", warnings(&item.warnings)),
        ("status", item.status.value()),
    ]);
    with_key(object, item.has_key)
}

fn model(item: &Model) -> Value {
    Object::from_iter([
        ("id", Value::from("model")),
        ("title", item.title.as_str().into()),
        ("provider", item.provider.as_str().into()),
        ("providerName", item.provider_name.as_str().into()),
        ("modelId", item.model.as_str().into()),
        ("status", item.status.into()),
    ])
    .into()
}

fn server(item: &Server) -> Value {
    Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("name", item.name.as_str().into()),
        ("content", item.content.as_str().into()),
        ("warnings", warnings(&item.warnings)),
        ("status", item.status.value()),
    ])
    .into()
}

fn routine(item: &Routine) -> Value {
    Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("content", item.content.as_str().into()),
        ("warnings", warnings(&item.warnings)),
        ("status", item.status.value()),
    ])
    .into()
}

fn key(item: &Key) -> Value {
    Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("provider", item.provider.as_str().into()),
    ])
    .into()
}

fn leftover(item: &Leftover) -> Value {
    let object = Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("title", item.title.as_str().into()),
        ("content", item.content.as_str().into()),
    ]);
    with_key(object, item.has_key)
}

#[allow(clippy::cast_precision_loss)]
fn file(item: &WorkspaceFile) -> Value {
    Object::from_iter([
        ("id", Value::from(item.id.as_str())),
        ("path", item.path.as_str().into()),
        ("title", item.path.as_str().into()),
        ("content", item.content.as_str().into()),
        ("size", (item.content.len() as f64).into()),
    ])
    .into()
}

fn skipped(item: &Skipped) -> Value {
    let mut object = Object::from_iter([
        ("path", Value::from(item.path.as_str())),
        ("reason", item.reason.name().into()),
    ]);
    if item.is_blocked_by_organization {
        object.insert("blockedByOrganization", true);
    }
    object.into()
}
