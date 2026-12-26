//! The skills of a plugin. Its agents and commands become skills too. Mirrors `collectSkills`,
//! `collectAgents` and `collectCommands` in
//! `packages/adapters/src/integrations/plugin-connectors.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use rakazo_core::js;
use rakazo_core::skills::{SkillFile, write};

use super::github::{LINK, MOST_RESOURCES, MOST_RESOURCES_BYTES, NOT_READ, TOO_LARGE};
use super::parse::{Files, Skipped};
use super::paths::{command, folder, is_agent, is_owned, is_plugin_skill, is_resource, is_skill};
use super::resources::referenced;
use super::skills_prompt;

const LONGEST_DESCRIPTION: usize = 2000;

#[derive(Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub content: Arc<str>,
    /// The text files beside it, by their paths in its folder.
    pub files: Vec<(String, Arc<str>)>,
}

/// What was taken from the plugin so far.
struct Taken<'a> {
    names: HashSet<String>,
    skills: Vec<Skill>,
    skipped: &'a mut Vec<Skipped>,
}

impl Taken<'_> {
    fn skip(&mut self, name: impl Into<String>, reason: impl Into<String>) {
        self.skipped.push(Skipped {
            kind: "skill_invalid",
            name: name.into(),
            reason: reason.into(),
        });
    }
}

fn is_missing(content: &str) -> bool {
    matches!(content, NOT_READ | LINK | TOO_LARGE)
}

/// Why a skill cannot be taken with these files beside it.
fn refusal(files: &[(String, Arc<str>)]) -> Option<&'static str> {
    if files.iter().any(|(path, _)| !is_resource(path)) {
        return Some("Skills with binary or unsupported files are not supported");
    }
    if files.len() > MOST_RESOURCES {
        return Some("Skill has too many files");
    }
    if files.iter().any(|(_, content)| &**content == LINK) {
        return Some("Skills with links or submodules are not supported");
    }
    let is_large = files.iter().any(|(_, content)| &**content == TOO_LARGE);
    let bytes: usize = files.iter().map(|(_, content)| content.len()).sum();
    (is_large || bytes > MOST_RESOURCES_BYTES).then_some("Skill files are too large")
}

fn collect_skills(files: &Files, has_manifest: bool, taken: &mut Taken) {
    let all = files.keys().map(String::as_str);
    let documents: HashSet<&str> = all.filter(|path| is_skill(path)).collect();
    for (path, file) in files {
        if !is_skill(path) || (has_manifest && !is_plugin_skill(path)) {
            continue;
        }
        if is_missing(&file.content) {
            let reason = "Skill content is unavailable or exceeds import limits";
            taken.skip(path, reason);
            continue;
        }
        let skill = match SkillFile::read(&file.content) {
            Ok(skill) => skill,
            Err(reason) => {
                taken.skip(path, reason);
                continue;
            }
        };
        let key = skill.name.to_lowercase();
        if taken.names.contains(&key) {
            taken.skip(
                skill.name,
                "Another skill in this catalog has the same name",
            );
            continue;
        }
        let folder = folder(path);
        let beside = files
            .iter()
            .filter(|(file, _)| is_owned(file, path, &documents));
        let beside = beside.filter_map(|(path, file)| Some((path.strip_prefix(folder)?, file)));
        let beside: Vec<_> = beside.collect();
        let paths: Vec<&str> = beside.iter().map(|(path, _)| *path).collect();
        let needed: HashSet<&str> = referenced(&skill.body, &paths).into_iter().collect();
        let mut lacking = beside.iter();
        if lacking.any(|(path, file)| needed.contains(path) && is_missing(&file.content)) {
            let reason = "The skill references companion files that are unavailable or exceed the import limits";
            taken.skip(skill.name, reason);
            continue;
        }
        let kept = beside.into_iter().filter(|(_, file)| match has_manifest {
            true => &*file.content != NOT_READ,
            false => !is_missing(&file.content),
        });
        let kept = kept.map(|(path, file)| (path.to_owned(), file.content.clone()));
        let kept: Vec<_> = kept.collect();
        // A skill whose scripts would be missing must not work by halves.
        if let Some(reason) = refusal(&kept) {
            taken.skip(skill.name, reason);
            continue;
        }
        taken.names.insert(key);
        taken.skills.push(Skill {
            name: skill.name,
            description: skill.description,
            content: file.content.clone(),
            files: kept,
        });
    }
}

/// An agent becomes a skill that hands its task to a helper with the agent's instructions, so that
/// the plugin's skills can still name it.
fn collect_agents(files: &Files, taken: &mut Taken) {
    for (path, file) in files {
        if !is_agent(path) {
            continue;
        }
        let agent = match SkillFile::read(&file.content) {
            Ok(agent) => agent,
            Err(reason) => {
                taken.skip(path, reason);
                continue;
            }
        };
        if !taken.names.insert(agent.name.to_lowercase()) {
            continue;
        }
        let body = skills_prompt::helper(&agent.name, &agent.body);
        // The name and the description fit, as the file with them was read.
        let Ok(content) = write(&agent.name, &agent.description, &body, None) else {
            continue;
        };
        taken.skills.push(Skill {
            name: agent.name,
            description: agent.description,
            content: content.into(),
            files: Vec::new(),
        });
    }
}

/// What stands between two lines of `---` at the start, and what follows it.
fn front(text: &str) -> Option<(&str, &str)> {
    let after_break = |text| {
        let text: &str = text;
        text.strip_prefix("\r\n")
            .or_else(|| text.strip_prefix('\n'))
    };
    let rest = after_break(text.strip_prefix("---")?)?;
    let at = rest.find("\n---")?;
    let (front, rest) = rest.split_at_checked(at)?;
    let rest = rest.strip_prefix("\n---")?;
    let rest = rest.strip_prefix('\r').unwrap_or(rest);
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    Some((front.strip_suffix('\r').unwrap_or(front), rest))
}

/// A command is a prompt to fill in, which a skill that is called by its name is too.
fn collect_commands(files: &Files, taken: &mut Taken) {
    for (path, file) in files {
        // One named like a skill of the plugin repeats it.
        let name = command(path).filter(|name| !taken.names.contains(&name.to_lowercase()));
        let Some(name) = name else {
            continue;
        };
        let text = &*file.content;
        let read = front(text).and_then(|(front, rest)| {
            SkillFile::read(&format!("---\nname: {name}\n{front}\n---\n{rest}")).ok()
        });
        let body = read.as_ref().map_or(text, |read| &read.body);
        let mut lines = body
            .split('\n')
            .map(|line| js::trim(line.trim_start_matches('#')));
        let said = read.as_ref().map(|read| read.description.as_str());
        let said = said.filter(|said| !said.is_empty());
        let said = said.or_else(|| lines.find(|line| !line.is_empty()));
        let description = js::prefix(said.unwrap_or(name), LONGEST_DESCRIPTION);
        let filled = skills_prompt::command(name, body);
        match write(name, description, filled.as_deref().unwrap_or(body), None) {
            Ok(content) => {
                taken.names.insert(name.to_lowercase());
                taken.skills.push(Skill {
                    name: name.to_owned(),
                    description: description.to_owned(),
                    content: content.into(),
                    files: Vec::new(),
                });
            }
            Err(error) => taken.skip(path, error.message),
        }
    }
}

pub fn collect(files: &Files, has_manifest: bool, skipped: &mut Vec<Skipped>) -> Vec<Skill> {
    let mut taken = Taken {
        names: HashSet::new(),
        skills: Vec::new(),
        skipped,
    };
    collect_skills(files, has_manifest, &mut taken);
    if has_manifest {
        collect_agents(files, &mut taken);
        collect_commands(files, &mut taken);
    }
    taken.skills
}
