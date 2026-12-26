//! What a Hermes home holds.

use rakazo_core::js::trim;

use crate::plan::{Instruction, Memory, Parsed, Reason, Role, Skipped};
use crate::text::{by_units, lines};
use crate::{Folder, Siblings, skill, stock};

const INSTRUCTIONS: [(&str, Role); 4] = [
    ("SOUL.md", Role::Persona),
    ("AGENTS.md", Role::Working),
    ("HERMES.md", Role::Working),
    (".hermes.md", Role::Working),
];
/// Hermes keeps its notes in a folder. Here they have the same names without it.
const MEMORY: [(&str, &str); 2] = [
    ("memories/MEMORY.md", "MEMORY.md"),
    ("memories/USER.md", "USER.md"),
];
pub const FILES: [&str; 6] = [
    "SOUL.md",
    "AGENTS.md",
    "HERMES.md",
    ".hermes.md",
    "memories/MEMORY.md",
    "memories/USER.md",
];
/// Files no other assistant has.
pub const SIGNS: [&str; 4] = [
    "memories/MEMORY.md",
    "memories/USER.md",
    "HERMES.md",
    ".hermes.md",
];

pub(crate) fn parse(folder: &Folder, siblings: &Siblings) -> Parsed {
    let content = |path: &str| folder.files.get(path).map_or("", String::as_str);
    let instructions = INSTRUCTIONS.into_iter().filter_map(|(path, role)| {
        let content = content(path);
        let mut item = Instruction::of_file(path, content, role);
        item.is_stock = role == Role::Persona && stock::is_of_hermes(content);
        (!trim(content).is_empty()).then_some(item)
    });
    let memory = MEMORY.into_iter().filter_map(|(source, path)| {
        let content = notes(content(source));
        (!content.is_empty()).then(|| Memory::new(source, source, path, content))
    });
    // Its own library is not offered, only the skills someone added.
    let (mut skills, mut skipped) = skill::all(&folder.files, siblings);
    skills.retain(|skill| {
        let path = skill.id.strip_prefix("skills:").unwrap_or(&skill.id);
        let folder_name = path.rsplit('/').nth(1).unwrap_or_default();
        let names = [skill.title.as_str(), folder_name];
        let is_own = !names
            .iter()
            .any(|name| folder.builtin.contains(&name.to_lowercase()));
        if !is_own {
            skipped.push(Skipped::new(path, Reason::Builtin));
        }
        is_own
    });
    skipped.sort_by(|one, other| by_units(&one.path, &other.path));
    Parsed {
        name: "Hermes".into(),
        instructions: instructions.collect(),
        memory: memory.collect(),
        skills,
        skipped,
        ..Parsed::default()
    }
}

/// Its notes stand between lines of `§`. Each becomes a paragraph.
fn notes(content: &str) -> String {
    let content = lines(content);
    let mut notes = vec![Vec::new()];
    for line in content.split('\n') {
        if trim(line) == "§" {
            notes.push(Vec::new());
        } else if let Some(note) = notes.last_mut() {
            note.push(line);
        }
    }
    let notes = notes.iter().map(|lines| trim(&lines.join("\n")).to_owned());
    let notes: Vec<String> = notes.filter(|note| !note.is_empty()).collect();
    if notes.is_empty() {
        return String::new();
    }
    format!("{}\n", notes.join("\n\n"))
}
