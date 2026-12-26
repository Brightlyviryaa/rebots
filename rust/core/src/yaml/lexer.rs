//! Splits YAML text into words, as `parse/lexer.js` does.

use super::units::{BREAK, RETURN, SPACE, TAB, unit};

/// A word: a piece of the text, or a sign to the parser about what comes next.
#[derive(Clone, Copy, Debug)]
pub enum Lexeme {
    /// A document starts.
    Document,
    /// A `[` or `{` ended where it should not.
    FlowEnd,
    /// The next word is a value as written.
    Scalar,
    Text(usize, usize),
}

enum State {
    Stream,
    BlockStart,
    Document,
    Flow,
}

pub struct Lexer<'a> {
    text: &'a [u16],
    at: usize,
    out: Vec<Lexeme>,
    /// The digit in a `|2` header, less one.
    block_indent: Option<usize>,
    block_keeps: bool,
    flow_key: bool,
    flow_level: usize,
    indent_next: usize,
    indent: usize,
    /// Where the next line break is, once looked for. The inner `None` is a text without another.
    line_end: Option<Option<usize>>,
}

pub fn lex(text: &[u16]) -> Vec<Lexeme> {
    let mut lexer = Lexer {
        text,
        at: 0,
        out: Vec::new(),
        block_indent: None,
        block_keeps: false,
        flow_key: false,
        flow_level: 0,
        indent_next: 0,
        indent: 0,
        line_end: None,
    };
    let mut state = State::Stream;
    while lexer.at < text.len() {
        state = match state {
            State::Stream => lexer.stream(),
            State::BlockStart => lexer.block_start(),
            State::Document => lexer.document(),
            State::Flow => lexer.flow(),
        };
    }
    lexer.out
}

pub fn is_empty(unit: Option<u16>) -> bool {
    matches!(unit, None | Some(SPACE | BREAK | RETURN | TAB))
}

fn ends_flow_text(found: Option<u16>) -> bool {
    [',', '[', ']', '{', '}']
        .into_iter()
        .any(|one| found == Some(unit(one)))
}

fn ends_anchor(found: Option<u16>) -> bool {
    is_empty(found) || ends_flow_text(found)
}

fn is(found: Option<u16>, wanted: char) -> bool {
    found == Some(unit(wanted))
}

fn is_hex(found: Option<u16>) -> bool {
    found
        .and_then(|found| u8::try_from(found).ok())
        .is_some_and(|found| found.is_ascii_hexdigit())
}

fn belongs_to_tag(found: Option<u16>) -> bool {
    found
        .and_then(|found| u8::try_from(found).ok())
        .is_some_and(|found| {
            found.is_ascii_alphanumeric() || b"-#;/?:@&=+$_.!~*'()".contains(&found)
        })
}

impl<'a> Lexer<'a> {
    fn get(&self, at: usize) -> Option<u16> {
        self.text.get(at).copied()
    }

    fn ahead(&self, by: usize) -> Option<u16> {
        self.get(self.at + by)
    }

    fn find(&self, wanted: u16, from: usize) -> Option<usize> {
        self.find_before(self.text.len(), wanted, from)
    }

    /// Looks no further than this end, however long the text still is.
    fn find_before(&self, end: usize, wanted: u16, from: usize) -> Option<usize> {
        let rest = self.text.get(from..end)?;
        Some(from + rest.iter().position(|found| *found == wanted)?)
    }

    fn marker_at(&self, at: usize) -> Option<char> {
        let marker = ['-', '.']
            .into_iter()
            .find(|one| (0..3).all(|by| is(self.get(at + by), *one)))?;
        is_empty(self.get(at + 3)).then_some(marker)
    }

    fn is_at_line_end(&self) -> bool {
        let mut at = self.at;
        while matches!(self.get(at), Some(SPACE | TAB)) {
            at += 1;
        }
        match self.get(at) {
            None | Some(BREAK) => true,
            Some(RETURN) => self.get(at + 1) == Some(BREAK),
            other => is(other, '#'),
        }
    }

    /// Where a value goes on in the line that starts at `from`, or `None` when it ends before it.
    fn continues(&self, from: usize) -> Option<usize> {
        if self.indent_next > 0 {
            let mut indent = 0;
            while self.get(from + indent) == Some(SPACE) {
                indent += 1;
            }
            let found = self.get(from + indent);
            if found == Some(RETURN) && self.get(from + indent + 1) == Some(BREAK) {
                return Some(from + indent + 1);
            }
            return (found == Some(BREAK) || indent >= self.indent_next).then_some(from + indent);
        }
        self.marker_at(from).is_none().then_some(from)
    }

    fn line(&mut self) -> &'a [u16] {
        let end = match self.line_end {
            Some(end) if end.is_none_or(|end| end >= self.at) => end,
            _ => {
                let end = self.find(BREAK, self.at);
                self.line_end = Some(end);
                end
            }
        };
        let end = match end {
            None => self.text.len(),
            Some(end) => match end.checked_sub(1) {
                Some(before) if self.get(before) == Some(RETURN) => before,
                _ => end,
            },
        };
        let text = self.text;
        text.get(self.at.min(end)..self.at.max(end))
            .unwrap_or_default()
    }

    fn stream(&mut self) -> State {
        let mut line = self.line();
        if is(line.first().copied(), '\u{feff}') {
            self.push(1);
            line = line.get(1..).unwrap_or_default();
        }
        if is(line.first().copied(), '%') {
            let blank = |found: Option<&u16>| matches!(found, Some(&(SPACE | TAB)));
            let mut end = (1..line.len())
                .find(|at| is(line.get(*at).copied(), '#') && blank(line.get(at - 1)))
                .map_or(line.len(), |comment| comment - 1);
            while end > 0 && blank(line.get(end - 1)) {
                end -= 1;
            }
            let taken = self.push(end) + self.push_spaces(true);
            self.push(line.len().saturating_sub(taken));
            return State::Stream;
        }
        if self.is_at_line_end() {
            let spaces = self.push_spaces(true);
            self.push(line.len().saturating_sub(spaces));
            self.push_break();
            return State::Stream;
        }
        self.out.push(Lexeme::Document);
        self.line_start()
    }

    fn line_start(&mut self) -> State {
        if let Some(marker) = self.marker_at(self.at) {
            self.push(3);
            self.indent = 0;
            self.indent_next = 0;
            return if marker == '-' {
                State::Document
            } else {
                State::Stream
            };
        }
        self.indent = self.push_spaces(false);
        if self.indent_next > self.indent && !is_empty(self.ahead(1)) {
            self.indent_next = self.indent;
        }
        self.block_start()
    }

    fn block_start(&mut self) -> State {
        let first = self.ahead(0);
        let opens = is(first, '-') || is(first, '?') || is(first, ':');
        if opens && is_empty(self.ahead(1)) {
            let taken = self.push(1) + self.push_spaces(true);
            self.indent_next = self.indent + 1;
            self.indent += taken;
            return State::BlockStart;
        }
        State::Document
    }

    fn document(&mut self) -> State {
        self.push_spaces(true);
        let line = self.line();
        let mut taken = self.push_indicators();
        let found = line
            .get(taken)
            .and_then(|found| char::from_u32((*found).into()));
        match found {
            None if line.len() <= taken => self.after_line(),
            Some('#') => {
                self.push(line.len() - taken);
                self.after_line()
            }
            Some('{' | '[') => {
                self.push(1);
                self.flow_key = false;
                self.flow_level = 1;
                State::Flow
            }
            Some('}' | ']') => {
                self.push(1);
                State::Document
            }
            Some('*') => {
                self.push_until(ends_anchor);
                State::Document
            }
            Some('"' | '\'') => self.quoted(),
            Some('|' | '>') => {
                taken += self.block_header();
                taken += self.push_spaces(true);
                self.push(line.len().saturating_sub(taken));
                self.push_break();
                self.block()
            }
            _ => self.plain(),
        }
    }

    fn after_line(&mut self) -> State {
        self.push_break();
        self.line_start()
    }

    fn flow(&mut self) -> State {
        let mut indent = None;
        loop {
            let mut taken = self.push_break();
            if taken > 0 {
                let spaces = self.push_spaces(false);
                self.indent = spaces;
                indent = Some(spaces);
                taken += spaces;
            }
            if taken + self.push_spaces(true) == 0 {
                break;
            }
        }
        let line = self.line();
        let first = line.first().copied();
        if let Some(indent) = indent {
            let marker = indent == 0 && self.marker_at(self.at).is_some();
            if (indent < self.indent_next && !is(first, '#')) || marker {
                let closes = indent + 1 == self.indent_next
                    && self.flow_level == 1
                    && (is(first, ']') || is(first, '}'));
                if !closes {
                    self.flow_level = 0;
                    self.out.push(Lexeme::FlowEnd);
                    return self.line_start();
                }
            }
        }
        let mut taken = 0;
        while is(line.get(taken).copied(), ',') {
            taken += self.push(1) + self.push_spaces(true);
            self.flow_key = false;
        }
        taken += self.push_indicators();
        let found = line
            .get(taken)
            .and_then(|found| char::from_u32((*found).into()));
        match found {
            None if line.len() <= taken => State::Flow,
            Some('#') => {
                self.push(line.len() - taken);
                State::Flow
            }
            Some('{' | '[') => {
                self.push(1);
                self.flow_key = false;
                self.flow_level += 1;
                State::Flow
            }
            Some('}' | ']') => {
                self.push(1);
                self.flow_key = true;
                self.flow_level = self.flow_level.saturating_sub(1);
                self.in_flow()
            }
            Some('*') => {
                self.push_until(ends_anchor);
                State::Flow
            }
            Some('"' | '\'') => {
                self.flow_key = true;
                self.quoted()
            }
            Some(':') if self.flow_key || is_empty(self.ahead(1)) || is(self.ahead(1), ',') => {
                self.flow_key = false;
                self.push(1);
                self.push_spaces(true);
                State::Flow
            }
            _ => {
                self.flow_key = false;
                self.plain()
            }
        }
    }

    fn in_flow(&self) -> State {
        if self.flow_level > 0 {
            State::Flow
        } else {
            State::Document
        }
    }

    fn quoted(&mut self) -> State {
        let quote = self.ahead(0).unwrap_or_default();
        let mut end = self.find(quote, self.at + 1);
        if quote == unit('\'') {
            while let Some(found) = end
                && self.get(found + 1) == Some(quote)
            {
                end = self.find(quote, found + 2);
            }
        } else {
            while let Some(found) = end {
                let before = self.text.get(..found).unwrap_or_default();
                let escapes = before.iter().rev().take_while(|one| **one == unit('\\'));
                if escapes.count().is_multiple_of(2) {
                    break;
                }
                end = self.find(quote, found + 1);
            }
        }
        // Counted from after the last character that belongs to the text.
        let mut after = end.map_or(self.text.len(), |end| end + 1);
        if let Some(end) = end {
            let mut broken = self.find_before(end, BREAK, self.at);
            while let Some(found) = broken {
                let Some(next) = self.continues(found + 1) else {
                    // The next line is not indented enough.
                    let crlf = found > 0 && self.get(found - 1) == Some(RETURN);
                    after = found - usize::from(crlf);
                    break;
                };
                broken = self.find_before(end, BREAK, next);
            }
        }
        self.push_to(after, false);
        self.in_flow()
    }

    fn block_header(&mut self) -> usize {
        self.block_indent = None;
        self.block_keeps = false;
        let mut at = self.at + 1;
        while let Some(found) = self.get(at).and_then(|found| char::from_u32(found.into())) {
            match found {
                '+' => self.block_keeps = true,
                '1'..='9' => {
                    self.block_indent = found.to_digit(10).map(|digit| digit as usize - 1);
                }
                '-' => {}
                _ => break,
            }
            at += 1;
        }
        self.push_until(|found| is_empty(found) || is(found, '#'))
    }

    fn block(&mut self) -> State {
        // The start of the line that is being looked at.
        let mut line = self.at;
        let mut indent = 0;
        let mut at = self.at;
        loop {
            match self.get(at) {
                Some(SPACE) => indent += 1,
                Some(BREAK) => {
                    line = at + 1;
                    indent = 0;
                }
                Some(RETURN) if self.get(at + 1) == Some(BREAK) => {}
                _ => break,
            }
            at += 1;
        }
        if indent >= self.indent_next {
            self.indent_next = match self.block_indent {
                None => indent,
                Some(more) => more + self.indent_next.max(1),
            };
            while let Some(from) = self.continues(line) {
                match self.find(BREAK, from) {
                    Some(found) => line = found + 1,
                    None => {
                        line = self.text.len() + 1;
                        break;
                    }
                }
            }
        }
        // Tabs that indent too little are an error, which the parser finds in the value.
        let mut at = line;
        while self.get(at) == Some(SPACE) {
            at += 1;
        }
        if self.get(at) == Some(TAB) {
            while matches!(self.get(at), Some(TAB | SPACE | RETURN | BREAK)) {
                at += 1;
            }
            line = at;
        } else if !self.block_keeps {
            while let Some(shorter) = self.without_last_line(line, indent) {
                line = shorter;
            }
        }
        self.out.push(Lexeme::Scalar);
        self.push_to(line, true);
        self.line_start()
    }

    /// Where a block that ends at `line` ends without its last line, if that line is empty.
    fn without_last_line(&self, line: usize, indent: usize) -> Option<usize> {
        let mut at = line.checked_sub(2)?;
        if self.get(at) == Some(RETURN) {
            at = at.checked_sub(1)?;
        }
        let last = at;
        while self.get(at) == Some(SPACE) {
            at = at.checked_sub(1)?;
        }
        let drops = self.get(at) == Some(BREAK) && at >= self.at && at + 1 + indent > last;
        drops.then_some(at + 1)
    }

    fn plain(&mut self) -> State {
        let in_flow = self.flow_level > 0;
        let mut end = self.at;
        let mut at = self.at;
        while let Some(mut found) = self.get(at) {
            let next = self.get(at + 1);
            if found == unit(':') {
                if is_empty(next) || (in_flow && ends_flow_text(next)) {
                    break;
                }
                end = at + 1;
            } else if is_empty(Some(found)) {
                let mut next = next;
                if found == RETURN {
                    if next == Some(BREAK) {
                        at += 1;
                        found = BREAK;
                        next = self.get(at + 1);
                    } else {
                        end = at + 1;
                    }
                }
                if is(next, '#') || (in_flow && ends_flow_text(next)) {
                    break;
                }
                if found == BREAK {
                    let Some(from) = self.continues(at + 1) else {
                        break;
                    };
                    at = at.max(from.saturating_sub(2));
                }
            } else {
                if in_flow && ends_flow_text(Some(found)) {
                    break;
                }
                end = at + 1;
            }
            at += 1;
        }
        self.out.push(Lexeme::Scalar);
        self.push_to(end, true);
        self.in_flow()
    }

    fn push(&mut self, count: usize) -> usize {
        if count > 0 {
            let end = (self.at + count).min(self.text.len());
            self.out.push(Lexeme::Text(self.at, end));
            self.at += count;
        }
        count
    }

    fn push_to(&mut self, end: usize, even_empty: bool) -> usize {
        let end = end.min(self.text.len());
        let count = end.saturating_sub(self.at);
        if count == 0 && even_empty {
            self.out.push(Lexeme::Text(self.at, self.at));
        }
        self.push(count)
    }

    fn push_until(&mut self, ends: impl Fn(Option<u16>) -> bool) -> usize {
        let mut at = self.at;
        while !ends(self.get(at)) {
            at += 1;
        }
        self.push_to(at, false)
    }

    fn push_spaces(&mut self, or_tabs: bool) -> usize {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let is_space = |found: &&u16| **found == SPACE || (or_tabs && **found == TAB);
        let count = rest.iter().take_while(is_space).count();
        self.push(count)
    }

    fn push_break(&mut self) -> usize {
        match self.ahead(0) {
            Some(BREAK) => self.push(1),
            Some(RETURN) if self.ahead(1) == Some(BREAK) => self.push(2),
            _ => 0,
        }
    }

    fn push_indicators(&mut self) -> usize {
        let mut taken = 0;
        loop {
            let first = self.ahead(0);
            if is(first, '!') {
                taken += self.push_tag();
            } else if is(first, '&') {
                taken += self.push_until(ends_anchor);
            } else if is(first, '-') || is(first, '?') || is(first, ':') {
                let in_flow = self.flow_level > 0;
                let next = self.ahead(1);
                if !is_empty(next) && !(in_flow && ends_flow_text(next)) {
                    return taken;
                }
                if in_flow {
                    self.flow_key = false;
                } else {
                    self.indent_next = self.indent + 1;
                }
                taken += self.push(1);
            } else {
                return taken;
            }
            taken += self.push_spaces(true);
        }
    }

    fn push_tag(&mut self) -> usize {
        if is(self.ahead(1), '<') {
            let mut at = self.at + 2;
            while !is_empty(self.get(at)) && !is(self.get(at), '>') {
                at += 1;
            }
            let end = at + usize::from(is(self.get(at), '>'));
            return self.push_to(end, false);
        }
        let mut at = self.at + 1;
        loop {
            if belongs_to_tag(self.get(at)) {
                at += 1;
            } else if is(self.get(at), '%') && is_hex(self.get(at + 1)) && is_hex(self.get(at + 2))
            {
                at += 3;
            } else {
                return self.push_to(at, false);
            }
        }
    }
}
