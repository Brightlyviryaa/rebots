//! The skills of an import: the `SKILL.md` as it was written, and what it needs to work here.

use indexmap::IndexSet;
use rakazo_core::js::{self, is_space, trim};
use rakazo_core::patterns::Pattern;
use rakazo_core::skills::{self, SkillFile};
use rakazo_core::yaml::{self, Value};

use crate::plan::{Need, Reason, Skill, Skipped, Status, Warning};
use crate::text::{by_units, fence, is_word, lines};
use crate::{Files, Siblings};

const LONGEST: usize = 100_000;
const MOST_NAMES: usize = 100;

/// Languages that a shell or an interpreter runs.
const RUNNABLE: [&str; 28] = [
    "bash",
    "sh",
    "shell",
    "zsh",
    "fish",
    "console",
    "powershell",
    "pwsh",
    "ps1",
    "cmd",
    "bat",
    "python",
    "python3",
    "py",
    "javascript",
    "js",
    "node",
    "typescript",
    "ts",
    "ruby",
    "rb",
    "perl",
    "php",
    "applescript",
    "osascript",
    "lua",
    "go",
    "rust",
];

pub(crate) fn is_path(path: &str) -> bool {
    let path = path.strip_prefix(".agents/").unwrap_or(path);
    let folders = path.strip_prefix("skills/");
    let folders = folders.and_then(|path| path.strip_suffix("/SKILL.md"));
    folders.is_some_and(|folders| {
        let mut folders = folders.split('/');
        folders.clone().count() <= 4 && folders.all(|folder| !folder.is_empty())
    })
}

/// The skills among the files of a folder, and those that cannot be read.
pub(crate) fn all(files: &Files, siblings: &Siblings) -> (Vec<Skill>, Vec<Skipped>) {
    let mut found: Vec<_> = files.iter().filter(|(path, _)| is_path(path)).collect();
    found.sort_by(|(one, _), (other, _)| by_units(one, other));
    let (mut skills, mut skipped) = (Vec::new(), Vec::new());
    for (path, content) in found {
        let siblings = siblings.get(path).map_or(&[][..], Vec::as_slice);
        match read(&format!("skills:{path}"), content.clone(), siblings) {
            Some(skill) => skills.push(skill),
            None => skipped.push(Skipped::new(path, Reason::InvalidSkill)),
        }
    }
    (skills, skipped)
}

/// The skill keeps every byte of its file. Only a copy with one kind of line break is looked at.
pub(crate) fn read(id: &str, content: String, siblings: &[String]) -> Option<Skill> {
    if js::length(&content) > LONGEST {
        return None;
    }
    let view = lines(content.strip_prefix('\u{feff}').unwrap_or(&content));
    let file = SkillFile::read(&view).ok()?;
    let needed = Needed::by(&view);
    let has_files = needs_files(&file.body);
    let runs_file = has_files && siblings.iter().any(|name| name.starts_with("scripts/"));
    let runs_code = holds_code(&file.body) || runs_file;
    let mut warnings = Vec::new();
    if !needed.names.is_empty() || needed.is_for_others {
        warnings.push(Warning::NeedsSetup);
    }
    let mut needs = Vec::new();
    if !needed.names.is_empty() {
        needs.push(Need::Requires(needed.names));
    }
    if has_files {
        warnings.push(Warning::BundledFiles);
        needs.push(Need::BundledFiles);
    }
    if runs_code {
        warnings.push(Warning::RunsCode);
    }
    let status = if needed.is_for_others {
        Status::Unsupported("other_platform")
    } else if needs.is_empty() && runs_code {
        Status::NeedsReview
    } else {
        Status::of(needs)
    };
    Some(Skill {
        id: id.into(),
        title: file.name.clone(),
        name: file.name,
        description: file.description,
        content,
        warnings,
        status,
        has_key: false,
    })
}

/// Whether the text refers to files next to it.
fn needs_files(body: &str) -> bool {
    static FILES: Pattern = Pattern::new(
        r#"\{baseDir\}|(?:^|[\s(`'"/])(?:scripts|references|templates|assets)/"#,
        "m",
    );
    FILES.is_in(body)
}

fn is_break(letter: char) -> bool {
    matches!(letter, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Whether there is a block of code in a language that is run, or a script's first line.
fn holds_code(body: &str) -> bool {
    let mut line = body;
    loop {
        if line.starts_with("#!") || opens_code(line) {
            return true;
        }
        match line.split_once(is_break) {
            Some((_, rest)) => line = rest,
            None => return false,
        }
    }
}

fn opens_code(line: &str) -> bool {
    let start = line.trim_start_matches(|letter| is_space(letter) && !is_break(letter));
    let Some((_, marks)) = fence(start) else {
        return false;
    };
    let language = start.get(marks..).unwrap_or_default();
    let language = language.trim_start_matches(is_space);
    let end = language.find(|letter| !is_word(letter));
    let language = language.get(..end.unwrap_or(language.len()));
    let is_run = |language: &str| {
        let mut all = RUNNABLE.iter();
        all.any(|one| one.eq_ignore_ascii_case(language))
    };
    language.is_some_and(is_run)
}

/// What a skill says it needs: OpenClaw's `metadata.openclaw.requires` and `os`, and Hermes'
/// `platforms`, `prerequisites`, `required_environment_variables` and
/// `metadata.hermes.requires_toolsets`.
struct Needed {
    names: Vec<String>,
    /// It names the systems it works on, and Linux, on which skills run here, is none of them.
    is_for_others: bool,
}

impl Needed {
    fn by(view: &str) -> Self {
        let front = view.strip_prefix("---\n").and_then(|text| {
            let (front, _) = text.split_once("\n---")?;
            yaml::read_strictly(front, MOST_NAMES).ok()
        });
        let front = front.unwrap_or(Value::Null);
        let metadata = field(&front, "metadata");
        let openclaw = field(metadata, "openclaw");
        let requires = field(openclaw, "requires");
        let mut names = IndexSet::new();
        for key in ["bins", "anyBins", "env", "config"] {
            collect(field(requires, key), &mut names);
        }
        collect(
            field(field(&front, "prerequisites"), "commands"),
            &mut names,
        );
        collect(field(&front, "required_environment_variables"), &mut names);
        let toolsets = field(field(metadata, "hermes"), "requires_toolsets");
        collect(toolsets, &mut names);
        let systems = [
            field(openclaw, "os"),
            field(&front, "os"),
            field(&front, "platforms"),
        ];
        Self {
            names: names.into_iter().collect(),
            is_for_others: systems.into_iter().any(is_without_linux),
        }
    }
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    let map = value.as_map();
    map.and_then(|map| map.get(key)).unwrap_or(&Value::Null)
}

fn collect(value: &Value, names: &mut IndexSet<String>) {
    let mut add = |name: &str| {
        let name = trim(name);
        if !name.is_empty() {
            names.insert(name.into());
        }
    };
    match value {
        Value::Text(name) => add(name),
        Value::List(items) => {
            let named = items.iter().map(|item| match item {
                Value::Text(_) => item,
                item => field(item, "name"),
            });
            named.filter_map(Value::as_str).for_each(add);
        }
        Value::Map(map) => map.iter().for_each(|(name, _)| add(name)),
        _ => {}
    }
}

fn is_without_linux(systems: &Value) -> bool {
    /// A list of one system is written like that system.
    fn is_linux(system: &Value) -> bool {
        match system {
            Value::Text(name) => name.to_lowercase() == "linux",
            Value::List(items) => matches!(items.as_slice(), [only] if is_linux(only)),
            _ => false,
        }
    }
    let systems = systems.as_list();
    systems.is_some_and(|systems| !systems.is_empty() && !systems.iter().any(is_linux))
}

/// Changes only what the file says the skill's name is, and keeps every other byte.
pub fn rename(content: &str, name: &str) -> String {
    let renamed = skills::front(content).and_then(|front| {
        let (before, rest) = content.split_at_checked(front.start)?;
        let (fields, after) = rest.split_at_checked(front.len())?;
        let value = name_in(fields)?;
        let start = fields.get(..value.start)?;
        let end = fields.get(value.end..)?;
        Some(format!("{before}{start} {}{end}{after}", scalar(name)))
    });
    renamed.unwrap_or_else(|| content.into())
}

/// Where the name's value is, with the lines it goes on in.
fn name_in(fields: &str) -> Option<std::ops::Range<usize>> {
    let mut at = 0;
    let start = loop {
        let line = fields.get(at..)?;
        let mut keys = ["name", "\"name\"", "'name'"].into_iter();
        let after = keys.find_map(|key| {
            let blank = |letter| matches!(letter, ' ' | '\t');
            line.strip_prefix(key)?
                .trim_start_matches(blank)
                .strip_prefix(':')
        });
        if let Some(after) = after {
            break fields.len() - after.len();
        }
        let next = line.find(is_break)?;
        at += next + line.get(next..)?.chars().next()?.len_utf8();
    };
    let is_end = |letter| matches!(letter, '\n' | '\r');
    let rest = fields.get(start..)?;
    let value = rest.get(..rest.find(is_end).unwrap_or(rest.len()))?;
    let end = start + value.len();
    let rest = fields.get(end..)?;
    let value = trim(value);
    let more = if value.starts_with(['|', '>']) {
        block(rest)
    } else if value.is_empty() || value.starts_with('#') {
        indented(rest)
    } else {
        0
    };
    Some(start..end + more)
}

/// What follows a line break, if this starts with one.
fn next_line(text: &str) -> Option<&str> {
    text.strip_prefix("\r\n")
        .or_else(|| text.strip_prefix('\n'))
}

/// How long the lines of a text are that is written below its key: indented ones and empty ones.
fn block(text: &str) -> usize {
    let mut rest = text;
    while let Some(line) = next_line(rest) {
        let is_indented = line.starts_with([' ', '\t']);
        let end = if is_indented {
            line.find(is_break)
        } else {
            Some(0)
        };
        let after = end.map_or("", |end| line.get(end..).unwrap_or_default());
        if !after.is_empty() && next_line(after).is_none() {
            break;
        }
        rest = after;
    }
    text.len() - rest.len()
}

/// How long the indented lines are that a name starts on when none stands next to its key, with
/// the empty ones before them. An indented comment does not belong to it.
fn indented(text: &str) -> usize {
    let (mut kept, mut rest) = (text, text);
    while let Some(line) = next_line(rest) {
        let words = line.trim_start_matches([' ', '\t']);
        if words.len() == line.len() {
            if next_line(line).is_none() {
                break;
            }
            rest = line;
        } else if words.starts_with('#') {
            break;
        } else {
            let end = words.find(['\r', '\n']).unwrap_or(words.len());
            rest = words.get(end..).unwrap_or_default();
            kept = rest;
        }
    }
    text.len() - kept.len()
}

/// The name as YAML, in quotes unless it can only be read as a text.
fn scalar(name: &str) -> String {
    const OTHERS: [&str; 8] = ["true", "false", "null", "yes", "no", "on", "off", "~"];
    let is_plain = name.starts_with(|letter: char| letter.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|letter| is_word(letter) || matches!(letter, ' ' | '.' | '-'))
        && !name.ends_with(' ')
        && !OTHERS.iter().any(|other| other.eq_ignore_ascii_case(name))
        && !is_number(name);
    if is_plain {
        name.into()
    } else {
        js::json_text(&name)
    }
}

fn is_number(name: &str) -> bool {
    let is_digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    match name.split_once('.') {
        Some((whole, part)) => is_digits(whole) && is_digits(part),
        None => is_digits(name),
    }
}
