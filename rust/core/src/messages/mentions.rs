//! Who a message in a group is for. Mirrors `packages/core/src/chat-groups`.

use std::collections::HashSet;
use std::ops::Range;

use crate::js::{is_space, length, trim};
use crate::patterns::Pattern;

/// Somebody who can be named with an `@`.
pub struct Named<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

/// Who gets a message.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recipients {
    pub bots: Vec<String>,
    /// The people it names, where it names anybody.
    pub people: Option<Vec<String>>,
    /// Whether every bot got it because it names nobody. They may then stay silent.
    pub names_nobody: bool,
}

/// A person or a bot that was picked while writing.
pub struct Chosen<'a> {
    pub bots: &'a [String],
    pub people: &'a [String],
}

/// Whether text runs straight on from a name in the character's script.
fn is_cjk(character: char) -> bool {
    static CJK: Pattern = Pattern::new(
        r"[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\u30fc\uff70]",
        "u",
    );
    !character.is_ascii() && CJK.is_in(character.encode_utf8(&mut [0; 4]))
}

fn is_letter(character: char) -> bool {
    static LETTER: Pattern = Pattern::new(r"[\p{L}\p{N}_-]", "u");
    match character.is_ascii() {
        true => character.is_ascii_alphanumeric() || matches!(character, '_' | '-'),
        false => LETTER.is_in(character.encode_utf8(&mut [0; 4])),
    }
}

/// Whether the character joins a name to what is written around it. Ignoring case makes a letter
/// of one mark.
fn is_word(character: char) -> bool {
    is_letter(character) || character == '\u{345}'
}

fn joins(character: char) -> bool {
    is_word(character) && !is_cjk(character)
}

/// The character as it is compared where case is ignored.
fn folded(character: char) -> char {
    let single = |mut all: Box<dyn Iterator<Item = char>>| {
        let first = all.next()?;
        all.next().is_none().then_some(first)
    };
    if character.is_ascii() {
        return character.to_ascii_lowercase();
    }
    // Its capital is that of an i, which it is not the same as.
    if character == 'ı' {
        return character;
    }
    let upper = single(Box::new(character.to_uppercase())).unwrap_or(character);
    single(Box::new(upper.to_lowercase())).unwrap_or(upper)
}

/// What follows `name` where `text` starts with it.
fn after<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = text.chars();
    let mut same = name.chars().map(folded);
    let is_there = same.all(|wanted| rest.next().map(folded) == Some(wanted));
    is_there.then_some(rest.as_str())
}

fn is_same(one: &str, two: &str) -> bool {
    one.chars().map(folded).eq(two.chars().map(folded))
}

/// The text of a name, and where it stands with its `@`.
struct Span<'a> {
    at: Range<usize>,
    name: &'a str,
}

/// Where text names one of the names. Each mention takes its longest one. `words` for everyone may
/// run straight into text that a name in the same script does not.
fn spans<'a>(text: &'a str, words: &[&str], names: &[&str]) -> Vec<Span<'a>> {
    let mut seen = HashSet::new();
    let all = words.iter().chain(names).map(|name| trim(name));
    let mut all: Vec<_> = all
        .filter(|name| !name.is_empty() && seen.insert(*name))
        .map(|name| {
            let lower = name.to_lowercase();
            let is_free = words.iter().any(|word| *word == lower);
            (
                name,
                !is_free && name.chars().next_back().is_some_and(is_cjk),
            )
        })
        .collect();
    all.sort_by_key(|(name, _)| std::cmp::Reverse(length(name)));
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|rest| rest.find('@')) {
        let start = from + at;
        from = start + 1;
        let before = text.get(..start).and_then(|text| text.chars().next_back());
        if before.is_some_and(joins) {
            continue;
        }
        let rest = text.get(from..).unwrap_or_default();
        let named = all.iter().find_map(|(name, stops)| {
            let after = after(rest, name)?;
            let runs_on = match (after.chars().next(), stops) {
                (Some(next), true) => is_word(next),
                (Some(next), false) => joins(next),
                (None, _) => false,
            };
            (!runs_on).then(|| rest.len() - after.len())
        });
        if let Some(long) = named {
            let at = start..from + long;
            let name = rest.get(..long).unwrap_or_default();
            from = at.end;
            found.push(Span { at, name });
        }
    }
    found
}

/// The words that name every member, unless a member has one as a name.
fn everyone(names: &[&str]) -> Vec<&'static str> {
    let taken: HashSet<String> = names.iter().map(|name| trim(name).to_lowercase()).collect();
    let others = ["all", "所有人"].into_iter();
    let free = others.filter(|word| !taken.contains(*word));
    std::iter::once("everyone").chain(free).collect()
}

/// The end of the first run of exactly this many backticks.
fn closing(line: &str, ticks: usize) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = line.get(from..).and_then(|rest| rest.find('`')) {
        let run = line.get(from + at..).unwrap_or_default();
        let long = run.len() - run.trim_start_matches('`').len();
        from += at + long;
        if long == ticks {
            return Some(from);
        }
    }
    None
}

/// The text after up to three blanks.
fn unindented(line: &str) -> &str {
    let blanks = line.bytes().take(3);
    let blanks = blanks.take_while(|byte| matches!(byte, b' ' | b'\t'));
    line.get(blanks.count()..).unwrap_or_default()
}

/// The rest of a line that is indented as code is.
fn indented(line: &str) -> Option<&str> {
    line.strip_prefix("    ").or(line.strip_prefix('\t'))
}

fn is_list_item(line: &str) -> bool {
    let line = line.trim_start_matches([' ', '\t']);
    let digits = line.trim_start_matches(|digit: char| digit.is_ascii_digit());
    let after = match digits.len() == line.len() {
        true => line.strip_prefix(['-', '*', '+']),
        false => digits.strip_prefix(['.', ')']),
    };
    after.is_some_and(|after| after.starts_with(is_space))
}

/// Without the first line, at whose end one of these starts.
fn past_line(text: &str) -> &str {
    let end = text.find(['\n', '\r', '\u{2028}', '\u{2029}']);
    end.and_then(|end| text.get(end..)).unwrap_or_default()
}

/// Finds the end of code. What once found none on is not looked for again.
struct Code {
    /// Whether a fence can still close further on, and the backticks that close on this line.
    fences: bool,
    closes: [bool; 2],
}

impl Code {
    fn fenced(rest: &str, fence: &str) -> Option<usize> {
        let mut from = fence.len();
        loop {
            let Some(at) = rest.get(from..)?.find('\n') else {
                return Some(rest.len());
            };
            from += at + 1;
            let line = unindented(rest.get(from..)?);
            if line.starts_with(fence) {
                return Some(rest.len() - line.len() + fence.len());
            }
        }
    }

    fn ticked(&mut self, before: &str, rest: &str) -> Option<usize> {
        if self.fences && rest.starts_with("```") {
            match rest.get(3..)?.find("```") {
                Some(at) => return Some(at + 6),
                None => self.fences = false,
            }
        }
        let after = rest.trim_start_matches('`');
        let ticks = rest.len() - after.len();
        // More of them would have closed as a fence.
        let closes = self.closes.get_mut(ticks - 1)?;
        if !*closes || before.ends_with('`') {
            return None;
        }
        let line = after.split('\n').next().unwrap_or_default();
        let end = closing(line, ticks);
        *closes = end.is_some();
        end.map(|end| ticks + end)
    }

    fn block(before: &str, rest: &str) -> Option<usize> {
        let start = match rest.strip_prefix('\n') {
            Some(line) => line
                .trim_start_matches([' ', '\t'])
                .strip_prefix('\n')
                .and_then(indented),
            None => None,
        };
        let start = start.or_else(|| indented(rest).filter(|_| before.is_empty()))?;
        if is_list_item(start) {
            return None;
        }
        let mut end = past_line(start);
        while let Some(line) = end.strip_prefix('\n').and_then(indented) {
            end = past_line(line);
        }
        Some(rest.len() - end.len())
    }
}

/// Whether a line starts here, after up to three blanks.
fn starts_line(before: &str) -> bool {
    let blanks = before.bytes().rev().take(3);
    let blanks = blanks
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    let before = before.get(..before.len() - blanks).unwrap_or_default();
    before.is_empty() || before.ends_with('\n')
}

/// The code in a text. A pattern for it would look for each end again from every start.
fn code(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut code = Code {
        fences: true,
        closes: [true; 2],
    };
    let (mut from, mut next) = (0, Some(0));
    while let Some(at) = next {
        from += at;
        let (before, rest) = text.split_at(from);
        let mut fences = ["```", "~~~"].into_iter();
        let fence = fences.find(|fence| rest.starts_with(fence));
        let end = match fence.filter(|_| starts_line(before)) {
            Some(fence) => Code::fenced(rest, fence),
            None if rest.starts_with('`') => code.ticked(before, rest),
            None => Code::block(before, rest),
        };
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let passed = rest.get(..end.unwrap_or(first)).unwrap_or_default();
        if passed.contains('\n') {
            code.closes = [true; 2];
        }
        if end.is_some() {
            found.push(from..from + passed.len());
        }
        from += passed.len();
        let rest = text.get(from..).unwrap_or_default();
        next = rest.find(['`', '~', '\n']);
    }
    found
}

/// The code and links of a text, in order and without overlaps.
fn quoted(text: &str) -> Vec<Range<usize>> {
    static LINK: Pattern = Pattern::new(
        r#"(?:\bhttps?:\/\/|\bwww\.|(?<![\w.-])(?=([a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,}))\1\/)[^\s\u3000-\u303f\uff00-\uff65)\]>"']*"#,
        "iu",
    );
    static LABELED: Pattern = Pattern::new(r"(?<!\\)\[(?:\\.|[^\\[\]\n])*\]\([^\s()]+\)", "");
    let mut found = code(text);
    found.extend(LINK.ranges(text));
    found.extend(LABELED.ranges(text));
    found.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in found {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// The names a message mentions, as it writes them. Words for everyone but "everyone" are in
/// ordinary text as well, so they do not count in code, links, addresses and package names.
fn mentions<'a>(text: &'a str, names: &[&str]) -> Vec<&'a str> {
    let words = everyone(names);
    let mut ranges = None;
    let mut found = spans(text, &words, names);
    found.retain(|span| {
        let word = span.name.to_lowercase();
        if word == "everyone" || !words.contains(&word.as_str()) {
            return true;
        }
        let before = text.get(..span.at.start).unwrap_or_default();
        if before.ends_with(['/', '\\', '.', '@', '+']) {
            return false;
        }
        let mut after = text.get(span.at.end..).unwrap_or_default().chars();
        if matches!(after.next(), Some('.' | '/' | '\\')) && after.next().is_some_and(is_letter) {
            return false;
        }
        let ranges = ranges.get_or_insert_with(|| quoted(text));
        let next = ranges.partition_point(|range| range.end <= span.at.start);
        let inside = ranges.get(next);
        !inside.is_some_and(|range| range.contains(&span.at.start))
    });
    found.into_iter().map(|span| span.name).collect()
}

/// Who a message is for: whoever it names, else the bot it answers, else every bot.
pub fn recipients(
    text: &str,
    members: &[Named<'_>],
    people: &[Named<'_>],
    chosen: &Chosen<'_>,
    replied: Option<&str>,
) -> Recipients {
    let everybody: Vec<_> = members.iter().chain(people).collect();
    let mut targets: Vec<usize> = Vec::new();
    let mut picked: Vec<&str> = Vec::new();
    let parts = [
        (0, members, chosen.bots),
        (members.len(), people, chosen.people),
    ];
    for (first, roster, ids) in parts {
        for id in ids {
            let place = roster.iter().rposition(|known| known.id == *id);
            let Some((place, known)) = place.and_then(|at| Some((first + at, roster.get(at)?)))
            else {
                continue;
            };
            picked.push(known.name);
            if !targets.contains(&place) {
                targets.push(place);
            }
        }
    }
    let names: Vec<_> = everybody.iter().map(|known| known.name).collect();
    let mentions = mentions(text, &names);
    let is_mentioned = |name: &str| mentions.iter().any(|mention| is_same(mention, trim(name)));
    let all = everyone(&names).into_iter().any(is_mentioned);
    for (place, known) in everybody.iter().enumerate() {
        // The person that was picked under this name is the one it means.
        let of_picked = || {
            let mut picked = picked.iter();
            picked.any(|name| is_same(trim(name), trim(known.name)))
        };
        if (all || is_mentioned(known.name) && !of_picked()) && !targets.contains(&place) {
            targets.push(place);
        }
    }
    let ids = |places: Vec<usize>| {
        let known = places.into_iter().filter_map(|place| everybody.get(place));
        known.map(|known| known.id.to_owned()).collect()
    };
    if !targets.is_empty() {
        let (bots, people): (Vec<_>, Vec<_>) = targets
            .into_iter()
            .partition(|place| *place < members.len());
        return Recipients {
            bots: ids(bots),
            people: Some(ids(people)),
            names_nobody: false,
        };
    }
    let replied = replied.filter(|id| members.iter().any(|member| member.id == *id));
    Recipients {
        bots: match replied {
            Some(id) => vec![id.to_owned()],
            None => members.iter().map(|member| member.id.to_owned()).collect(),
        },
        people: None,
        names_nobody: replied.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reached(text: &str) -> Vec<String> {
        let members =
            [("1", "Ann"), ("2", "Ann Lee"), ("3", "王")].map(|(id, name)| Named { id, name });
        let chosen = Chosen {
            bots: &[],
            people: &[],
        };
        let reached = recipients(text, &members, &[], &chosen, Some("2"));
        assert!(!reached.names_nobody);
        reached.bots
    }

    #[test]
    fn a_mention_takes_its_longest_name() {
        assert_eq!(reached("@ann lee, please"), ["2"]);
        assert_eq!(reached("@Ann 你看下 @Ann你看下"), ["1"]);
        assert_eq!(reached("@王五"), ["2"]);
        assert_eq!(reached("see @all"), ["1", "2", "3"]);
        assert_eq!(reached("`see @all` x.com/@all a@ann"), ["2"]);
    }
}
