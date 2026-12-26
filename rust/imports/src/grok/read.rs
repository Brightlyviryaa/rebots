//! Reads the `grok-bot-export` document a Grok Bot writes about itself. Only the one document that
//! the app sends is read, so nothing is searched for or repaired here.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use indexmap::IndexSet;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{self, length};

use crate::LONGEST_FILE;
use crate::config::items;

/// Far more notes than a bot keeps.
const MOST_NOTES: usize = 25_000;
const MOST_ITEMS: usize = 100;

#[derive(Debug, Default, Clone)]
pub struct Bot {
    id: String,
    pub name: String,
    pub title: String,
    pub description: String,
    pub instructions: String,
    pub memories: Vec<String>,
    /// What it knows about its user.
    pub facts: Vec<String>,
    pub skills: Vec<Skill>,
    pub routines: Vec<Routine>,
    pub apps: Vec<App>,
    pub files: Vec<File>,
}

#[derive(Debug, Default, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub instructions: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Routine {
    pub name: String,
    pub instruction: String,
    pub trigger: String,
    pub cron: String,
    pub when: String,
    pub zone: String,
    pub skills: Vec<String>,
    pub details: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct App {
    pub name: String,
    pub url: String,
    pub transport: String,
    pub headers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct File {
    pub path: String,
    pub content: String,
    /// Where it is in an archive, which is not sent.
    archive_path: String,
}

impl File {
    pub fn is_sent(&self) -> bool {
        self.archive_path.is_empty()
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => js::trim(text).into(),
        Value::Number(number) if number.is_finite() => js::number_text(*number),
        _ => String::new(),
    }
}

fn first(value: &Value, keys: &[&str]) -> String {
    let mut texts = keys.iter().map(|key| text(value.at(key)));
    texts.find(|text| !text.is_empty()).unwrap_or_default()
}

/// The first text that says anything, as it was written.
fn whole(value: &Value, keys: &[&str]) -> String {
    let mut texts = keys.iter().filter_map(|key| value.at(key).as_str());
    texts
        .find(|text| !js::trim(text).is_empty())
        .unwrap_or_default()
        .into()
}

fn texts<'a>(items: impl IntoIterator<Item = &'a Value>) -> Vec<String> {
    let texts = items.into_iter().map(|item| match item {
        Value::Object(_) => first(item, &["text", "content", "name"]),
        _ => text(item),
    });
    texts.filter(|text| !text.is_empty()).collect()
}

fn all<'a>(value: &'a Value, keys: &[&'static str]) -> Vec<&'a Value> {
    keys.iter().flat_map(|key| items(value, key)).collect()
}

/// The text in one line, with a space in place of anything that is not shown.
pub fn one_line(text: &str) -> String {
    let is_break = |letter: char| letter.is_control() || matches!(letter, '\u{2028}' | '\u{2029}');
    js::one_line(&text.replace(is_break, " "))
}

/// The one bot of an export, or nothing where it is none, holds more than one or is too large.
pub fn read(content: &str) -> Option<Bot> {
    let document: Value = js::parse_json(content).ok()?;
    let bots = document.at("bots").as_array()?;
    let is_export = match document.at("format") {
        Value::Undefined => true,
        format => format.as_str() == Some("grok-bot-export"),
    };
    let version = match document.at("version") {
        Value::Number(version) => *version,
        Value::String(version) => js::finite_number(version).unwrap_or_default(),
        _ => 0.0,
    };
    let bots: Vec<&Value> = bots
        .iter()
        .filter(|bot| bot.as_object().is_some())
        .collect();
    let groups = items(&document, "groups")
        .iter()
        .filter(|group| group.as_object().is_some());
    let is_fine = is_export
        && version <= 1.0
        && bots.len() <= MOST_ITEMS
        && groups.count() <= MOST_ITEMS
        && bots.iter().all(|bot| {
            let is_within =
                |keys: &[&str], most: usize| keys.iter().all(|key| items(bot, key).len() <= most);
            is_within(
                &["skills", "apps", "plugins", "integrations", "routines"],
                MOST_ITEMS,
            ) && is_within(&["memories", "user_facts", "userFacts"], MOST_NOTES)
        });
    if !is_fine {
        return None;
    }
    let mut parts = bots
        .into_iter()
        .map(Bot::read)
        .filter(|bot| !bot.name.is_empty());
    let mut bot = parts.next()?;
    let mut written = HashSet::from([bot.instructions.clone()]);
    for part in parts {
        let is_same = !bot.id.is_empty()
            && bot.id == part.id
            && bot.name.to_lowercase() == part.name.to_lowercase();
        if !is_same || !bot.is_within_limits() {
            return None;
        }
        let is_new = written.insert(part.instructions.clone());
        bot.join(part, is_new);
    }
    bot.memories = distinct(bot.memories);
    bot.facts = distinct(bot.facts);
    let mut notes = bot.memories.iter().chain(&bot.facts);
    let is_fine = bot.is_within_limits() && notes.all(|note| length(&bullet(note)) <= LONGEST_FILE);
    is_fine.then_some(bot)
}

/// A note as a line of a list. Its own lines are below it.
pub fn bullet(note: &str) -> String {
    format!("- {}\n", note.replace("\r\n", "\n").replace('\n', "\n  "))
}

/// Each text once, whatever its case and spaces.
fn distinct(texts: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let is_new = |text: &String| seen.insert(js::one_line(text).to_lowercase());
    texts.into_iter().filter(is_new).collect()
}

fn joined<T: Eq + Hash>(mine: Vec<T>, more: Vec<T>) -> Vec<T> {
    let all: IndexSet<T> = mine.into_iter().chain(more).collect();
    all.into_iter().collect()
}

impl Bot {
    fn read(bot: &Value) -> Self {
        Self {
            id: first(bot, &["export_id"]),
            name: one_line(&first(bot, &["name"])),
            title: one_line(&first(bot, &["title"])),
            description: first(bot, &["description"]),
            instructions: whole(bot, &["instructions", "soul", "systemPrompt"]),
            memories: texts(items(bot, "memories")),
            facts: texts(all(bot, &["user_facts", "userFacts"])),
            skills: items(bot, "skills")
                .iter()
                .filter_map(Skill::read)
                .collect(),
            routines: items(bot, "routines")
                .iter()
                .filter_map(Routine::read)
                .collect(),
            apps: joined(
                all(bot, &["apps", "plugins", "integrations"])
                    .into_iter()
                    .filter_map(App::read)
                    .collect(),
                Vec::new(),
            ),
            files: all(bot, &["workspace_files", "workspaceFiles", "files"])
                .into_iter()
                .filter_map(File::read)
                .collect(),
        }
    }

    /// Checked after each part, so that no number of parts holds more than one bot may.
    fn is_within_limits(&self) -> bool {
        let items = [self.skills.len(), self.apps.len(), self.routines.len()];
        let notes = [self.memories.len(), self.facts.len()];
        items.iter().all(|count| *count <= MOST_ITEMS)
            && notes.iter().all(|count| *count <= MOST_NOTES)
    }

    /// Adds a further part of the same export: lists are joined, and the last word counts.
    fn join(&mut self, part: Self, has_new_instructions: bool) {
        let or = |new: String, old: &mut String| {
            if !new.is_empty() {
                *old = new;
            }
        };
        or(part.title, &mut self.title);
        or(part.description, &mut self.description);
        if has_new_instructions {
            join_text(&mut self.instructions, &part.instructions);
        }
        self.memories = joined(std::mem::take(&mut self.memories), part.memories);
        self.facts = joined(std::mem::take(&mut self.facts), part.facts);
        self.routines = joined(std::mem::take(&mut self.routines), part.routines);
        self.apps = joined(std::mem::take(&mut self.apps), part.apps);
        self.files = joined(std::mem::take(&mut self.files), part.files);
        self.join_skills(part.skills);
    }

    /// A skill named again continues the one of an earlier part. Those within a part stay apart.
    fn join_skills(&mut self, more: Vec<Skill>) {
        let mut places: HashMap<String, std::collections::VecDeque<usize>> = HashMap::new();
        for (index, skill) in self
            .skills
            .iter()
            .enumerate()
            .filter(|(_, it)| !it.name.is_empty())
        {
            places
                .entry(skill.name.to_lowercase())
                .or_default()
                .push_back(index);
        }
        for skill in more {
            let place = places.get_mut(&skill.name.to_lowercase());
            let index = place.and_then(std::collections::VecDeque::pop_front);
            match index.and_then(|index| self.skills.get_mut(index)) {
                Some(earlier) => {
                    if earlier.description.is_empty() {
                        earlier.description = skill.description;
                    }
                    join_text(&mut earlier.instructions, &skill.instructions);
                }
                None => self.skills.push(skill),
            }
        }
    }
}

fn join_text(earlier: &mut String, later: &str) {
    if later.is_empty() || earlier == later {
        return;
    }
    if !earlier.is_empty() {
        earlier.push_str("\n\n");
    }
    earlier.push_str(later);
}

impl Skill {
    fn read(skill: &Value) -> Option<Self> {
        match skill {
            Value::String(name) => {
                let is_named = !js::trim(name).is_empty();
                is_named.then(|| Self {
                    name: one_line(name),
                    ..Self::default()
                })
            }
            Value::Object(_) => Some(Self {
                name: one_line(&first(skill, &["name", "title"])),
                description: first(skill, &["description", "summary"]),
                instructions: whole(skill, &["instructions", "body", "content", "text"]),
            }),
            _ => None,
        }
    }
}

impl Routine {
    fn read(routine: &Value) -> Option<Self> {
        routine.as_object()?;
        Some(Self {
            name: one_line(&first(routine, &["name", "title"])),
            instruction: first(routine, &["instruction", "prompt", "instructions", "task"]),
            trigger: first(routine, &["trigger"]).to_lowercase(),
            cron: first(routine, &["schedule_cron", "cron", "cronExpression"]),
            when: first(routine, &["schedule_text", "schedule", "when"]),
            zone: first(routine, &["timezone", "timeZone", "tz"]),
            skills: texts(items(routine, "skills")),
            details: first(routine, &["trigger_details", "details"]),
        })
    }
}

impl App {
    fn read(app: &Value) -> Option<Self> {
        let name = match app {
            Value::String(name) => js::trim(name).to_owned(),
            _ => first(app, &["name", "label", "id", "slug"]),
        };
        let headers = app.at("headers").as_object();
        (!name.is_empty()).then(|| Self {
            name: one_line(&name),
            url: first(app, &["mcp_url", "mcpUrl"]),
            transport: first(app, &["transport", "type"]).to_lowercase(),
            headers: headers
                .map(Object::keys)
                .into_iter()
                .flatten()
                .map(Into::into)
                .collect(),
        })
    }
}

impl File {
    fn read(file: &Value) -> Option<Self> {
        let path = first(file, &["path", "name"]);
        let archive_path = first(file, &["archive_path", "archivePath"]);
        let content = file.at("content").as_str();
        let is_file = !path.is_empty() && (content.is_some() || !archive_path.is_empty());
        is_file.then(|| Self {
            path,
            content: content.unwrap_or_default().into(),
            archive_path,
        })
    }
}
