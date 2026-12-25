//! Markdown as one plain line, for previews and notifications. Mirrors
//! `packages/core/src/messages/markdown-plain.ts` pass by pass, so both drop the same marks. Every pass takes time in proportion to the source, or to its square at
//! worst, and the source is capped.

use std::sync::LazyLock;

use regress::Regex;

use crate::js::{is_space, length, prefix, trim};

const MARK: char = '\u{e000}';
const MARK_TOKEN: &str = "\u{e000}0\u{e000}";
/// A preview is one line, so a huge reply is not read whole. In UTF-16 units, as elsewhere.
const MOST: usize = 4_096;

/// Text no later pass may change, held out of it as `<mark><number><mark>`.
struct Stash(Vec<String>);

impl Stash {
    fn put(&mut self, payload: &str, out: &mut String) {
        // A raw mark in a payload could pass for a token when it comes back.
        self.0.push(payload.replace(MARK, MARK_TOKEN));
        out.push(MARK);
        out.push_str(&(self.0.len() - 1).to_string());
        out.push(MARK);
    }

    /// Puts what was held back in its place. It is never read again for tokens, except its own.
    fn restore(&self, text: &str, out: &mut String) {
        let mut rest = text;
        while let Some((before, after)) = rest.split_once(MARK) {
            out.push_str(before);
            let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let (number, tail) = after.split_at(digits);
            match tail.strip_prefix(MARK).filter(|_| digits > 0) {
                Some(tail) => {
                    let index = number.parse::<usize>().ok();
                    match index.and_then(|index| Some((index, self.0.get(index)?))) {
                        Some((0, mark)) => out.push_str(mark),
                        Some((_, payload)) => self.restore(payload, out),
                        None => {}
                    }
                    rest = tail;
                }
                None => {
                    out.push(MARK);
                    rest = after;
                }
            }
        }
        out.push_str(rest);
    }

    fn restored(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        self.restore(text, &mut out);
        out
    }
}

/// Markdown as one plain line of its text.
pub fn plain_text(markdown: &str) -> String {
    let (source, cut) = bounded(markdown);
    let mut stash = Stash(vec![MARK.to_string()]);
    let text = source.replace(MARK, MARK_TOKEN);
    let text = take_fences(&text, &mut stash, cut);
    let text = close_headings(&text, cut);
    let text = take_inline_code(&text, &mut stash);
    let text = take_escapes(&text, &mut stash);
    let text = take_autolinks(&take_links(&text), &mut stash);
    let text = strip_underscores(&strip_tags(&text));
    let text = strip_stars(&flatten_tables(&text));
    let text = stash.restored(&decode_entities(&text, MARK_TOKEN));
    let mut line = String::with_capacity(text.len());
    for word in text.split(is_space).filter(|word| !word.is_empty()) {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

/// The part of the source a preview is made from, and whether it was cut short. A pad of spaces
/// must not use up the part and hide the words.
fn bounded(markdown: &str) -> (String, bool) {
    let text = markdown.replace("\r\n", "\n").replace('\r', "\n");
    if length(&text) <= MOST {
        return (text, false);
    }
    let body = text.trim_start_matches(is_space);
    let part = prefix(body, MOST);
    (part.to_owned(), part.len() < body.len())
}

/// Splits `text` after the characters it starts with that `keep` takes.
fn run(text: &str, keep: impl Fn(char) -> bool) -> (&str, &str) {
    let rest = text.trim_start_matches(keep);
    text.split_at(text.len() - rest.len())
}

fn blank(character: char) -> bool {
    matches!(character, ' ' | '\t')
}

/// What `.` does not match in a regular expression.
fn ends_line(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The marks a line opens or closes fenced code with, and what follows them.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let (spaces, rest) = run(line, |character| character == ' ');
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let (marks, info) = run(rest, |character| character == mark);
    let opens = spaces.len() <= 3 && marks.len() >= 3 && !info.contains(ends_line);
    opens.then_some((mark, marks.len(), info))
}

fn take_fences(text: &str, stash: &mut Stash, cut: bool) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        if at > 0 {
            out.push('\n');
        }
        at += 1;
        let opener = fence(line).filter(|(mark, _, info)| *mark == '~' || !info.contains('`'));
        let Some((mark, marks, _)) = opener else {
            out.push_str(line);
            continue;
        };
        let after = lines.get(at..).unwrap_or_default();
        let mut closers = after.iter().enumerate().filter_map(|(index, line)| {
            let (mark, marks, info) = fence(line)?;
            trim(info).is_empty().then_some((index, mark, marks))
        });
        let any = closers.clone().next().is_some();
        let close = closers.find(|(_, other, count)| *other == mark && *count >= marks);
        if let Some((index, ..)) = close {
            stash.put(&after.get(..index).unwrap_or_default().join("\n"), &mut out);
            at += index + 1;
        } else if cut {
            // The cap took the closing fence: the rest is code.
            stash.put(&after.join("\n"), &mut out);
            break;
        } else {
            out.push_str(line);
            if !any {
                // Without a closer in the rest, no later line opens code either.
                for line in after {
                    out.push('\n');
                    out.push_str(line);
                }
                break;
            }
        }
    }
    out
}

/// Drops the marks that close a heading, as in `# Title #`.
fn close_headings(text: &str, cut: bool) -> String {
    let mut lines = text.split('\n').peekable();
    let mut out = String::with_capacity(text.len());
    while let Some(line) = lines.next() {
        let last = lines.peek().is_none();
        match closed_heading(line).filter(|_| !(cut && last)) {
            Some(heading) => {
                out.push_str(heading);
                out.push(' ');
            }
            None => out.push_str(line),
        }
        if !last {
            out.push('\n');
        }
    }
    out
}

fn closed_heading(line: &str) -> Option<&str> {
    let (spaces, rest) = run(line, |character| character == ' ');
    let (marks, title) = run(rest, |character| character == '#');
    let opens = spaces.len() <= 3 && (1..=6).contains(&marks.len()) && title.starts_with(blank);
    let body = title.trim_end_matches(blank);
    let kept = body.trim_end_matches('#');
    let kept = Some(kept).filter(|kept| opens && kept.len() < body.len());
    let kept = kept?.strip_suffix(blank)?;
    line.get(..spaces.len() + marks.len() + kept.len())
}

fn take_inline_code(text: &str, stash: &mut Stash) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('`') {
        let (before, code) = rest.split_at(at);
        out.push_str(before);
        let (marks, code) = run(code, |character| character == '`');
        let mut from = 0;
        let close = loop {
            let tail = code.get(from..).unwrap_or_default();
            let Some(at) = tail.find('`') else { break None };
            let (closing, _) = run(tail.get(at..).unwrap_or_default(), |c| c == '`');
            if closing.len() == marks.len() {
                break Some(from + at);
            }
            from += at + closing.len();
        };
        if let Some((inside, after)) = close.and_then(|close| code.split_at_checked(close)) {
            stash.put(inside, &mut out);
            rest = after.get(marks.len()..).unwrap_or_default();
        } else {
            out.push_str(marks);
            rest = code;
        }
    }
    out.push_str(rest);
    out
}

fn take_escapes(text: &str, stash: &mut Stash) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('\\') {
        out.push_str(before);
        if after.starts_with(|character: char| character.is_ascii_punctuation()) {
            let (escaped, tail) = after.split_at(1);
            stash.put(escaped, &mut out);
            rest = tail;
        } else {
            out.push('\\');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Where each `open` byte's matching `close` is.
fn closers(text: &str, open: u8, close: u8) -> Vec<Option<usize>> {
    let mut ends = vec![None; text.len()];
    let mut opened = Vec::new();
    let mut bytes = text.bytes().enumerate();
    while let Some((at, byte)) = bytes.next() {
        if byte == b'\\' {
            bytes.next();
        } else if byte == open {
            opened.push(at);
        } else if byte == close
            && let Some(end) = opened.pop().and_then(|start: usize| ends.get_mut(start))
        {
            *end = Some(at);
        }
    }
    ends
}

struct Links<'a> {
    text: &'a str,
    labels: Vec<Option<usize>>,
    targets: Vec<Option<usize>>,
}

impl Links<'_> {
    /// The label's end and the target's end of the link whose label opens at `open`.
    fn at(&self, open: usize, end: usize) -> Option<(usize, usize)> {
        let label = self.labels.get(open).copied().flatten()?;
        let target = self.targets.get(label + 1).copied().flatten()?;
        (target < end).then_some((label, target))
    }

    /// Links and images inside a label keep their own labels too.
    fn labels(&self, start: usize, end: usize, out: &mut String) {
        let mut at = start;
        while let Some(rest) = self.text.get(at..end).filter(|rest| !rest.is_empty()) {
            let open = rest.find('[').filter(|open| at + open < end);
            let Some(open) = open else {
                out.push_str(rest);
                return;
            };
            let before = rest.get(..open).unwrap_or_default();
            if let Some((label, target)) = self.at(at + open, end) {
                out.push_str(before.strip_suffix('!').unwrap_or(before));
                self.labels(at + open + 1, label, out);
                at = target + 1;
            } else {
                out.push_str(before);
                out.push('[');
                at += open + 1;
            }
        }
    }
}

fn take_links(text: &str) -> String {
    let links = Links {
        text,
        labels: closers(text, b'[', b']'),
        targets: closers(text, b'(', b')'),
    };
    let mut out = String::with_capacity(text.len());
    links.labels(0, text.len(), &mut out);
    out
}

/// Whether what stands between `<` and `>` is an address with a scheme.
fn is_link(inside: &str) -> bool {
    let scheme = inside.split_once(':').map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| {
        (2..=32).contains(&scheme.len())
            && scheme.starts_with(|character: char| character.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "+.-".contains(character))
    })
}

fn is_email(inside: &str) -> bool {
    let skipped = inside.chars().next().map_or(0, char::len_utf8);
    let host = inside.get(skipped..).and_then(|rest| rest.split_once('@'));
    // Something stands on both sides of a dot after the `@`.
    let name = host.and_then(|(_, host)| host.get(host.chars().next()?.len_utf8()..));
    name.is_some_and(|name| {
        let end = name.char_indices().next_back().map_or(0, |(at, _)| at);
        name.get(..end).is_some_and(|name| name.contains('.'))
    })
}

fn take_autolinks(text: &str, stash: &mut Stash) -> String {
    let mut text = text.to_owned();
    for wanted in [is_link, is_email] {
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some((before, after)) = rest.split_once('<') {
            out.push_str(before);
            let (inside, tail) = run(after, |c| !matches!(c, '<' | '>') && !is_space(c));
            match tail.strip_prefix('>').filter(|_| wanted(inside)) {
                Some(tail) => {
                    let inside = stash.restored(inside);
                    stash.put(&inside, &mut out);
                    rest = tail;
                }
                None => {
                    out.push('<');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        text = out;
    }
    text
}

/// Whether a tag, comment or declaration follows a `<`; `a<b+1` and `y && z` are prose.
fn opens_tag(after: &str) -> bool {
    if after.starts_with(['!', '?']) {
        return true;
    }
    let name = after.strip_prefix('/').unwrap_or(after);
    if !name.starts_with(|character: char| character.is_ascii_alphabetic()) {
        return false;
    }
    let (_, rest) = run(name, |c| c.is_ascii_alphanumeric() || c == '-');
    let ends = |rest: &str| rest.starts_with(['/', '>']);
    if ends(rest) {
        return true;
    }
    let (spaces, attribute) = run(rest, is_space);
    if spaces.is_empty() || ends(attribute) {
        return !spaces.is_empty();
    }
    let (_, rest) = run(attribute, |character| {
        !is_space(character) && !"\"'<>/=&".contains(character)
    });
    attribute.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | ':' | '@'))
        && (rest.is_empty() || ends(rest) || rest.starts_with(|c| c == '=' || is_space(c)))
}

/// What follows a tag's `>`, given what follows its `<`. A `>` in a quoted attribute is not one.
fn after_tag(after: &str) -> Option<&str> {
    if let Some(comment) = after.strip_prefix("!--") {
        return Some(comment.split_once("-->").map_or("", |(_, rest)| rest));
    }
    let mut quote = None;
    let mut inside = None;
    for (at, character) in after.char_indices() {
        let rest = || after.get(at + 1..);
        match quote {
            Some(open) if character == open => {
                quote = None;
                inside = None;
            }
            Some(_) if character == '>' && inside.is_none() => inside = rest(),
            Some(_) => {}
            None if matches!(character, '"' | '\'') => quote = Some(character),
            None if character == '>' => return rest(),
            None => {}
        }
    }
    // A quote that never closes ends at the first `>` in it, or takes the rest with it, so no
    // attribute text shows.
    inside.or(quote.map(|_| ""))
}

fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('<') {
        out.push_str(before);
        match Some(after)
            .filter(|after| opens_tag(after))
            .and_then(after_tag)
        {
            Some(tail) => {
                out.push(' ');
                rest = tail;
            }
            None => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether a character belongs to a word: a letter, a number or a mark on one.
fn in_word(character: char) -> bool {
    static WORD: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::with_flags(r"[\p{L}\p{N}\p{M}]", "u").ok());
    if character.is_ascii() {
        return character.is_ascii_alphanumeric();
    }
    let found = |word: &Regex| word.find(character.encode_utf8(&mut [0; 4])).is_some();
    WORD.as_ref().is_some_and(found)
}

/// Drops underscores that pair up around words, and keeps those inside one.
fn strip_underscores(text: &str) -> String {
    /// A run of underscores, and how many of them have a partner.
    struct Marks {
        length: usize,
        paired: usize,
    }
    // Each run of text with the underscores after it.
    let mut parts: Vec<(&str, Marks)> = Vec::new();
    let mut openers: Vec<usize> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('_') {
        let (before, marks) = rest.split_at(at);
        let (marks, after) = run(marks, |character| character == '_');
        rest = after;
        if before.contains('\n') {
            openers.clear();
        }
        let last = before.chars().next_back();
        let next = after.chars().next();
        let mut paired = 0;
        if last.is_some_and(|last| !is_space(last)) && !next.is_some_and(in_word) {
            while paired < marks.len() {
                let Some(index) = openers.last() else { break };
                let Some((_, opener)) = parts.get_mut(*index) else {
                    break;
                };
                let free = opener.length - opener.paired;
                let pairs = free.min(marks.len() - paired);
                opener.paired += pairs;
                paired += pairs;
                if pairs == free {
                    openers.pop();
                }
            }
        }
        let opens = !last.is_some_and(in_word) && next.is_some_and(|next| !is_space(next));
        if paired < marks.len() && opens {
            openers.push(parts.len());
        }
        let length = marks.len();
        parts.push((before, Marks { length, paired }));
    }
    let mut out = String::with_capacity(text.len());
    for (before, marks) in parts {
        out.push_str(before);
        out.extend(std::iter::repeat_n('_', marks.length - marks.paired));
    }
    out.push_str(rest);
    out
}

/// Every cell of the row under a table's header is a line of hyphens: `| : |` is content.
fn is_separator(line: &str) -> bool {
    let line = trim(line);
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').all(|cell| {
        let cell = trim(cell);
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        !cell.is_empty() && cell.bytes().all(|byte| byte == b'-')
    })
}

fn is_row(line: &str) -> bool {
    let inside = trim(line).strip_prefix('|');
    let inside = inside.and_then(|inside| inside.strip_suffix('|'));
    inside.is_some_and(|inside| !inside.is_empty() && !inside.contains(ends_line))
}

fn cells(line: &str) -> String {
    let cells = line.split('|').map(trim).filter(|cell| !cell.is_empty());
    cells.collect::<Vec<_>>().join(", ")
}

/// What follows a list item's marker, its blanks and its task box.
fn item(after: &str) -> Option<&str> {
    let (spaces, rest) = run(after, is_space);
    if spaces.is_empty() {
        return None;
    }
    let boxes = ["[ ]", "[x]", "[X]"];
    let task = boxes.iter().find_map(|task| rest.strip_prefix(task));
    let task = task.map(|rest| (run(rest, is_space), rest));
    let task = task.filter(|((spaces, _), rest)| rest.is_empty() || !spaces.is_empty());
    Some(task.map_or(rest, |((_, rest), _)| rest))
}

/// Drops a heading's, quote's, list item's or break's marker; the line's own words stay.
fn strip_marker(line: &str) -> &str {
    let (spaces, rest) = run(line, is_space);
    let (marks, title) = run(rest, |character| character == '#');
    let heading = spaces.chars().count() <= 3 && (1..=6).contains(&marks.len());
    let line = match run(title, is_space) {
        (after, title) if heading && !after.is_empty() => title,
        _ => line,
    };
    let quote = run(line, is_space).1.strip_prefix('>');
    let line = quote.map_or(line, |rest| rest.strip_prefix(is_space).unwrap_or(rest));
    let bullet = run(line, is_space).1.strip_prefix(['-', '*', '+']);
    let line = bullet.and_then(item).unwrap_or(line);
    let (digits, rest) = run(run(line, is_space).1, |c| c.is_ascii_digit());
    let numbered = rest.strip_prefix(['.', ')']).filter(|_| !digits.is_empty());
    let line = numbered.and_then(item).unwrap_or(line);
    let marks = trim(line);
    let breaks = marks.len() >= 3 && marks.chars().all(|c| matches!(c, '-' | '*' | '_'));
    if breaks { "" } else { line }
}

/// One line per table row, as "a, b". The line of hyphens opens a table only under a line with a
/// pipe, and lines are rows from there until one has no pipe. A row alone reads as its cells too.
/// A line with a marker of its own is no row of the table above it.
fn flatten_tables(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    // Whether the last line had a pipe, and whether it was written as cells.
    let (mut in_table, mut piped, mut flat) = (false, false, false);
    for raw in text.split('\n') {
        let line = strip_marker(raw);
        let marked = line.len() != raw.len();
        if marked || !line.contains('|') {
            (in_table, piped, flat) = (false, false, false);
            if !marked || !is_separator(line) {
                let row = marked && is_row(line);
                out.push(if row { cells(line) } else { line.to_owned() });
            }
            continue;
        }
        if !in_table && is_separator(line) {
            if piped {
                in_table = true;
                if let Some(header) = out.last_mut().filter(|_| !flat) {
                    *header = cells(header);
                }
            }
            continue;
        }
        flat = in_table || is_row(line);
        out.push(if flat { cells(line) } else { line.to_owned() });
        piped = true;
    }
    out.join("\n")
}

/// Drops the marks around bold, italic and struck text. `2 * y * 3` keeps its operators.
fn strip_stars(text: &str) -> String {
    let bare = trim(text);
    let marks = |mark: &str| {
        let inside = bare.strip_prefix(mark)?.strip_suffix(mark)?;
        inside.chars().all(blank).then_some(inside)
    };
    if marks("**").is_some() || marks("*").is_some_and(|inside| !inside.is_empty()) {
        return String::new();
    }
    strip_struck(&strip_italic(&strip_bold(text)))
}

/// Whether text starts and ends with something to read, as emphasis must.
fn flanked(inside: &str) -> bool {
    inside.starts_with(|c| !is_space(c)) && inside.ends_with(|c| !is_space(c))
}

fn strip_bold(text: &str) -> String {
    unwrap(
        text,
        "**",
        |after| after.starts_with(|c| !is_space(c)),
        flanked,
    )
}

fn strip_struck(text: &str) -> String {
    unwrap(text, "~~", |_| true, |_| true)
}

/// Drops each pair of marks on one line, the second as early as the text before it `fits`.
fn unwrap(
    text: &str,
    mark: &str,
    opens: impl Fn(&str) -> bool,
    fits: impl Fn(&str) -> bool,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(mark) {
        out.push_str(before);
        if !opens(after) {
            // The mark's second half may start the next one.
            let (half, _) = mark.split_at(1);
            out.push_str(half);
            rest = rest.get(before.len() + 1..).unwrap_or_default();
            continue;
        }
        let line = after.split(ends_line).next().unwrap_or_default();
        let closed = line.char_indices().find_map(|(at, _)| {
            let (inside, tail) = line.split_at_checked(at)?;
            (tail.starts_with(mark) && fits(inside)).then_some(inside)
        });
        if let Some(inside) = closed {
            out.push_str(inside);
            rest = after.get(inside.len() + mark.len()..).unwrap_or_default();
        } else {
            // What does not close here closes nowhere on this line, from any mark on it.
            out.push_str(mark);
            out.push_str(line);
            rest = after.get(line.len()..).unwrap_or_default();
        }
    }
    out.push_str(rest);
    out
}

fn strip_italic(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('*') {
        out.push_str(before);
        let closed = after.split_once('*');
        match closed.filter(|(inside, _)| flanked(inside) && !inside.contains('\n')) {
            Some((inside, tail)) => {
                out.push_str(inside);
                rest = tail;
            }
            None => {
                out.push('*');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A mark is given back as `mark`.
pub(crate) fn decode_entities(text: &str, mark: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let decoded = entity(after);
        match decoded {
            Some((MARK, _)) => out.push_str(mark),
            Some((character, _)) => out.push(character),
            None => out.push('&'),
        }
        rest = decoded.map_or(after, |(_, rest)| rest);
    }
    out.push_str(rest);
    out
}

/// The character named after an `&`, and what follows its `;`.
fn entity(after: &str) -> Option<(char, &str)> {
    let (name, rest) = match after.strip_prefix('#') {
        Some(number) => {
            let hex = number.strip_prefix(['x', 'X']);
            let radix = if hex.is_some() { 16 } else { 10 };
            let (digits, rest) = run(hex.unwrap_or(number), |c| c.is_digit(radix));
            if digits.is_empty() {
                return None;
            }
            // Zero, surrogates and numbers past the last character read as U+FFFD, as in HTML.
            let point = u32::from_str_radix(digits, radix).ok();
            let character = point.filter(|point| *point > 0).and_then(char::from_u32);
            (character.unwrap_or(char::REPLACEMENT_CHARACTER), rest)
        }
        None => {
            let (name, rest) = run(after, |c| c.is_ascii_alphabetic());
            let character = match name.to_ascii_lowercase().as_str() {
                "amp" => '&',
                "apos" => '\'',
                "gt" => '>',
                "lt" => '<',
                "nbsp" => '\u{a0}',
                "quot" => '"',
                _ => return None,
            };
            (character, rest)
        }
    };
    Some((name, rest.strip_prefix(';')?))
}
