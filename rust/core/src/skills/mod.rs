//! Skills: how-to recipes in `SKILL.md` files. Mirrors `packages/core/src/skills/agent-skill.ts`.

mod file;
mod forced_prompt;
mod mentions;
mod playbook;
mod playbook_prompt;

pub use file::{SkillFile, front, write};
pub use forced_prompt::forced;
pub use mentions::{Skill, expand, forced_name, mentioned, named, rename, rename_routine};
pub use playbook::{Playbook, invokes};
pub use playbook_prompt::run as run_prompt;

use crate::js;

/// How two names of skills are compared.
pub fn key(name: &str) -> String {
    js::trim(name).to_lowercase()
}

/// The first of the skills with this name.
pub fn find<'a, T>(skills: &'a [T], name: &str, name_of: impl Fn(&T) -> &str) -> Option<&'a T> {
    let wanted = key(name);
    if wanted.is_empty() {
        return None;
    }
    skills.iter().find(|skill| key(name_of(skill)) == wanted)
}
