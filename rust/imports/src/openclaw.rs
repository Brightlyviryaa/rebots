//! What an OpenClaw workspace holds.

use std::collections::HashMap;

use indexmap::IndexSet;
use rakazo_core::js::{is_space, one_line, trim};
use rakazo_core::patterns::Pattern;

use crate::plan::{Instruction, Memory, Parsed, Reason, Role, Skipped};
use crate::text::{by_units, is_word, lines};
use crate::{Folder, Siblings, skill, stock};

const INSTRUCTIONS: [(&str, Role); 2] = [("SOUL.md", Role::Persona), ("AGENTS.md", Role::Working)];
/// Read for the bot's name and description only.
const IDENTITY: &str = "IDENTITY.md";
const MEMORY: [&str; 2] = ["MEMORY.md", "USER.md"];
/// What its runtime does at certain times, which nothing here does.
const RUNTIME: [&str; 4] = ["TOOLS.md", "HEARTBEAT.md", "BOOTSTRAP.md", "BOOT.md"];
pub const FILES: [&str; 9] = [
    "SOUL.md",
    "AGENTS.md",
    IDENTITY,
    "MEMORY.md",
    "USER.md",
    "TOOLS.md",
    "HEARTBEAT.md",
    "BOOTSTRAP.md",
    "BOOT.md",
];

/// Whether this is its notes of one day.
pub fn is_daily(path: &str) -> bool {
    let name = path
        .strip_prefix("memory/")
        .and_then(|name| name.strip_suffix(".md"));
    name.is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// The agent a workspace is of, where its folder has the name of one.
pub(crate) fn agent(root: &str) -> Option<&str> {
    let breaks = ['\n', '\r', '\u{2028}', '\u{2029}'];
    let agent = root.strip_prefix("workspace-");
    agent.filter(|agent| !agent.is_empty() && !agent.contains(breaks))
}

pub(crate) fn parse(folder: &Folder, siblings: &Siblings) -> Parsed {
    let files = &folder.files;
    let content = |path: &str| files.get(path).map_or("", String::as_str);
    let instructions = INSTRUCTIONS.into_iter().filter_map(|(path, role)| {
        let content = content(path);
        let mut item = Instruction::of_file(path, content, role);
        item.is_stock = stock::is_of_openclaw(path, content);
        if role == Role::Working && !item.is_stock {
            item.mentions = mentions(content);
        }
        (!trim(content).is_empty()).then_some(item)
    });
    let mut daily: Vec<&str> = files
        .keys()
        .map(String::as_str)
        .filter(|path| is_daily(path))
        .collect();
    daily.sort_by(|one, other| by_units(one, other));
    let memory = MEMORY.into_iter().chain(daily).filter_map(|path| {
        let content = content(path);
        let mut item = Memory::new(path, path, path, content.into());
        item.is_stock = stock::is_of_openclaw(path, content);
        (!trim(content).is_empty()).then_some(item)
    });
    let identity = Identity::read(content(IDENTITY));
    let (skills, invalid) = skill::all(files, siblings);
    let mut skipped: Vec<Skipped> = RUNTIME
        .into_iter()
        .filter(|path| files.contains_key(*path))
        .map(|path| Skipped::new(path, Reason::Runtime))
        .collect();
    if stock::is_of_openclaw(IDENTITY, content(IDENTITY)) {
        skipped.push(Skipped::new(IDENTITY, Reason::Default));
    }
    let unused = identity.unused.iter();
    skipped
        .extend(unused.map(|label| Skipped::new(format!("{IDENTITY}: {label}"), Reason::Runtime)));
    skipped.extend(invalid);
    skipped.sort_by(|one, other| by_units(&one.path, &other.path));
    let name = identity.name.as_deref().or_else(|| agent(&folder.root));
    Parsed {
        name: name.unwrap_or("OpenClaw").into(),
        description: identity.description.unwrap_or_default(),
        instructions: instructions.collect(),
        memory: memory.collect(),
        skills,
        skipped,
        ..Parsed::default()
    }
}

/// Hints that OpenClaw's template has in place of values.
const HINTS: [&str; 6] = [
    "not set yet",
    "pick something you like",
    "ai? robot? familiar? ghost in the machine? something weirder?",
    "how do you come across? sharp? warm? chaotic? calm?",
    "your signature - pick one that feels right",
    "workspace-relative path, http(s) url, or data uri",
];

/// What an agent says it is, in lines of `- Label: value`.
struct Identity {
    name: Option<String>,
    description: Option<String>,
    /// What a bot here has no place for.
    unused: Vec<&'static str>,
}

fn is_mark(letter: char) -> bool {
    matches!(letter, '*' | '_' | '`')
}

impl Identity {
    fn read(content: &str) -> Self {
        let mut fields: HashMap<String, String> = HashMap::new();
        for line in lines(content).split('\n') {
            let line = trim(line);
            let line = line
                .strip_prefix('-')
                .unwrap_or(line)
                .trim_start_matches(is_space);
            let Some((label, value)) = line.split_once(':').filter(|(label, _)| !label.is_empty())
            else {
                continue;
            };
            // Marks around the label and its colon belong to neither.
            let word = label.trim_start_matches(is_mark);
            let marks = label.get(..label.len() - word.len()).unwrap_or_default();
            let is_marked = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_alphabetic());
            let value = value
                .strip_prefix(marks)
                .filter(|_| is_marked)
                .unwrap_or(value);
            let label = trim(&label.replace(is_mark, "")).to_lowercase();
            let value = known(value);
            if !value.is_empty() {
                fields.entry(label).or_insert(value);
            }
        }
        let description = ["theme", "creature", "vibe"]
            .into_iter()
            .find(|it| fields.contains_key(*it));
        let unused = [("emoji", "Emoji"), ("avatar", "Avatar")].into_iter();
        Self {
            unused: unused
                .filter(|(label, _)| fields.contains_key(*label))
                .map(|(_, title)| title)
                .collect(),
            description: description.and_then(|label| fields.remove(label)),
            name: fields.remove("name"),
        }
    }
}

/// The value without the marks around it, unless it is only a hint.
fn known(value: &str) -> String {
    let mut value = trim(value);
    while let Some(inner) = unmarked(value) {
        value = trim(inner);
    }
    let within = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'));
    let hint = one_line(within.unwrap_or(value)).replace(['\u{2013}', '\u{2014}'], "-");
    let is_hint = HINTS.contains(&hint.to_lowercase().as_str())
        || within.is_some_and(|text| !text.contains(['\u{2028}', '\u{2029}']));
    if is_hint {
        String::new()
    } else {
        one_line(value)
    }
}

/// What is between the same marks at both ends: up to two stars or underscores, or any number of
/// backticks.
fn unmarked(value: &str) -> Option<&str> {
    let mark = value.chars().next().filter(|mark| is_mark(*mark))?;
    let before = value.len() - value.trim_start_matches(mark).len();
    let after = value.len() - value.trim_end_matches(mark).len();
    let most = if mark == '`' { usize::MAX } else { 2 };
    let around = before.min(after).min((value.len() - 1) / 2).min(most);
    value
        .get(around..value.len() - around)
        .filter(|_| around > 0)
}

/// Headings and files that mean something to OpenClaw's own runtime only.
fn mentions(content: &str) -> Vec<String> {
    static FILES: Pattern = Pattern::new(
        r"\b(BOOTSTRAP\.md|HEARTBEAT\.md|BOOT\.md|memory/YYYY-MM-DD\.md)\b",
        "",
    );
    let mut found = IndexSet::new();
    for line in lines(content).split('\n') {
        if let Some(heading) = runtime_heading(trim(line)) {
            found.insert(heading.to_owned());
        }
        found.extend(FILES.every(line, 1).into_iter().map(ToOwned::to_owned));
    }
    found.into_iter().collect()
}

fn runtime_heading(line: &str) -> Option<&str> {
    let title = line.trim_start_matches('#');
    if !(1..=6).contains(&(line.len() - title.len())) || !title.starts_with(is_space) {
        return None;
    }
    let words = title.trim_start_matches(|letter| !is_word(letter));
    let is = |known: &str| words.eq_ignore_ascii_case(known);
    let beat = words
        .get(..9)
        .filter(|word| word.eq_ignore_ascii_case("heartbeat"));
    let is_beat = beat.is_some_and(|_| {
        let rest = words.get(9..).unwrap_or_default();
        let rest = rest.strip_prefix(['s', 'S']).unwrap_or(rest);
        !rest.starts_with(is_word) && !rest.contains(['\u{2028}', '\u{2029}'])
    });
    (is("first run") || is("session startup") || is_beat).then(|| trim(title))
}
