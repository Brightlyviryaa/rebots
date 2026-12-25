//! What people search for in a Space. Mirrors `packages/core/src/primitives/search.ts`.

use std::collections::HashSet;

use crate::js::{is_space, json_text, length, prefix};

/// Units of text shown with a match, those of them before it, and how far a snippet moves on to
/// begin with a whole word.
const SNIPPET: usize = 120;
const BEFORE: usize = 40;
const WORD: usize = 15;

/// Takes the characters `LIKE` gives a meaning as they are.
pub fn escape_wildcards(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// The same for text as JSON writes it.
pub fn escape_json_wildcards(text: &str) -> String {
    let written = json_text(&text);
    let inner = written
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'));
    escape_wildcards(inner.unwrap_or_default())
}

/// Text to look for, whatever its case.
pub struct Wanted(String);

impl Wanted {
    pub fn new(query: &str) -> Self {
        Self(crate::js::trim(query).to_lowercase())
    }

    pub fn is_in(&self, text: &str) -> bool {
        !self.0.is_empty() && text.to_lowercase().contains(&self.0)
    }

    /// Where the text begins, in units of UTF-16.
    fn place(&self, text: &str) -> Option<usize> {
        let lower = text.to_lowercase();
        let at = lower.find(&self.0).filter(|_| !self.0.is_empty())?;
        let at = length(lower.get(..at)?);
        if length(&lower) == length(text) {
            return Some(at);
        }
        // A letter can become longer in lower case.
        let (mut passed, mut place) = (0, 0);
        for character in text.chars() {
            passed += character.to_lowercase().map(char::len_utf16).sum::<usize>();
            if passed > at {
                break;
            }
            place += character.len_utf16();
        }
        Some(place)
    }

    /// The part of the text around the match, or its beginning without one.
    pub fn snippet(&self, text: &str) -> String {
        let Some(place) = self.place(text) else {
            return prefix(text, SNIPPET).to_owned();
        };
        let before = prefix(text, place.saturating_sub(BEFORE));
        let mut start = before.len();
        let after = text.get(start..).unwrap_or_default();
        let whole = before.is_empty() || before.ends_with(is_space) || after.starts_with(is_space);
        if !whole {
            let near = WORD.min(place.saturating_sub(length(before)));
            let near = prefix(after, near);
            if let Some((space, found)) = near.char_indices().find(|(_, found)| is_space(*found)) {
                start += space + found.len_utf8();
            }
        }
        let rest = text.get(start..).unwrap_or_default();
        let shown = prefix(rest, SNIPPET);
        let opened = if start > 0 { "…" } else { "" };
        let ended = if shown.len() < rest.len() { "…" } else { "" };
        format!("{opened}{shown}{ended}")
    }
}

/// Typographic and CJK punctuation, quotes and brackets never belong to a bare link. Ideographs,
/// kana and hangul do.
fn ends_link(character: char) -> bool {
    is_space(character)
        || ('〈'..='】').contains(&character)
        || "<>\"'`、。（）！，：；？‘“”«»".contains(character)
}

/// The length of `http://` or `https://` where more of a link follows it.
fn opening(text: &str) -> Option<usize> {
    let scheme = |scheme: &str| {
        let start = text.get(..scheme.len())?;
        start.eq_ignore_ascii_case(scheme).then_some(scheme.len())
    };
    let length = scheme("http://").or_else(|| scheme("https://"))?;
    let next = text.get(length..)?.chars().next()?;
    (next != ']' && !ends_link(next)).then_some(length)
}

/// Where the next link at or after `from` begins, and how long its opening is.
fn next_link(text: &str, from: usize) -> Option<(usize, usize)> {
    let rest = text.get(from..)?;
    let starts = rest
        .char_indices()
        .filter(|(_, one)| matches!(one, 'h' | 'H'));
    let mut found = starts.filter_map(|(at, _)| Some((from + at, opening(rest.get(at..)?)?)));
    found.next()
}

/// Where the link ends: before a bracket that closes one opened outside of it.
fn link_end(link: &str) -> usize {
    let (mut round, mut square) = (0_usize, 0_usize);
    for (at, character) in link.char_indices() {
        match character {
            '(' => round += 1,
            '[' => square += 1,
            ')' | ']' => {
                let open = if character == ')' {
                    &mut round
                } else {
                    &mut square
                };
                match open.checked_sub(1) {
                    Some(left) => *open = left,
                    None => return at,
                }
            }
            _ => {}
        }
    }
    link.len()
}

/// The link without the punctuation, quote or bold marks around it.
fn bare<'a>(text: &str, start: usize, link: &'a str) -> Option<&'a str> {
    let mut url = link.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let before = text.get(..start).unwrap_or_default();
    if before.ends_with('‘') {
        url = url.strip_suffix('’').unwrap_or(url);
    }
    let bold = url.strip_suffix("**").zip(before.strip_suffix("**"));
    if let Some((inner, before)) = bold {
        let code = || {
            let after = text.get(start + link.len()..).unwrap_or_default();
            before.ends_with('`') && after.starts_with('`')
        };
        if !before.ends_with(['*', '\\']) && !inner.ends_with('\\') && !code() {
            url = inner;
        }
    }
    let empty = url.eq_ignore_ascii_case("http://") || url.eq_ignore_ascii_case("https://");
    (!empty).then_some(url)
}

/// The links written in a text, each once.
pub fn links(text: &str) -> Vec<&str> {
    let (mut found, mut known) = (Vec::new(), HashSet::new());
    let (mut from, mut limit) = (0, 0);
    while let Some((start, opening)) = next_link(text, from) {
        // Several links can run into each other, up to the same end.
        if start >= limit {
            let after = text.get(start + opening..).unwrap_or_default();
            limit = start + opening + after.find(ends_link).unwrap_or(after.len());
        }
        let link = text.get(start..limit).unwrap_or_default();
        let link = link.get(..link_end(link)).unwrap_or_default();
        found.extend(bare(text, start, link).filter(|url| known.insert(*url)));
        from = start + link.len();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_come_without_what_wraps_them() {
        for (text, found) in [
            ("(https://a.example/b_(c)). Next", "https://a.example/b_(c)"),
            ("**https://a.example/b**, and", "https://a.example/b"),
            ("‘https://a.example/O’Connor’", "https://a.example/O’Connor"),
            ("「HTTPS://a.example/日本」", "HTTPS://a.example/日本"),
        ] {
            assert_eq!(links(text), [found], "{text}");
        }
        assert_eq!(links("https:// and http://…").len(), 1);
        assert_eq!(links("[http://a.example](http://b.example)").len(), 2);
    }

    #[test]
    fn a_snippet_is_around_the_match_and_cuts_no_character() {
        let long = "İ".repeat(80);
        let text = format!("{long} The Lantern {}", "😀".repeat(80));
        let snippet = Wanted::new(" lantern ").snippet(&text);
        assert!(snippet.starts_with("…İ") && snippet.ends_with("😀…"));
        assert!(snippet.contains(" The Lantern "));
        assert_eq!(Wanted::new("absent").snippet("short"), "short");
    }
}
