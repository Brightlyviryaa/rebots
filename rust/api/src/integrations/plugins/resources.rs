//! Which files beside a skill its text needs. Mirrors `referencedSkillResources` in
//! `packages/adapters/src/integrations/plugin-skill-resources.ts`.

use std::collections::HashSet;

use percent_encoding::utf8_percent_encode;
use rakazo_core::js::{ADDRESS, is_space, trim};
use rakazo_core::patterns::Pattern;

use super::paths::is_resource;

macro_rules! mentioned {
    ($folder:literal) => {
        (
            $folder,
            Pattern::new(
                concat!(
                    r"(?:^|[^\w./-])(?:\./|\{baseDir\}/)?",
                    $folder,
                    r"/(?=$|[^\w./-]|\.(?:$|\s))"
                ),
                "",
            ),
        )
    };
}

/// A folder that is named as a whole.
static FOLDERS: [(&str, Pattern); 4] = [
    mentioned!("assets"),
    mentioned!("references"),
    mentioned!("scripts"),
    mentioned!("templates"),
];

fn quotes(one: char) -> bool {
    matches!(one, '`' | '"' | '<' | '>')
}

fn round(one: char) -> bool {
    matches!(one, '(' | ')')
}

fn brackets(one: char) -> bool {
    matches!(one, '[' | ']' | '{' | '}') || round(one)
}

/// How a word can name a file: with what follows a `#`, without it, and without the sentence's end.
fn forms(word: &str) -> [&str; 3] {
    let word = trim(word);
    let word = word.strip_prefix("./").unwrap_or(word);
    let page = word.split('#').next().unwrap_or_default();
    let end = |one: char| matches!(one, '.' | ',' | ';' | ':' | '!' | '?');
    [word, page, page.trim_end_matches(end)]
}

/// Those of `siblings` that the text names, or whose folder it names.
pub fn referenced<'a>(body: &str, siblings: &[&'a str]) -> Vec<&'a str> {
    if siblings.is_empty() {
        return Vec::new();
    }
    let folders = FOLDERS.iter().filter(|(_, named)| named.is_in(body));
    let folders: Vec<&str> = folders.map(|(folder, _)| *folder).collect();
    let body = body.replace("{baseDir}/", "./");
    let mut words: HashSet<&str> = HashSet::new();
    let word_ends = |one: char| is_space(one) || quotes(one) || one == '\'';
    let all = body
        .split(|one| word_ends(one) || brackets(one))
        .chain(body.split(word_ends))
        .chain(body.split(|one| quotes(one) || round(one)))
        .chain(body.split(quotes));
    for word in all {
        words.extend(forms(word));
    }
    let is_named = |path: &&str| {
        let written = utf8_percent_encode(path, ADDRESS).to_string();
        words.contains(path) || words.contains(written.as_str())
    };
    let named: HashSet<&str> = siblings.iter().copied().filter(is_named).collect();
    let runs_scripts = named.iter().any(|path| path.starts_with("scripts/"));
    let is_needed = |path: &&str| {
        let first = path.split('/').next().unwrap_or_default();
        named.contains(path)
            || folders.contains(&first)
            || (runs_scripts && first == "scripts" && is_resource(path))
    };
    siblings.iter().copied().filter(is_needed).collect()
}
