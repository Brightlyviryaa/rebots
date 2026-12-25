//! Hides credentials in what goes wrong with a model connection, before a client sees it. Mirrors
//! `packages/core/src/models/model-connection-error.ts`.
//!
//! Offsets are those of UTF-16 text, as every limit here is counted that way in TypeScript.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regress::{Match, Regex};

use crate::js::{is_space, json_text, length, trim};

const MARKER: &str = "•••";
/// A shorter credential cannot be hidden, as it would blank words and numbers that hold it.
const KNOWN: usize = 4;
/// One this long is hidden inside other text too, a shorter one only where it stands alone.
const ANYWHERE: usize = 8;
/// Shorter words after an unknown scheme are status codes and prose, not credentials.
const AFTER_SCHEME: usize = 8;
/// Longer than any credential object a provider repeats.
const NESTED: usize = 2_000;
const CLOSING: usize = 3;
const PREFIX: usize = 64;

/// What `encodeURIComponent` leaves as it is.
const PLAIN: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');
/// What form encoding does.
const FORM: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');

struct Patterns {
    /// Where the name of a credential starts, up to its value.
    name: Regex,
    /// The same, for text that starts one character before the name.
    here: Regex,
    /// Where any credential starts.
    start: Regex,
}

impl Patterns {
    fn new() -> Result<Self, regress::Error> {
        let word = "(?:api|access|auth|private|subscription)[ _-]?key|secret|token|password|passwd|authorization|credential";
        let quote = r#"(?:\\{0,3}["'`])?"#;
        // A name matches from its credential word on, and each repeat is bounded or runs once, so
        // that a search takes no longer than the text is long.
        let name = format!(
            r"(?:{word}|(?<=[?&])key(?==))[A-Za-z0-9_-]{{0,40}}(?:\[[A-Za-z0-9_-]{{0,20}}\])?{quote}([ \t][A-Za-z]+)?{quote}\s*[:=](?!\/\/)\s*"
        );
        let others = [
            r"\b(?:bearer|basic)([ \t]+)",
            r":\/\/(?=([^\s/?#@]*)@)",
            r"\b(sk-)(?=[A-Za-z0-9_-]{8})",
        ];
        Ok(Self {
            name: Regex::with_flags(&name, "i")?,
            here: Regex::with_flags(&format!(r"^[\s\S]{name}"), "i")?,
            start: Regex::with_flags(&format!("{name}|{}", others.join("|")), "i")?,
        })
    }
}

static PATTERNS: LazyLock<Result<Patterns, regress::Error>> = LazyLock::new(Patterns::new);

/// A secret, and where the search for the next one goes on.
struct Span {
    start: usize,
    end: usize,
    resume: usize,
}

impl Span {
    fn to(start: usize, end: usize) -> Self {
        let resume = end;
        Self { start, end, resume }
    }
}

fn is(unit: u16, letter: char) -> bool {
    u32::from(unit) == u32::from(letter)
}

fn ascii(unit: u16) -> Option<u8> {
    u8::try_from(unit).ok().filter(u8::is_ascii)
}

fn among(unit: u16, letters: &[u8]) -> bool {
    ascii(unit).is_some_and(|unit| letters.contains(&unit))
}

fn space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_space)
}

fn quote(unit: u16) -> bool {
    among(unit, b"\"'`")
}

fn gap(unit: u16) -> bool {
    among(unit, b" \t")
}

fn line_break(unit: u16) -> bool {
    among(unit, b"\r\n")
}

fn letter(unit: u16) -> bool {
    ascii(unit).is_some_and(|unit| unit.is_ascii_alphabetic())
}

fn closes(unit: u16) -> bool {
    among(unit, b".,;:)]}>\\")
}

/// An unquoted value ends at a quote, so that one inside a JSON string leaves the string closed.
fn in_value(unit: u16) -> bool {
    !space(unit) && !quote(unit)
}

fn in_query(unit: u16) -> bool {
    in_value(unit) && !among(unit, b"&#")
}

fn in_key(unit: u16) -> bool {
    ascii(unit).is_some_and(|unit| unit.is_ascii_alphanumeric() || b"_.~+/=*-".contains(&unit))
}

/// The mark counts, so that a parameter stays one once a key in its name is hidden.
fn in_prefix(unit: u16) -> bool {
    let named = |unit: u8| unit.is_ascii_alphanumeric() || matches!(unit, b'_' | b'.' | b'-');
    is(unit, '•') || ascii(unit).is_some_and(named)
}

fn is_word(word: &[u16]) -> bool {
    let of = |word: &[u16], fits: fn(&u8) -> bool| {
        word.iter()
            .all(|unit| ascii(*unit).is_some_and(|unit| fits(&unit)))
    };
    match word.split_first() {
        Some((first, rest)) => {
            letter(*first) && (of(rest, u8::is_ascii_lowercase) || of(word, u8::is_ascii_uppercase))
        }
        None => false,
    }
}

/// A plain word, with any punctuation or quote that closes the sentence around it.
fn is_prose(word: &[u16]) -> bool {
    let open = word
        .iter()
        .rposition(|unit| !closes(*unit) && !quote(*unit));
    is_word(open.and_then(|last| word.get(..=last)).unwrap_or_default())
}

struct Assigned {
    /// `?access_token=` and `&key=` end their value at the next parameter.
    query: bool,
    header: bool,
    /// Written as a field (`api_key=`, `"api_key": `), not as the wording of a sentence.
    field: bool,
    prose: bool,
}

struct Text<'a> {
    text: &'a [u16],
    /// The same as patterns read it.
    plain: &'a [u16],
    patterns: &'a Patterns,
    /// From where the next name was last looked for, and where it was, so that each stretch of
    /// text is searched once.
    names: (usize, Option<usize>),
}

fn find(pattern: &Regex, text: &[u16], at: usize) -> Option<Match> {
    pattern.find_from_ucs2(text, at).next()
}

impl<'a> Text<'a> {
    fn at(&self, index: usize) -> Option<u16> {
        self.text.get(index).copied()
    }

    fn part(&self, range: Range<usize>) -> &'a [u16] {
        self.text.get(range).unwrap_or_default()
    }

    /// Where a run of what fits ends, looking no further than `limit`.
    fn run(&self, from: usize, limit: usize, fits: impl Fn(u16) -> bool) -> usize {
        let mut end = from;
        while end < limit && self.at(end).is_some_and(&fits) {
            end += 1;
        }
        end
    }

    /// Where a stretch ends without the sentence's punctuation after it.
    fn without_closing(&self, at: usize, end: usize) -> usize {
        let least = at.max(end.saturating_sub(CLOSING));
        self.back(least, end, closes)
    }

    fn back(&self, least: usize, mut end: usize, fits: impl Fn(u16) -> bool) -> usize {
        while end > least && self.at(end - 1).is_some_and(&fits) {
            end -= 1;
        }
        end
    }

    /// An unfinished quote hides the rest of its line, as nothing marks where the secret stops.
    fn quoted(&self, at: usize, limit: usize) -> Option<Span> {
        let mark = self.run(at, self.text.len(), |unit| is(unit, '\\'));
        let depth = mark - at;
        let mark_unit = self.at(mark).filter(|unit| quote(*unit))?;
        let start = mark + 1;
        let mut slashes = 0;
        for index in start..limit {
            let Some(unit) = self.at(index) else {
                break;
            };
            if is(unit, '\\') {
                slashes += 1;
                continue;
            }
            if line_break(unit) {
                return Some(Span::to(start, index));
            }
            // A quote closes on the escaping that opened it, and each backslash inside the value
            // doubles that, so that a quote inside it never lands on the same count.
            if unit == mark_unit && slashes % (2 * (depth + 1)) == depth {
                return Some(Span {
                    start,
                    end: index - depth,
                    resume: index + 1,
                });
            }
            slashes = 0;
        }
        Some(Span::to(start, start.max(limit)))
    }

    /// Where the `?` or `&` is that makes the name at `name` a URL query parameter.
    fn query_mark(&self, name: usize, floor: usize) -> Option<usize> {
        let first = floor.max(name.saturating_sub(PREFIX));
        let mark = self.back(first, name, in_prefix).checked_sub(1)?;
        let is_mark = mark >= floor && self.at(mark).is_some_and(|unit| among(unit, b"?&"));
        is_mark.then_some(mark)
    }

    fn next_name(&mut self, at: usize) -> Option<usize> {
        let (from, found) = self.names;
        if at < from || found.is_some_and(|found| at > found) {
            let found = find(&self.patterns.name, self.plain, at).map(|found| found.start());
            self.names = (at, found);
        }
        self.names.1
    }

    /// Where the next credential's name starts, which no value before it runs past.
    fn next_limit(&mut self, at: usize) -> usize {
        match self.next_name(at) {
            Some(name) => self.query_mark(name, at).unwrap_or(name),
            None => self.text.len(),
        }
    }

    /// An unquoted value, to the next space or quote or to the name of the next credential.
    fn bare(&mut self, at: usize, fits: fn(u16) -> bool) -> Option<Span> {
        let limit = self.next_limit(at);
        let end = self.run(at, limit, fits);
        if self.part(at..end).iter().all(|unit| among(*unit, b"{[")) {
            return None;
        }
        let end = self.without_closing(at, end);
        (end > at).then(|| Span::to(at, end))
    }

    fn separator(&self, at: usize) -> Option<usize> {
        let whole = self.text.len();
        let mark = self.run(at, whole, space);
        let slash = |index| self.at(index).is_some_and(|unit| is(unit, '/'));
        self.at(mark).filter(|unit| among(*unit, b":="))?;
        if slash(mark + 1) && slash(mark + 2) {
            return None;
        }
        Some(self.run(mark + 1, whole, space))
    }

    /// The secret a value holds, quoted or not. Where the wording reads as a sentence, a plain
    /// word is left alone.
    fn value(&mut self, at: usize, fits: fn(u16) -> bool, mut prose: bool) -> Option<Span> {
        let mut value = at;
        while let Some(quoted) = self.quoted(value, self.text.len()) {
            let Some(after) = self.separator(quoted.resume) else {
                return Some(quoted);
            };
            // A quoted string before a separator is the name of the value after it. When that is a
            // credential's own, it is read in turn, by the rules for its name.
            if self
                .next_name(value)
                .is_some_and(|name| name < quoted.resume)
            {
                return None;
            }
            value = after;
            let spaces = self.back(quoted.resume, after, space);
            prose = spaces < after && self.at(spaces - 1).is_some_and(|unit| is(unit, ':'));
        }
        let bare = self.bare(value, fits);
        let bare = bare.filter(|bare| !(prose && is_prose(self.part(bare.start..bare.end))));
        bare.or_else(|| (value > at).then(|| Span::to(value, value)))
    }

    /// `Authorization: Basic …` carries its credential after the scheme.
    fn after_scheme(&mut self, at: usize) -> Option<Span> {
        let word = self.run(at, at + 10, letter);
        let after = self.run(word, self.text.len(), gap);
        if word < at + 2 || after == word {
            return None;
        }
        let credential = self.value(after, in_value, true)?;
        if credential.end - credential.start < AFTER_SCHEME {
            // After a scheme everyone knows, a short second word is still the credential, unless
            // it is a plain word (`Bearer token`).
            let scheme = String::from_utf16_lossy(self.part(at..word)).to_ascii_lowercase();
            let known = ["bearer", "basic", "digest", "negotiate", "token"];
            let given = self.part(credential.start..credential.end);
            if !known.contains(&scheme.as_str()) || is_prose(given) {
                return None;
            }
        }
        Some(Span {
            start: at,
            ..credential
        })
    }

    fn line_end(&self, from: usize, limit: usize) -> usize {
        self.run(from, limit, |unit| !line_break(unit))
    }

    /// The whole value of an `Authorization` header, whatever scheme it opens with, unless its
    /// first words are plain ones (`Authorization: Bearer token is missing`).
    fn header(&self, at: usize) -> Option<Span> {
        let whole = self.text.len();
        if let Some(quoted) = self.quoted(at, whole) {
            return Some(quoted);
        }
        let first = self.run(at, whole, in_value);
        let second = self.run(first, whole, gap);
        let after = self.run(second, whole, in_value);
        if first == at {
            return None;
        }
        // After a gap, a second word that is missing before the line ends is one that opens a
        // quote.
        let ends = self.line_end(after, after + 1) == after;
        let lone = after == second && (second == first || ends);
        let prose = |range| is_prose(self.part(range));
        if prose(at..first) && (lone || prose(second..after)) {
            return None;
        }
        let resume = self.line_end(after, whole);
        let end = self.back(at, resume, space);
        Some(Span {
            start: at,
            end: self.without_closing(at, end),
            resume,
        })
    }

    /// A credential that is an object or a list, to the bracket that closes it. One that does not
    /// close within reach is hidden to the next credential or the end of its line.
    fn nested(&mut self, at: usize) -> Option<Span> {
        self.at(at).filter(|unit| among(*unit, b"{["))?;
        let limit = self.next_limit(at);
        let reach = self.text.len().min(at + NESTED);
        let mut depth = 0_usize;
        let mut index = at;
        while index < reach {
            let Some(unit) = self.at(index) else {
                break;
            };
            if is(unit, '\\') || quote(unit) {
                index = match self.quoted(index, reach) {
                    Some(quoted) => quoted.resume,
                    None => self.run(index, self.text.len(), |unit| is(unit, '\\')),
                };
                continue;
            }
            index += 1;
            if among(unit, b"{[") {
                depth += 1;
            }
            if !among(unit, b"}]") {
                continue;
            }
            depth = depth.saturating_sub(1);
            if depth > 0 {
                continue;
            }
            // What follows the bracket unbroken is more of the same value.
            let end = self.bare(index, in_value).map_or(index, |bare| bare.end);
            return Some(Span::to(at, end));
        }
        let end = self.back(at, self.line_end(at, limit), space);
        // Only what opens the next credential's own field: nothing to hide here.
        let opens = |unit: &u16| space(*unit) || quote(*unit) || among(*unit, b"{[\\");
        (!self.part(at..end).iter().all(opens)).then(|| Span::to(at, end))
    }

    fn assigned(&mut self, at: usize, name: &Assigned) -> Option<Span> {
        if name.query {
            return self.value(at, in_query, name.prose);
        }
        if name.header {
            return self.header(at);
        }
        let nested = if name.field { self.nested(at) } else { None };
        nested
            .or_else(|| self.after_scheme(at))
            .or_else(|| self.value(at, in_value, name.prose))
    }

    /// How a name is written, by what was found from its first letter up to its value.
    fn name(&self, found: Range<usize>, has_word: bool) -> Assigned {
        let Range { start, end } = found;
        let is_at = |end: usize, mark: char| {
            end > start && self.at(end - 1).is_some_and(|unit| is(unit, mark))
        };
        let bare = self.back(start, end, space);
        let colon = is_at(bare, ':');
        let prose = has_word || (colon && bare < end);
        let named = self.back(start, bare.saturating_sub(1), space);
        let quoted = colon && named > start && self.at(named - 1).is_some_and(quote);
        let word: Vec<u16> = "authorization".encode_utf16().collect();
        let head = start + word.len();
        let own = self.part(start..head).iter().zip(&word);
        let is_header = head <= end
            && own.clone().count() == word.len()
            && own
                .into_iter()
                .all(|(one, two)| (*one | 0x20) == *two && letter(*one))
            && !self.at(head).is_some_and(|unit| {
                let named = |unit: u8| unit.is_ascii_alphanumeric() || matches!(unit, b'_' | b'-');
                ascii(unit).is_some_and(named)
            })
            && self.line_end(head, end) == end;
        Assigned {
            query: is_at(end, '=') && self.query_mark(start, 0).is_some(),
            header: !has_word && is_header,
            field: !prose || quoted,
            prose,
        }
    }

    /// Everything but what looks like a credential.
    fn redacted(mut self) -> String {
        let patterns = self.patterns;
        let mut output: Vec<u16> = Vec::with_capacity(self.text.len());
        let mut offset = 0;
        let mut from = 0;
        while let Some(found) = find(&patterns.start, self.plain, from) {
            let at = found.end();
            from = at;
            let word = found.group(1);
            if let Some(word) = &word {
                // In `credentials api_key=…` the word before the separator is the name, read by
                // its rules.
                let name = word.start + 1;
                let here = self.plain.get(word.start..).unwrap_or_default();
                if find(&patterns.here, here, 0).is_some() {
                    from = name;
                    continue;
                }
            }
            let span = if found.group(4).is_some() {
                self.bare(found.start(), in_key)
            } else if let Some(user) = found.group(3) {
                // A key is often sent as the name of the user.
                Some(Span::to(at, at + user.len()))
            } else if found.group(2).is_some() {
                self.value(at, in_value, true)
            } else {
                let name = self.name(found.range(), word.is_some());
                self.assigned(at, &name)
            };
            let Some(span) = span else {
                continue;
            };
            from = at.max(span.resume);
            if span.end <= span.start {
                continue;
            }
            output.extend_from_slice(self.part(offset..span.start));
            output.extend(MARKER.encode_utf16());
            offset = span.end;
        }
        output.extend_from_slice(self.text.get(offset..).unwrap_or_default());
        String::from_utf16_lossy(&output)
    }
}

/// The token of a header's value that names its scheme first.
fn token(value: &str) -> Option<&str> {
    let (scheme, token) = value.split_once([' ', '\t'])?;
    let token = token.trim_start_matches([' ', '\t']);
    let mut letters = scheme.bytes();
    let is_scheme = letters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && letters.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    (is_scheme && !token.is_empty() && !token.contains(is_space)).then_some(token)
}

/// A header's value may be repeated whole or as just its token.
fn header_secrets(value: &str, exact: bool) -> Vec<&str> {
    let entered = trim(value);
    let hides = |token: &&str| {
        // A short plain word ("Bearer token") would blank that word in every message.
        let units: Vec<u16> = token.encode_utf16().collect();
        exact || units.len() >= ANYWHERE || (units.len() >= KNOWN && !is_word(&units))
    };
    let token = token(entered).filter(hides);
    std::iter::once(entered).chain(token).collect()
}

/// Known credentials as entered, and as a URL or a JSON string would carry them.
struct Known {
    anywhere: Option<AhoCorasick>,
    alone: Option<Regex>,
}

impl Known {
    /// With `lines`, those of a value of several are hidden without the others too.
    fn of(secrets: &[&str], lines: bool) -> Option<Self> {
        let mut anywhere = HashSet::new();
        let mut alone = HashSet::new();
        for value in secrets
            .iter()
            .flat_map(|secret| header_secrets(secret, false))
        {
            let long = length(value);
            if long < KNOWN {
                continue;
            }
            let forms = if long < ANYWHERE {
                &mut alone
            } else {
                &mut anywhere
            };
            let json = json_text(&value);
            let json = json.get(1..json.len() - 1)?;
            forms.extend([value.to_owned(), json.replace('/', "\\/"), json.to_owned()]);
            for set in [PLAIN, FORM] {
                let encoded = utf8_percent_encode(value, set).to_string();
                forms.extend([encoded.replace("%20", "+"), encoded]);
            }
            if lines && long >= ANYWHERE {
                forms.extend(long_lines(value).map(str::to_owned));
            }
        }
        let anywhere = (!anywhere.is_empty()).then(|| {
            AhoCorasick::builder()
                .ascii_case_insensitive(true)
                .build(&anywhere)
        });
        let alone = (!alone.is_empty()).then(|| {
            let mut alone: Vec<String> = alone.into_iter().collect();
            // Longest first, so that a value is not cut short by one it starts with.
            alone.sort_by_key(|form| std::cmp::Reverse(length(form)));
            let forms: Vec<String> = alone.iter().map(|form| escaped(&plain(form))).collect();
            let forms = forms.join("|");
            Regex::with_flags(&format!("(?<![A-Za-z0-9])(?:{forms})(?![A-Za-z0-9])"), "i")
        });
        Some(Self {
            anywhere: anywhere.transpose().ok()?,
            alone: alone.transpose().ok()?,
        })
    }

    fn redacted(&self, text: &str) -> String {
        let mut spans: Vec<Range<usize>> = Vec::new();
        if let Some(anywhere) = &self.anywhere {
            let mut found: Vec<Range<usize>> = anywhere
                .find_overlapping_iter(text)
                .map(|found| found.range())
                .collect();
            found.sort_by_key(|found| (found.start, found.end));
            for found in found {
                // Those that only touch stay apart.
                match spans.last_mut().filter(|last| found.start < last.end) {
                    Some(last) => last.end = last.end.max(found.end),
                    None => spans.push(found),
                }
            }
        }
        let text = replaced(text, spans);
        let Some(alone) = &self.alone else {
            return text;
        };
        let spans = alone
            .find_iter(&plain(&text))
            .map(|found| found.range())
            .collect();
        replaced(&text, spans)
    }

    fn occurs(&self, text: &str) -> bool {
        self.anywhere.as_ref().is_some_and(|it| it.is_match(text))
            || self
                .alone
                .as_ref()
                .is_some_and(|it| it.find(&plain(text)).is_some())
    }
}

/// The text as patterns have to be given it, as long as it was. They would take a long s for an s
/// and the kelvin sign for a k, which ignoring case does not do in TypeScript.
fn plain(text: &str) -> String {
    text.replace('\u{17f}', "\u{283}")
        .replace('\u{212a}', "\u{2603}")
}

/// The long unbroken lines of a value of several, such as the body of a private key.
fn long_lines(value: &str) -> impl Iterator<Item = &str> {
    let several = value.contains(['\r', '\n']);
    let lines = value.split(['\r', '\n']).map(trim);
    lines.filter(move |line| several && length(line) >= 16 && !line.contains(is_space))
}

fn escaped(form: &str) -> String {
    let mut escaped = String::with_capacity(form.len());
    for letter in form.chars() {
        if r".*+?^${}()|[]\".contains(letter) {
            escaped.push('\\');
        }
        escaped.push(letter);
    }
    escaped
}

fn replaced(text: &str, spans: Vec<Range<usize>>) -> String {
    let mut output = String::with_capacity(text.len());
    let mut offset = 0;
    for span in spans {
        output.push_str(text.get(offset..span.start).unwrap_or_default());
        output.push_str(MARKER);
        offset = span.end;
    }
    output.push_str(text.get(offset..).unwrap_or_default());
    output
}

/// Hides the credentials a connection was tried with wherever they appear in a message, and then
/// what looks like one the caller does not know.
pub fn sanitize(message: &str, known: &[&str]) -> String {
    let (Ok(patterns), Some(known)) = (&*PATTERNS, Known::of(known, true)) else {
        return MARKER.into();
    };
    let message = known.redacted(trim(message));
    let text: Vec<u16> = message.encode_utf16().collect();
    let plain: Vec<u16> = plain(&message).encode_utf16().collect();
    let text = Text {
        text: &text,
        plain: &plain,
        patterns,
        // Nothing has been looked for yet.
        names: (usize::MAX, None),
    };
    text.redacted()
}

/// Tells whether a server's name for a model gives away what it was asked with.
pub struct Given {
    exact: Vec<String>,
    known: Option<Known>,
}

impl Given {
    pub fn new(values: &[&str]) -> Self {
        let exact: Vec<&str> = values
            .iter()
            .flat_map(|value| header_secrets(value, true))
            .collect();
        Self {
            known: Known::of(&exact, false),
            exact: exact.into_iter().map(str::to_owned).collect(),
        }
    }

    pub fn is_in(&self, name: &str) -> bool {
        let held = self.known.as_ref().is_none_or(|known| known.occurs(name));
        held || self.exact.iter().any(|exact| exact == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_hidden_and_prose_is_not() {
        let key = "EXAMPLE1placeholder2VALUE3";
        for (message, shown) in [
            ("Invalid API key: {}", "Invalid API key: •••"),
            ("Authorization: Custom {}", "Authorization: •••"),
            ("?key={}&limit=10", "?key=•••&limit=10"),
            ("https://user:{}@a.test/v1", "https://•••@a.test/v1"),
            (
                r#"{"api_key":"{}","code":401}"#,
                r#"{"api_key":"•••","code":401}"#,
            ),
            (r#"api_key={"value":"{}"} is wrong"#, "api_key=••• is wrong"),
            ("a sk-{} b", "a ••• b"),
            ("Bearer token is missing", "Bearer token is missing"),
        ] {
            assert_eq!(sanitize(&message.replace("{}", key), &[]), shown);
        }
    }

    #[test]
    fn known_credentials_are_hidden_however_they_are_written() {
        let hidden = |message: &str, known: &str| sanitize(message, &[known]);
        assert_eq!(hidden("xA%2fb+c%21dex", "a/b c!de"), "x•••x");
        assert_eq!(
            hidden("localhost refused LOCAL", "local"),
            "localhost refused •••"
        );
        assert_eq!(
            hidden("only abcd1234 of it", "Token abcd1234"),
            "only ••• of it"
        );
        assert_eq!(hidden("a 401", "a"), "a 401");
        let given = Given::new(&["", "x", "secret-value"]);
        assert!(given.is_in("x") && given.is_in("my-SECRET-value"));
        assert!(!given.is_in("xy"));
    }
}
