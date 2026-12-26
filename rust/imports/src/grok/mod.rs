//! What a Grok Bot's export holds. The export and its way of being read adapt OpenMausBot
//! (Apache-2.0), which adapts Hermes' importers (MIT); see NOTICE.

mod read;

use std::collections::{HashMap, HashSet};

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{self, length, trim_end};
use rakazo_core::messages::credentials::looks_like_one;
use rakazo_core::patterns::Pattern;
use rakazo_core::skills::{self, SkillFile};
use url::Url;

pub use read::{Bot, Routine, read};

use crate::leftovers::messages;
use crate::names::Names;
use crate::plan::{
    Instruction, Leftover, Memory, Parsed, Reason, Role, Skill, Skipped, WorkspaceFile,
};
use crate::servers::Server;
use crate::settings::{self, Settings, on_schedule, routine_name};
use crate::text::slug;
use crate::triggers::Trigger;
use crate::{
    Available, LONGEST_DESCRIPTION, LONGEST_FILE, LONGEST_MESSAGE, LONGEST_NAME,
    MOST_WORKSPACE_FILES, skill, workspace,
};
use read::{bullet, one_line};

const LONGEST_SLUG: usize = 64;
const LONGEST_SKILL_DESCRIPTION: usize = 2000;
/// How much longer a message may get when its skills are renamed.
const ROOM_FOR_NAMES: usize = 2000;

pub(crate) fn parse(bot: &Bot, available: &Available) -> Parsed {
    let (skills, mut skipped) = saved_skills(bot);
    let names = skill_names(bot, &skills);
    let is_left = |routine: &&Routine| {
        !routine.instruction.is_empty() && Trigger::of(routine, available).is_none()
    };
    let (leftovers, too_long) = leftovers(bot.routines.iter().filter(is_left), &names);
    skipped.extend(too_long);
    let mut memory = notes("MEMORY", &bot.memories);
    memory.extend(notes("USER", &bot.facts));
    let description = if bot.description.is_empty() {
        &bot.title
    } else {
        &bot.description
    };
    let instructions = || {
        let content = format!("{}\n", bot.instructions);
        Instruction {
            title: "Instructions".into(),
            ..Instruction::of_file("instructions", &content, Role::Working)
        }
    };
    let has_instructions = !bot.instructions.is_empty();
    let workspace_files = files(bot, &mut skipped);
    Parsed {
        name: js::prefix(&bot.name, LONGEST_NAME).into(),
        description: js::prefix(description, LONGEST_DESCRIPTION).into(),
        instructions: has_instructions.then(instructions).into_iter().collect(),
        memory,
        skills: skills.into_iter().flatten().collect(),
        leftovers,
        workspace_files,
        skipped,
    }
}

/// Each skill as it is saved, in the order of the export, and those that cannot be.
fn saved_skills(bot: &Bot) -> (Vec<Option<Skill>>, Vec<Skipped>) {
    let mut names = Names::default();
    let mut skipped = Vec::new();
    let mut saved = Vec::new();
    for (index, source) in bot.skills.iter().enumerate() {
        let is_secret = looks_like_one(&source.name);
        let read = if is_secret {
            None
        } else {
            saved_skill(source, index, &mut names)
        };
        if read.is_none() {
            let number = (index + 1).to_string();
            let is_named = !is_secret && !source.name.is_empty();
            let name = if is_named { &source.name } else { &number };
            skipped.push(Skipped::new(format!("skills/{name}"), Reason::InvalidSkill));
        }
        saved.push(read);
    }
    (saved, skipped)
}

fn saved_skill(source: &read::Skill, index: usize, names: &mut Names) -> Option<Skill> {
    let below = below_front(&source.instructions);
    let front = below.and_then(|_| SkillFile::read(&source.instructions).ok());
    let body = trim_end(below.unwrap_or(&source.instructions));
    if body.is_empty() && front.is_none() {
        return None;
    }
    let own = front
        .as_ref()
        .map(|front| front.description.as_str())
        .unwrap_or_default();
    let first = body
        .split('\n')
        .find(|line| !js::trim(line).is_empty())
        .unwrap_or_default();
    let title = first.trim_start_matches('#');
    let title = if title.len() < first.len() {
        title.trim_start_matches(js::is_space)
    } else {
        first
    };
    let mut descriptions = [source.description.as_str(), own, title].into_iter();
    let description = descriptions
        .find(|text| !text.is_empty())
        .unwrap_or_default();
    let description = one_line(description);
    let description = js::prefix(&description, LONGEST_SKILL_DESCRIPTION);
    let name = match short_name(&source.name) {
        name if name.is_empty() => format!("skill-{}", index + 1),
        name => name,
    };
    let name = names.free(&name, "");
    // A whole file keeps everything but its name, so that what it says it needs stays known.
    let content = if front.is_some() {
        skill::rename(&source.instructions, &name)
    } else {
        format!("{}\n", skills::write(&name, description, body, None).ok()?)
    };
    skill::read(&format!("skills:{name}"), content, &[])
}

/// What is below the fields a skill starts with, if it has any.
fn below_front(text: &str) -> Option<&str> {
    let line = |text: &'static str| ["\r\n", "\n"].map(|end| format!("{text}{end}"));
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let [windows, plain] = line("---");
    let text = text
        .strip_prefix(&windows)
        .or_else(|| text.strip_prefix(&plain))?;
    let (_, below) = text.split_once("\n---")?;
    let below = below.strip_prefix('\r').unwrap_or(below);
    Some(below.strip_prefix('\n').unwrap_or(below))
}

/// A name for a file: letters without their accents.
fn short_name(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    static MARKS: Pattern = Pattern::new(r"\p{M}", "u");
    let name: String = name.nfkd().collect();
    slug(&MARKS.without(&name.to_lowercase()), LONGEST_SLUG)
        .trim_end_matches('-')
        .into()
}

/// The names skills are saved under, by those they have in the export and by themselves. What the
/// export calls by a name goes first.
fn skill_names(bot: &Bot, saved: &[Option<Skill>]) -> HashMap<String, String> {
    let all = bot.skills.iter().zip(saved);
    let all = all.filter_map(|(source, skill)| Some((source, skill.as_ref()?)));
    let mut names = HashMap::new();
    for (source, skill) in all.clone() {
        names.insert(source.name.to_lowercase(), skill.name.clone());
    }
    for (_, skill) in all {
        let own = skill.name.to_lowercase();
        names.entry(own).or_insert_with(|| skill.name.clone());
    }
    names
}

/// Notes as lists in as few documents as an imported file may be long. Each stays whole.
fn notes(stem: &str, notes: &[String]) -> Vec<Memory> {
    let mut documents: Vec<String> = Vec::new();
    let mut size = 0;
    for note in notes {
        let line = bullet(note);
        // The mark and the line break count for each note.
        let length = length(&line);
        match documents.last_mut() {
            Some(document) if size + length <= LONGEST_FILE => {
                document.push_str(&line);
                size += length;
            }
            _ => {
                documents.push(line);
                size = length;
            }
        }
    }
    let named = documents.into_iter().enumerate().map(|(index, content)| {
        let path = match index {
            0 => format!("{stem}.md"),
            index => format!("{stem}-{}.md", index + 1),
        };
        Memory::new(&path, &path, &path, content)
    });
    named.collect()
}

/// Routines the new bot is told about, with every setting the export has, and those that are too
/// long for one message.
pub(crate) fn leftovers<'a>(
    routines: impl Iterator<Item = &'a Routine>,
    skills: &HashMap<String, String>,
) -> (Vec<Leftover>, Vec<Skipped>) {
    let (mut leftovers, mut skipped) = (Vec::new(), Vec::new());
    for (index, routine) in routines.enumerate() {
        let item = leftover(routine, index, skills);
        let told = messages([(item.title.as_str(), item.content.as_str())]);
        let fits = length(&item.content) <= LONGEST_MESSAGE
            && matches!(told.as_slice(), [only] if length(only) <= LONGEST_MESSAGE - ROOM_FOR_NAMES);
        if fits {
            leftovers.push(item);
        } else {
            let is_secret = looks_like_one(&item.title);
            let title = if is_secret { "Routine" } else { &item.title };
            skipped.push(Skipped::new(
                format!("routines: {title}"),
                Reason::Unsupported,
            ));
        }
    }
    (leftovers, skipped)
}

fn leftover(routine: &Routine, index: usize, skills: &HashMap<String, String>) -> Leftover {
    let used = routine.skills.iter().map(|name| {
        let saved = skills.get(&name.to_lowercase());
        saved.map_or_else(|| name.clone(), |saved| format!("@{saved}"))
    });
    let used = used.collect::<Vec<_>>().join(", ");
    let name = js::one_line(&routine.name);
    let title = js::prefix(&name, LONGEST_NAME);
    let title = if title.is_empty() { "Routine" } else { title };
    let trigger = Some(routine.trigger.as_str()).filter(|trigger| !trigger.is_empty());
    let fields = [
        // A name too long for the title is whole here.
        ("Name", if name == title { "" } else { &name }),
        ("Trigger", trigger.unwrap_or("unknown")),
        ("Details", &routine.details),
        ("Schedule", &routine.when),
        ("Cron", &routine.cron),
        ("Time zone", &routine.zone),
        ("Skills", &used),
    ];
    let fields = fields.into_iter().filter(|(_, value)| !value.is_empty());
    let fields = fields.map(|(label, value)| format!("- {label}: {value}"));
    let fields = fields.collect::<Vec<_>>().join("\n");
    Leftover {
        id: format!("leftover:routine:{index}"),
        title: title.into(),
        content: format!("{fields}\n\n{}\n", routine.instruction),
        has_key: false,
    }
}

fn files(bot: &Bot, skipped: &mut Vec<Skipped>) -> Vec<WorkspaceFile> {
    let mut files: Vec<WorkspaceFile> = Vec::new();
    let mut seen = HashSet::new();
    for file in bot.files.iter().filter(|file| file.is_sent()) {
        let path = workspace::safe(&file.path);
        // A path that tells where keys are is not shown.
        if workspace::holds_keys(path.unwrap_or(&file.path)) {
            skipped.push(Skipped::new("workspace file", Reason::ContainsKey));
            continue;
        }
        let Some(path) = path else {
            let shown = one_line(&file.path);
            let shown = Some(js::prefix(&shown, LONGEST_NAME)).filter(|path| !path.is_empty());
            let shown = format!("workspace: {}", shown.unwrap_or("file"));
            skipped.push(Skipped::new(shown, Reason::Unsupported));
            continue;
        };
        let reason = if looks_like_one(&file.content) {
            Some(Reason::ContainsKey)
        } else if file.content.contains('\0')
            || file.content.len() > LONGEST_FILE
            || files.len() >= MOST_WORKSPACE_FILES
        {
            Some(Reason::Unsupported)
        } else {
            None
        };
        if let Some(reason) = reason {
            skipped.push(Skipped::new(format!("workspace/{path}"), reason));
        } else if seen.insert(path.to_lowercase()) {
            files.push(WorkspaceFile {
                id: format!("workspace:{path}"),
                path: path.into(),
                content: file.content.clone(),
            });
        }
    }
    files
}

/// Its routines and connected apps. An export has no model to choose and never holds keys.
pub(crate) fn settings(bot: &Bot, contract: &Contract, available: &Available) -> Settings {
    let mut settings = Settings::default();
    let (skills, _) = saved_skills(bot);
    let skills = skill_names(bot, &skills);
    for (index, source) in bot.routines.iter().enumerate() {
        // One that could not be read in full is named, so that it is known to be missing.
        let trigger = Trigger::of(source, available);
        if !source.instruction.is_empty() && trigger.is_none() {
            continue;
        }
        let routine = trigger.and_then(|trigger| routine(source, trigger, &skills));
        match routine {
            Some(routine) => settings.routines.push(settings::Routine {
                id: format!("routine:{index}"),
                ..routine
            }),
            None => {
                let number = (index + 1).to_string();
                let is_shown = !source.name.is_empty() && !looks_like_one(&source.name);
                let label = if is_shown { &source.name } else { &number };
                let path = format!("routines: {label}");
                settings
                    .skipped
                    .push(Skipped::new(path, Reason::Unsupported));
            }
        }
    }
    for (index, app) in bot.apps.iter().enumerate() {
        // A name with a key in it is neither saved nor shown.
        if looks_like_one(&app.name) || app.headers.iter().any(|name| looks_like_one(name)) {
            let path = format!("apps: {}", index + 1);
            settings
                .skipped
                .push(Skipped::new(path, Reason::Unsupported));
            continue;
        }
        let path = format!("apps: {}", app.name);
        if app.url.is_empty() {
            settings.skipped.push(Skipped::new(path, Reason::Reconnect));
            continue;
        }
        let read = || {
            let headers = app
                .headers
                .iter()
                .map(|name| (name.as_str(), Value::from("")));
            let entry = Object::from_iter([
                ("url", Value::from(app.url.as_str())),
                ("transport", app.transport.as_str().into()),
                ("headers", headers.collect::<Object>().into()),
            ]);
            let id = format!("mcp:{index}");
            Server::read(contract, id, &app.name, &entry.into(), &|_| false)
        };
        match is_open_address(app).then(read).flatten() {
            Some(server) => settings.servers.push(server),
            None => settings
                .skipped
                .push(Skipped::new(path, Reason::Unsupported)),
        }
    }
    settings
}

fn routine(
    source: &Routine,
    trigger: Trigger,
    skills: &HashMap<String, String>,
) -> Option<settings::Routine> {
    let texts = [
        &source.name,
        &source.instruction,
        &source.details,
        &source.when,
        &source.trigger,
    ];
    if source.instruction.is_empty() || texts.into_iter().any(|text| looks_like_one(text)) {
        return None;
    }
    let more = [source.details.as_str(), source.when.as_str()];
    let more = more.into_iter().filter(|text| !text.is_empty());
    let mut prompt = if let Trigger::Schedule(_) = trigger {
        let parts = std::iter::once(source.instruction.as_str()).chain(more);
        parts.collect::<Vec<_>>().join("\n\n")
    } else {
        // What it is for comes first, so that it is read before the event.
        let scope = more.map(js::one_line).collect::<Vec<_>>().join("; ");
        let scope = if scope.is_empty() {
            scope
        } else {
            format!(" ({scope})")
        };
        format!(
            "Trigger: {}{scope}\n\n{}",
            source.trigger, source.instruction
        )
    };
    if length(&prompt) > LONGEST_FILE {
        return None;
    }
    let used = source
        .skills
        .iter()
        .filter_map(|name| skills.get(&name.to_lowercase()));
    let used: Vec<String> = used.map(|name| format!("@{name}")).collect();
    if !used.is_empty() {
        prompt = format!("{prompt}\n\nUse these skills: {}.", used.join(", "));
    }
    match trigger {
        Trigger::Schedule(crons) => {
            let cron = crons.into_iter().next();
            on_schedule(&source.name, &prompt, cron, &source.zone, false).ok()
        }
        trigger => Some(settings::Routine {
            id: String::new(),
            name: routine_name(&source.name),
            prompt,
            trigger,
            zone: None,
            warnings: Vec::new(),
        }),
    }
}

/// Whether the app is at a public address that carries no key.
fn is_open_address(app: &read::App) -> bool {
    let transports = ["", "sse", "http", "streamable_http", "streamable-http"];
    let is_known = transports.contains(&app.transport.as_str());
    if !is_known || looks_like_one(&app.url) {
        return false;
    }
    let Ok(url) = Url::parse(&app.url) else {
        return false;
    };
    let Some(path) = js::decode_component(url.path()) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    let has_key = host.split('.').chain(path.split('/')).any(|part| {
        let has = |is: fn(&u8) -> bool| part.as_bytes().iter().any(is);
        part.len() >= 24
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            && has(u8::is_ascii_digit)
            && has(u8::is_ascii_alphabetic)
    });
    let has_more = [url.query(), url.fragment(), url.password()]
        .into_iter()
        .flatten();
    url.scheme() == "https"
        && url.username().is_empty()
        && has_more.into_iter().all(str::is_empty)
        && !has_key
}
