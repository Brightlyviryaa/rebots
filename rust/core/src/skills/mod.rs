//! Skills: how-to recipes in `SKILL.md` files. Mirrors `packages/core/src/skills/agent-skill.ts`.

mod file;
mod forced_prompt;
mod mentions;

pub use file::{SkillFile, write};
pub use forced_prompt::forced;
pub use mentions::{Skill, expand, mentioned, rename};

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
