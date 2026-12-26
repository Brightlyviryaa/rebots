//! The skills that Rakazo recommends, some of which come with the server. Mirrors
//! `packages/adapters/src/tools/curated-skills.prompt.ts` and `CURATED_SKILL_PACKS` in
//! `packages/core/src/integrations/plugin-catalog.ts`; `packages/adapters/src/
//! rust-adapter-fixtures.test.ts` writes them down.

use std::sync::LazyLock;

use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde::Deserialize;

use super::catalog::Entry;
use super::github::{File, is_commit, sha1};
use super::paths::SKILL;
use super::source::Source;

#[derive(Deserialize)]
pub struct Pack {
    pub entry: Entry,
    /// The skill itself, where it comes with the server.
    content: Option<String>,
}

pub static PACKS: LazyLock<Vec<Pack>> = LazyLock::new(|| {
    let packs = include_str!("../../../generated/skill-packs.json");
    serde_json::from_str(packs).unwrap_or_default()
});

const OWN: &str = "rakazo://skills/";

/// A plugin that comes with the server.
pub struct Bundled {
    pub files: Vec<File>,
    pub commit: String,
    pub name: &'static str,
    pub source: Source,
}

/// The pack at `rakazo://skills/<name>[@<commit>]`, or nothing for another address.
pub fn bundled(address: &str) -> Result<Option<Bundled>, Failure> {
    let Some(named) = js::trim(address).strip_prefix(OWN) else {
        return Ok(None);
    };
    let (name, pin) = match named.split_once('@') {
        Some((name, pin)) => (name, Some(pin)),
        None => (named, None),
    };
    let is_plain = |one: u8| matches!(one, b'a'..=b'z' | b'0'..=b'9' | b'-');
    let is_name = !name.is_empty() && name.bytes().all(is_plain);
    if !is_name || !pin.is_none_or(is_commit) {
        return Ok(None);
    }
    let mut own = PACKS.iter().filter_map(|pack| {
        let slug = pack.entry.installed_source.strip_prefix(OWN)?;
        Some((slug, &pack.entry, pack.content.as_deref()?))
    });
    let Some((_, entry, content)) = own.find(|(slug, ..)| *slug == name) else {
        return Err(Failure::new(format!(
            "Unknown bundled skill pack \"{name}\""
        )));
    };
    let commit = sha1(&[content]);
    let source = Source {
        git: entry.installed_source.clone(),
        reference: pin.map(str::to_owned),
        folder: None,
    };
    super::github::check_pin(&source, &commit)?;
    let file = File {
        path: SKILL.into(),
        content: content.into(),
        blob: None,
    };
    Ok(Some(Bundled {
        files: vec![file],
        commit,
        name: &entry.display_name,
        source,
    }))
}
