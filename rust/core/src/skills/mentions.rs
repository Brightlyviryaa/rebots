//! Skills that a prompt names: `/Name` or `Use skill: Name` at its start, and `@Name` anywhere.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::forced_prompt::MEETING;
use super::{find, forced, key};
use crate::js;

/// What a prompt takes from a skill.
#[derive(Clone, Copy, Debug)]
pub struct Skill<'a> {
    pub name: &'a str,
    pub content: &'a str,
}

fn is_before(letter: char) -> bool {
    js::is_space(letter) || "(,，。、；：！？（【「『《".contains(letter)
}

fn is_after(letter: char) -> bool {
    js::is_space(letter) || ",.)，。、；：！？）】」』》]".contains(letter)
}

fn is_blank(letter: char) -> bool {
    matches!(letter, ' ' | '\t')
}

/// A letter as patterns of JavaScript compare it when they ignore case.
fn folded(letter: char) -> char {
    let mut upper = letter.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(upper), None)
            if letter.len_utf16() == 1
                && upper.len_utf16() == 1
                && (letter.is_ascii() || !upper.is_ascii()) =>
        {
            upper
        }
        _ => letter,
    }
}

/// How long `name` is at the start of `text`, when it stands there as a word.
fn starts_with(text: &str, name: &str) -> Option<usize> {
    let mut letters = text.chars();
    let is_there = name
        .chars()
        .all(|one| letters.next().map(folded) == Some(folded(one)));
    let rest = letters.as_str();
    (is_there && rest.chars().next().is_none_or(is_after)).then(|| text.len() - rest.len())
}

/// Names without blanks around them, the longest first, so that it wins over one it starts with.
fn longest_first<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let names = names.into_iter().map(js::trim);
    let mut names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
    names.sort_by_key(|name| std::cmp::Reverse(js::length(name)));
    names
}

/// Every place where `@` and one of these names stand: which name, and where, without the `@`.
fn places(prompt: &str, names: &[&str]) -> impl Iterator<Item = (usize, Range<usize>)> {
    let mut from = 0;
    prompt.match_indices('@').filter_map(move |(at, _)| {
        let before = prompt.get(from..at)?.chars().next_back();
        let is_free = match before {
            Some(before) => is_before(before),
            None => at == 0,
        };
        if !is_free {
            return None;
        }
        let start = at + 1;
        let rest = prompt.get(start..)?;
        let mut names = names.iter().enumerate();
        let (name, length) =
            names.find_map(|(index, name)| Some((index, starts_with(rest, name)?)))?;
        from = start + length;
        Some((name, start..from))
    })
}

/// The names of every skill a prompt mentions, in its order and as often as it does.
pub fn mentioned<'a>(prompt: &'a str, names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let names = longest_first(names);
    let places = places(prompt, &names);
    places.filter_map(|(_, place)| prompt.get(place)).collect()
}

/// The names of these that a prompt mentions, however it writes them.
pub fn named<'a>(prompt: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let names = longest_first(names);
    let places = places(prompt, &names);
    places
        .filter_map(|(name, _)| names.get(name).copied())
        .collect()
}

/// Points the mentions of skills at their new names. A name that is given with itself is only
/// looked for, so that it wins over a shorter one.
pub fn rename(prompt: &str, renames: &[(String, String)]) -> String {
    let names = longest_first(renames.iter().map(|(from, _)| from.as_str()));
    let renamed: HashMap<_, _> = renames
        .iter()
        .map(|(from, to)| (key(from), (from != to).then_some(to.as_str())))
        .collect();
    let mut written = String::with_capacity(prompt.len());
    let mut start = 0;
    for (_, place) in places(prompt, &names) {
        let name = prompt.get(place.clone()).unwrap_or_default();
        if let Some(Some(to)) = renamed.get(&name.to_lowercase())
            && !to.is_empty()
        {
            written.push_str(prompt.get(start..place.start).unwrap_or_default());
            written.push_str(to);
            start = place.end;
        }
    }
    written.push_str(prompt.get(start..).unwrap_or_default());
    written
}

/// The same for the prompt of a routine, which may also start with the skill it runs.
pub fn rename_routine(prompt: &str, renames: &[(String, String)]) -> String {
    let mut renamed = rename(prompt, renames);
    let Some((place, _)) = at_start(&renamed) else {
        return renamed;
    };
    let name = key(renamed.get(place.clone()).unwrap_or_default());
    // Of two that are called the same, the later one counts.
    let to = renames.iter().rev().find(|(from, _)| key(from) == name);
    if let Some((_, to)) = to.filter(|(from, to)| from != to && !to.is_empty()) {
        renamed.replace_range(place, to);
    }
    renamed
}

/// The skill a prompt starts with and so is made to run.
pub fn forced_name(prompt: &str) -> Option<&str> {
    prompt.get(at_start(prompt)?.0)
}

fn without_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let (start, rest) = text.split_at_checked(word.len())?;
    start.eq_ignore_ascii_case(word).then_some(rest)
}

/// Where the name of the skill stands that a prompt starts with, and the rest of the prompt.
fn at_start(prompt: &str) -> Option<(Range<usize>, &str)> {
    let text = prompt.trim_start_matches(js::is_space);
    let named = match text.strip_prefix('/') {
        Some(named) => named,
        None => {
            let rest = without_word(text, "use")?;
            let next = rest.trim_start_matches(js::is_space);
            let is_apart = next.len() < rest.len();
            let named = is_apart.then(|| without_word(next, "skill:")).flatten()?;
            named.trim_start_matches(js::is_space)
        }
    };
    let line = named.split('\n').next().unwrap_or_default();
    let name = js::trim(js::trim(line).trim_start_matches('/'));
    if name.is_empty() || js::length(name) > 80 || is_setting(name) {
        return None;
    }
    let rest = named.get(line.len()..).unwrap_or_default();
    // It ends its line, whatever blanks or slashes come before it.
    let end = prompt.len() - named.len() + js::trim_end(line).len();
    let place = end - name.len()..end;
    Some((place, rest.trim_start_matches(js::is_space)))
}

/// Whether this is an action of the chat's settings, which start with `/` as well.
fn is_setting(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let chat = name.strip_prefix("chat").is_some_and(|rest| {
        let settings = rest.trim_start_matches(js::is_space);
        settings.len() < rest.len() && settings.starts_with("settings")
    });
    chat || name.starts_with("settings:")
}

/// Whether the rest of a prompt starts with what the skill says already.
fn has_content(rest: &str, content: &str) -> bool {
    let content = js::trim(content);
    let after = js::trim(rest).strip_prefix(content);
    !content.is_empty()
        && after.is_some_and(|after| {
            after.is_empty() || after.starts_with('\n') || after.starts_with("\r\n")
        })
}

/// Puts what skills say in place of their names in a routine's prompt.
pub fn expand(prompt: &str, skills: &[Skill<'_>]) -> String {
    if prompt.contains(MEETING) {
        return prompt.into();
    }
    if let Some((place, rest)) = at_start(prompt)
        && let Some(name) = prompt.get(place)
        && let Some(skill) = find(skills, name, |skill| skill.name)
    {
        if has_content(rest, skill.content) {
            return prompt.trim_start_matches(js::is_space).into();
        }
        return forced(skill.name, skill.content, rest);
    }
    let names = longest_first(skills.iter().map(|skill| skill.name));
    let found: HashSet<_> = places(prompt, &names).map(|(name, _)| name).collect();
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    let mut remaining = prompt.to_owned();
    for (index, name) in names.iter().enumerate() {
        if found.contains(&index)
            && seen.insert(name.to_lowercase())
            && let Some(skill) = find(skills, name, |skill| skill.name)
        {
            parts.push(forced(skill.name, skill.content, ""));
            remaining = without(&remaining, name);
        }
    }
    if parts.is_empty() {
        return remaining;
    }
    parts.push(remaining);
    parts.retain(|part| !js::trim(part).is_empty());
    parts.join("\n\n")
}

/// The prompt without the mentions of a skill, and without the blanks they leave behind.
fn without(prompt: &str, name: &str) -> String {
    let is_break = |letter: char| matches!(letter, '\r' | '\n');
    let names = [name];
    let mut places = places(prompt, &names).map(|(_, place)| place).peekable();
    let mut written = String::with_capacity(prompt.len());
    let mut start = 0;
    while let Some(place) = places.next() {
        let mut end = place.end;
        // Repeats next to each other go together.
        while let Some(next) = places.next_if(|next| {
            let between = prompt.get(end..next.start - 1);
            between.is_some_and(|between| between.chars().all(is_blank))
        }) {
            end = next.end;
        }
        let before = prompt.get(start..place.start - 1).unwrap_or_default();
        let rest = prompt.get(end..).unwrap_or_default();
        let kept = before.trim_end_matches(is_blank);
        let after = rest.trim_start_matches(is_blank);
        let blanks_before = before.get(kept.len()..).unwrap_or_default();
        let blanks_after = rest.get(..rest.len() - after.len()).unwrap_or_default();
        written.push_str(kept);
        if after.starts_with(|first: char| !is_break(first)) {
            let follows_text = kept.ends_with(|last: char| !is_break(last));
            // At the start of a line, the blanks before the mention are its indentation.
            written.push_str(match (follows_text, blanks_before, blanks_after) {
                (false, before, _) | (true, before, "") => before,
                (true, "", after) => after,
                (true, _, _) => " ",
            });
        }
        start = prompt.len() - after.len();
    }
    written.push_str(prompt.get(start..).unwrap_or_default());
    written
}
