//! Arranges the words of YAML text into collections, as `parse/parser.js` does. What cannot be
//! right is kept too: the errors are found when the values are read.

use std::mem::take;

use super::{
    DEEPEST,
    lexer::Lexeme,
    units::{BREAK, unit},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ByteOrder,
    DocumentMode,
    FlowError,
    Scalar,
    DocumentStart,
    DocumentEnd,
    Newline,
    SequenceItem,
    ExplicitKey,
    MapValue,
    FlowMapStart,
    FlowMapEnd,
    FlowSequenceStart,
    FlowSequenceEnd,
    Comma,
    Space,
    Comment,
    Directive,
    Alias,
    Anchor,
    Tag,
    SingleQuoted,
    DoubleQuoted,
    BlockHeader,
    /// Not a word that YAML has.
    Unknown,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::ByteOrder => "byte-order-mark",
            Self::DocumentMode => "doc-mode",
            Self::FlowError => "flow-error-end",
            Self::Scalar => "scalar",
            Self::DocumentStart => "doc-start",
            Self::DocumentEnd => "doc-end",
            Self::Newline => "newline",
            Self::SequenceItem => "seq-item-ind",
            Self::ExplicitKey => "explicit-key-ind",
            Self::MapValue => "map-value-ind",
            Self::FlowMapStart => "flow-map-start",
            Self::FlowMapEnd => "flow-map-end",
            Self::FlowSequenceStart => "flow-seq-start",
            Self::FlowSequenceEnd => "flow-seq-end",
            Self::Comma => "comma",
            Self::Space => "space",
            Self::Comment => "comment",
            Self::Directive => "directive-line",
            Self::Alias => "alias",
            Self::Anchor => "anchor",
            Self::Tag => "tag",
            Self::SingleQuoted => "single-quoted-scalar",
            Self::DoubleQuoted => "double-quoted-scalar",
            Self::BlockHeader => "block-scalar-header",
            Self::Unknown => "error",
        }
    }

    fn of(word: &[u16]) -> Self {
        let mut letters = word
            .iter()
            .map(|one| char::from_u32((*one).into()).unwrap_or(char::REPLACEMENT_CHARACTER));
        let first = letters.next();
        match (first, letters.next(), letters.next(), word.len()) {
            (Some('\u{feff}'), _, _, 1) => Self::ByteOrder,
            (Some('\u{2}'), _, _, 1) => Self::DocumentMode,
            (Some('\u{18}'), _, _, 1) => Self::FlowError,
            (Some('\u{1f}'), _, _, 1) => Self::Scalar,
            (Some('-'), Some('-'), Some('-'), 3) => Self::DocumentStart,
            (Some('.'), Some('.'), Some('.'), 3) => Self::DocumentEnd,
            (None, ..) | (Some('\n'), _, _, 1) | (Some('\r'), Some('\n'), _, 2) => Self::Newline,
            (Some('-'), _, _, 1) => Self::SequenceItem,
            (Some('?'), _, _, 1) => Self::ExplicitKey,
            (Some(':'), _, _, 1) => Self::MapValue,
            (Some('{'), _, _, 1) => Self::FlowMapStart,
            (Some('}'), _, _, 1) => Self::FlowMapEnd,
            (Some('['), _, _, 1) => Self::FlowSequenceStart,
            (Some(']'), _, _, 1) => Self::FlowSequenceEnd,
            (Some(','), _, _, 1) => Self::Comma,
            (Some(' ' | '\t'), ..) => Self::Space,
            (Some('#'), ..) => Self::Comment,
            (Some('%'), ..) => Self::Directive,
            (Some('*'), ..) => Self::Alias,
            (Some('&'), ..) => Self::Anchor,
            (Some('!'), ..) => Self::Tag,
            (Some('\''), ..) => Self::SingleQuoted,
            (Some('"'), ..) => Self::DoubleQuoted,
            (Some('|' | '>'), ..) => Self::BlockHeader,
            _ => Self::Unknown,
        }
    }

    fn is_flow_scalar(self) -> bool {
        matches!(
            self,
            Self::Alias | Self::Scalar | Self::SingleQuoted | Self::DoubleQuoted
        )
    }
}

/// A word and where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub offset: usize,
    pub indent: usize,
    pub source: (usize, usize),
}

impl Token {
    pub fn len(&self) -> usize {
        self.source.1 - self.source.0
    }

    pub fn end(&self) -> usize {
        self.offset + self.len()
    }
}

#[derive(Debug, Default)]
pub struct Item {
    pub start: Vec<Token>,
    pub explicit: bool,
    pub key: Option<Node>,
    pub separator: Option<Vec<Token>>,
    pub value: Option<Node>,
}

impl Item {
    fn start(start: Vec<Token>) -> Self {
        Self {
            start,
            ..Self::default()
        }
    }

    fn keyed(start: Vec<Token>, key: Option<Node>, separator: Vec<Token>) -> Self {
        Self {
            start,
            key,
            separator: Some(separator),
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct Document {
    pub offset: usize,
    pub start: Vec<Token>,
    pub value: Option<Node>,
    pub end: Option<Vec<Token>>,
}

#[derive(Debug)]
pub struct Collection {
    pub offset: usize,
    pub indent: usize,
    pub items: Vec<Item>,
}

#[derive(Debug)]
pub struct Flow {
    pub offset: usize,
    pub indent: usize,
    pub opening: Token,
    pub items: Vec<Item>,
    pub end: Vec<Token>,
}

#[derive(Debug)]
pub struct Block {
    pub offset: usize,
    pub indent: usize,
    pub header: Token,
    pub rest: Vec<Token>,
    pub source: (usize, usize),
}

/// A value on one line, or in quotes, or the name of another.
#[derive(Debug)]
pub struct Scalar {
    pub token: Token,
    pub end: Option<Vec<Token>>,
}

#[derive(Debug)]
pub struct Wrong {
    pub message: String,
    pub offset: usize,
    pub source: (usize, usize),
}

#[derive(Debug)]
pub enum Node {
    Document(Box<Document>),
    DocumentEnd(Scalar),
    Scalar(Scalar),
    Block(Box<Block>),
    Map(Collection),
    Sequence(Collection),
    Flow(Box<Flow>),
    Wrong(Wrong),
}

impl Node {
    fn end(&mut self) -> Option<&mut Vec<Token>> {
        match self {
            Self::Document(document) => document.end.as_mut(),
            Self::DocumentEnd(scalar) | Self::Scalar(scalar) => scalar.end.as_mut(),
            Self::Flow(flow) => Some(&mut flow.end),
            _ => None,
        }
    }

    fn push_end(&mut self, tokens: impl IntoIterator<Item = Token>) {
        let end = match self {
            Self::Document(document) => document.end.get_or_insert_default(),
            Self::DocumentEnd(scalar) | Self::Scalar(scalar) => scalar.end.get_or_insert_default(),
            Self::Flow(flow) => &mut flow.end,
            _ => return,
        };
        end.extend(tokens);
    }

    pub fn is_flow(&self) -> bool {
        matches!(self, Self::Scalar(_) | Self::Flow(_))
    }

    fn indent(&self) -> usize {
        match self {
            Self::Scalar(scalar) => scalar.token.indent,
            Self::Block(block) => block.indent,
            Self::Map(collection) | Self::Sequence(collection) => collection.indent,
            Self::Flow(flow) => flow.indent,
            Self::Document(_) | Self::DocumentEnd(_) | Self::Wrong(_) => 0,
        }
    }

    fn items(&mut self) -> Option<&mut Vec<Item>> {
        match self {
            Self::Map(collection) | Self::Sequence(collection) => Some(&mut collection.items),
            Self::Flow(flow) => Some(&mut flow.items),
            _ => None,
        }
    }

    /// The words before the value that comes next.
    fn before_next(&mut self) -> Option<&mut Vec<Token>> {
        match self {
            Self::Document(document) => Some(&mut document.start),
            Self::Map(map) => map
                .items
                .last_mut()
                .map(|item| item.separator.as_mut().unwrap_or(&mut item.start)),
            Self::Sequence(sequence) => sequence.items.last_mut().map(|item| &mut item.start),
            _ => None,
        }
    }

    /// Takes the words before the value that comes next that belong to the first key in it.
    fn first_key_start(&mut self) -> Vec<Token> {
        self.before_next().map(split_key_start).unwrap_or_default()
    }

    /// Takes off what follows the last item, when that belongs to what comes after this.
    fn take_rest(&mut self) -> Option<Vec<Token>> {
        let (Self::Map(collection) | Self::Sequence(collection)) = self else {
            return None;
        };
        let last = collection.items.last_mut()?;
        let indent = collection.indent;
        let is_rest = last.separator.is_none()
            && last.value.is_none()
            && !last.start.is_empty()
            && only_blank(&last.start)
            && (indent == 0
                || last
                    .start
                    .iter()
                    .all(|token| token.kind != Kind::Comment || token.indent < indent));
        if !is_rest {
            return None;
        }
        collection.items.pop().map(|item| item.start)
    }
}

fn has(tokens: &[Token], kind: Kind) -> bool {
    tokens.iter().any(|token| token.kind == kind)
}

fn only_blank(tokens: &[Token]) -> bool {
    tokens
        .iter()
        .all(|token| matches!(token.kind, Kind::Space | Kind::Comment | Kind::Newline))
}

fn split_key_start(before: &mut Vec<Token>) -> Vec<Token> {
    let ends = |token: &Token| {
        matches!(
            token.kind,
            Kind::DocumentStart
                | Kind::ExplicitKey
                | Kind::MapValue
                | Kind::SequenceItem
                | Kind::Newline
        )
    };
    let from = before.iter().rposition(ends).map_or(0, |at| at + 1);
    let spaces = before
        .iter()
        .skip(from)
        .take_while(|token| token.kind == Kind::Space);
    let from = from + spaces.count();
    before.split_off(from)
}

/// In `[a, b]` nothing but `a: b` and `? a` is a key.
fn fix_sequence_items(flow: &mut Flow) {
    if flow.opening.kind != Kind::FlowSequenceStart {
        return;
    }
    for item in &mut flow.items {
        let is_value = item.value.is_none()
            && !has(&item.start, Kind::ExplicitKey)
            && item
                .separator
                .as_ref()
                .is_some_and(|separator| !has(separator, Kind::MapValue));
        if !is_value {
            continue;
        }
        let rest = item.separator.take().unwrap_or_default();
        item.value = item.key.take();
        match &mut item.value {
            Some(value) if value.is_flow() => value.push_end(rest),
            _ => item.start.extend(rest),
        }
    }
}

/// What the text is made of: documents, and the lines between them.
#[derive(Debug)]
pub enum Part {
    Token(Token),
    Node(Node),
}

pub struct Parser<'a> {
    text: &'a [u16],
    at_line_start: bool,
    at_scalar: bool,
    indent: usize,
    offset: usize,
    /// On the same line with a key.
    on_key_line: bool,
    stack: Vec<Node>,
    source: (usize, usize),
    kind: Kind,
    parts: Vec<Part>,
    lines: Vec<usize>,
    too_deep: bool,
}

pub struct Parsed {
    pub parts: Vec<Part>,
    /// Where each line starts.
    pub lines: Vec<usize>,
}

/// `None` when the text is nested too deeply to read.
pub fn parse(text: &[u16], lexemes: Vec<Lexeme>) -> Option<Parsed> {
    let mut parser = Parser {
        text,
        at_line_start: true,
        at_scalar: false,
        indent: 0,
        offset: 0,
        on_key_line: false,
        stack: Vec::new(),
        source: (0, 0),
        kind: Kind::Newline,
        parts: Vec::new(),
        lines: vec![0],
        too_deep: false,
    };
    for lexeme in lexemes {
        parser.next(lexeme);
        if parser.too_deep {
            return None;
        }
    }
    while !parser.stack.is_empty() {
        parser.pop(None);
    }
    Some(Parsed {
        parts: parser.parts,
        lines: parser.lines,
    })
}

impl Parser<'_> {
    fn next(&mut self, lexeme: Lexeme) {
        let (kind, source) = match lexeme {
            Lexeme::Document => (Kind::DocumentMode, None),
            Lexeme::FlowEnd => (Kind::FlowError, None),
            Lexeme::Scalar => (Kind::Scalar, None),
            Lexeme::Text(from, to) => {
                let word = self.text.get(from..to).unwrap_or_default();
                (Kind::of(word), Some((from, to)))
            }
        };
        self.source = source.unwrap_or_default();
        let length = self.source.1 - self.source.0;
        if self.at_scalar {
            self.at_scalar = false;
            self.step();
            self.offset += length;
            return;
        }
        match kind {
            Kind::Unknown => {
                let word = super::units::text(self.source());
                let message = format!("Not a YAML token: {word}");
                self.pop(Some(self.wrong(message)));
            }
            Kind::Scalar => {
                self.at_line_start = false;
                self.at_scalar = true;
                self.kind = Kind::Scalar;
                return;
            }
            _ => {
                self.kind = kind;
                self.step();
                match kind {
                    Kind::Newline => {
                        self.at_line_start = true;
                        self.indent = 0;
                        self.lines.push(self.offset + length);
                    }
                    Kind::Space => {
                        if self.at_line_start && self.source().first() == Some(&unit(' ')) {
                            self.indent += length;
                        }
                    }
                    Kind::ExplicitKey | Kind::MapValue | Kind::SequenceItem => {
                        if self.at_line_start {
                            self.indent += length;
                        }
                    }
                    Kind::DocumentMode | Kind::FlowError => return,
                    _ => self.at_line_start = false,
                }
            }
        }
        self.offset += length;
    }

    fn source(&self) -> &[u16] {
        self.text
            .get(self.source.0..self.source.1)
            .unwrap_or_default()
    }

    fn token(&self) -> Token {
        Token {
            kind: self.kind,
            offset: self.offset,
            indent: self.indent,
            source: self.source,
        }
    }

    fn wrong(&self, message: String) -> Node {
        Node::Wrong(Wrong {
            message,
            offset: self.offset,
            source: self.source,
        })
    }

    fn push(&mut self, node: Node) {
        self.stack.push(node);
        self.too_deep |= self.stack.len() > DEEPEST;
    }

    fn step(&mut self) {
        let top = self.stack.last();
        if self.kind == Kind::DocumentEnd && !matches!(top, Some(Node::DocumentEnd(_))) {
            while !self.stack.is_empty() {
                self.pop(None);
            }
            self.push(Node::DocumentEnd(Scalar {
                token: self.token(),
                end: None,
            }));
            return;
        }
        match top {
            None => self.stream(),
            Some(Node::Document(_)) => self.document(),
            Some(Node::Scalar(_)) => self.scalar(),
            Some(Node::Block(_)) => self.block(),
            Some(Node::Map(_)) => self.map(),
            Some(Node::Sequence(_)) => self.sequence(),
            Some(Node::Flow(_)) => self.flow(),
            Some(Node::DocumentEnd(_)) => self.document_end(),
            Some(Node::Wrong(_)) => self.pop(None),
        }
    }

    /// Hands the top of the stack, or an error, to what it is in.
    fn pop(&mut self, error: Option<Node>) {
        let Some(mut token) = error.or_else(|| self.stack.pop()) else {
            return;
        };
        let Some(top) = self.stack.last_mut() else {
            self.parts.push(Part::Node(token));
            return;
        };
        match &mut token {
            // A block is indented from what it is in, not from its header.
            Node::Block(block) => block.indent = top.indent(),
            Node::Flow(flow) => {
                if matches!(top, Node::Document(_)) {
                    flow.indent = 0;
                }
                fix_sequence_items(flow);
            }
            _ => {}
        }
        match top {
            Node::Document(document) => {
                let rest = token.take_rest();
                document.value = Some(token);
                if rest.is_some() {
                    document.end = rest;
                }
            }
            Node::Block(block) => {
                if let Node::Wrong(wrong) = token {
                    block.rest.push(Token {
                        kind: Kind::Unknown,
                        offset: wrong.offset,
                        indent: 0,
                        source: wrong.source,
                    });
                }
            }
            Node::Map(map) => match map.items.last_mut() {
                Some(item) if item.value.is_none() && item.separator.is_some() => {
                    let rest = token.take_rest();
                    item.value = Some(token);
                    map.items.extend(rest.map(Item::start));
                }
                Some(item) if item.value.is_none() => {
                    item.key = Some(token);
                    item.separator = Some(Vec::new());
                    self.on_key_line = !item.explicit;
                }
                _ => {
                    map.items
                        .push(Item::keyed(Vec::new(), Some(token), Vec::new()));
                    self.on_key_line = true;
                }
            },
            Node::Sequence(sequence) => {
                let rest = token.take_rest();
                match sequence.items.last_mut() {
                    Some(item) if item.value.is_none() => item.value = Some(token),
                    _ => sequence.items.push(Item {
                        value: Some(token),
                        ..Item::default()
                    }),
                }
                sequence.items.extend(rest.map(Item::start));
            }
            Node::Flow(flow) => match flow.items.last_mut() {
                Some(item) if item.value.is_none() && item.separator.is_some() => {
                    item.value = Some(token);
                }
                Some(item) if item.value.is_none() => {
                    item.key = Some(token);
                    item.separator = Some(Vec::new());
                }
                _ => flow
                    .items
                    .push(Item::keyed(Vec::new(), Some(token), Vec::new())),
            },
            Node::DocumentEnd(_) | Node::Scalar(_) | Node::Wrong(_) => {
                self.pop(None);
                self.pop(Some(token));
            }
        }
    }

    fn stream(&mut self) {
        match self.kind {
            Kind::Directive | Kind::ByteOrder | Kind::Space | Kind::Comment | Kind::Newline => {
                self.parts.push(Part::Token(self.token()));
            }
            Kind::DocumentMode | Kind::DocumentStart => {
                let start = (self.kind == Kind::DocumentStart).then(|| self.token());
                self.push(Node::Document(Box::new(Document {
                    offset: self.offset,
                    start: start.into_iter().collect(),
                    value: None,
                    end: None,
                })));
            }
            kind => {
                let message = format!("Unexpected {} token in YAML stream", kind.name());
                self.parts.push(Part::Node(self.wrong(message)));
            }
        }
    }

    fn document(&mut self) {
        let token = self.token();
        let Some(Node::Document(document)) = self.stack.last_mut() else {
            return;
        };
        if document.value.is_some() {
            return self.line_end();
        }
        match token.kind {
            Kind::DocumentStart if !only_blank(&document.start) => {
                self.pop(None);
                self.step();
            }
            Kind::DocumentStart
            | Kind::Anchor
            | Kind::Tag
            | Kind::Space
            | Kind::Comment
            | Kind::Newline => document.start.push(token),
            kind => match self.block_value() {
                Some(value) => self.push(value),
                None => {
                    let message = format!("Unexpected {} token in YAML document", kind.name());
                    self.parts.push(Part::Node(self.wrong(message)));
                }
            },
        }
    }

    /// Puts the value on top of the stack into a new map, as its first key.
    fn key_of_map(&mut self, mut rest: Vec<Token>) {
        rest.push(self.token());
        let Some(key) = self.stack.pop() else {
            return;
        };
        let start = self
            .stack
            .last_mut()
            .map(Node::first_key_start)
            .unwrap_or_default();
        let (offset, indent) = match &key {
            Node::Flow(flow) => (flow.offset, flow.indent),
            Node::Scalar(scalar) => (scalar.token.offset, scalar.token.indent),
            _ => (self.offset, self.indent),
        };
        self.on_key_line = true;
        self.push(Node::Map(Collection {
            offset,
            indent,
            items: vec![Item::keyed(start, Some(key), rest)],
        }));
    }

    fn scalar(&mut self) {
        if self.kind != Kind::MapValue {
            return self.line_end();
        }
        let rest = match self.stack.last_mut() {
            Some(Node::Scalar(scalar)) => scalar.end.take(),
            _ => None,
        };
        self.key_of_map(rest.unwrap_or_default());
    }

    fn block(&mut self) {
        let token = self.token();
        let Some(Node::Block(block)) = self.stack.last_mut() else {
            return;
        };
        match token.kind {
            Kind::Space | Kind::Comment | Kind::Newline => block.rest.push(token),
            Kind::Scalar => {
                block.source = token.source;
                // The value has the last line break.
                self.at_line_start = true;
                self.indent = 0;
                self.count_lines();
                self.pop(None);
            }
            _ => {
                self.pop(None);
                self.step();
            }
        }
    }

    fn count_lines(&mut self) {
        let breaks = self.source().iter().enumerate();
        let starts = breaks.filter(|(_, one)| **one == BREAK);
        let starts: Vec<_> = starts.map(|(at, _)| self.offset + at + 1).collect();
        self.lines.extend(starts);
    }

    /// What a blank or a comment does in a map or a list.
    fn blank(&mut self) {
        let token = self.token();
        let Some(top) = self.stack.last_mut() else {
            return;
        };
        let in_map = matches!(top, Node::Map(_));
        let indent = top.indent();
        let Some(items) = top.items() else {
            return;
        };
        let before = items.len().checked_sub(2);
        let Some(item) = items.last_mut() else {
            return;
        };
        if let Some(value) = &mut item.value {
            let end = value.end().filter(|end| {
                token.kind == Kind::Newline
                    && end.last().is_some_and(|last| last.kind == Kind::Comment)
            });
            match end {
                Some(end) => end.push(token),
                None => items.push(Item::start(vec![token])),
            }
            return;
        }
        if in_map && let Some(separator) = &mut item.separator {
            separator.push(token);
            return;
        }
        let is_indented_comment = token.kind == Kind::Comment
            && token.indent > indent
            && item
                .start
                .iter()
                .all(|one| matches!(one.kind, Kind::Newline | Kind::Space));
        item.start.push(token);
        if is_indented_comment {
            let start = take(&mut item.start);
            let end = before
                .and_then(|before| items.get_mut(before))
                .and_then(|item| item.value.as_mut())
                .and_then(Node::end);
            if let Some(end) = end {
                end.extend(start);
                items.pop();
            } else if let Some(item) = items.last_mut() {
                item.start = start;
            }
        }
    }

    fn map(&mut self) {
        let token = self.token();
        if matches!(token.kind, Kind::Newline | Kind::Space | Kind::Comment) {
            if token.kind == Kind::Newline {
                self.on_key_line = false;
            }
            return self.blank();
        }
        let on_key_line = self.on_key_line;
        let Some(Node::Map(map)) = self.stack.last_mut() else {
            return;
        };
        let indent = map.indent;
        let (true, Some(item)) = (token.indent >= indent, map.items.last_mut()) else {
            self.pop(None);
            return self.step();
        };
        let at_map_indent = !on_key_line && token.indent == indent;
        let at_next = at_map_indent
            && (item.separator.is_some() || item.explicit)
            && token.kind != Kind::SequenceItem;
        // An empty value ends at the first empty line after it.
        let mut start = Vec::new();
        if at_next
            && item.value.is_none()
            && let Some(separator) = &mut item.separator
            && let Some(at) = second_break(separator, indent)
        {
            start = separator.split_off(at);
        }
        let has_value = item.value.is_some();
        match token.kind {
            Kind::Anchor | Kind::Tag => {
                if at_next || has_value {
                    start.push(token);
                    map.items.push(Item::start(start));
                    self.on_key_line = true;
                } else {
                    item.separator
                        .as_mut()
                        .unwrap_or(&mut item.start)
                        .push(token);
                }
            }
            Kind::ExplicitKey => {
                if item.separator.is_none() && !item.explicit {
                    item.start.push(token);
                    item.explicit = true;
                } else if at_next || has_value {
                    start.push(token);
                    map.items.push(Item {
                        start,
                        explicit: true,
                        ..Item::default()
                    });
                } else {
                    self.push(Node::Map(Collection {
                        offset: token.offset,
                        indent: token.indent,
                        items: vec![Item {
                            start: vec![token],
                            explicit: true,
                            ..Item::default()
                        }],
                    }));
                }
                self.on_key_line = true;
            }
            Kind::MapValue => {
                let nested = map_value(map, token, start, at_next);
                if let Some(nested) = nested {
                    self.push(Node::Map(Collection {
                        offset: token.offset,
                        indent: token.indent,
                        items: vec![nested],
                    }));
                }
                self.on_key_line = true;
            }
            kind if kind.is_flow_scalar() => {
                if at_next || has_value {
                    let scalar = Node::Scalar(Scalar { token, end: None });
                    map.items.push(Item::keyed(start, Some(scalar), Vec::new()));
                    self.on_key_line = true;
                } else if item.separator.is_some() {
                    self.push(Node::Scalar(Scalar { token, end: None }));
                } else {
                    item.key = Some(Node::Scalar(Scalar { token, end: None }));
                    item.separator = Some(Vec::new());
                    self.on_key_line = true;
                }
                self.count_lines();
            }
            _ => {
                let on_key = !item.explicit
                    && item
                        .separator
                        .as_ref()
                        .is_some_and(|separator| !has(separator, Kind::Newline));
                let Some(value) = self.block_value() else {
                    self.pop(None);
                    return self.step();
                };
                if matches!(value, Node::Sequence(_)) {
                    if on_key {
                        let message = "Unexpected block-seq-ind on same line with key";
                        return self.pop(Some(self.wrong(message.into())));
                    }
                } else if at_map_indent && let Some(Node::Map(map)) = self.stack.last_mut() {
                    map.items.push(Item::start(start));
                }
                self.push(value);
            }
        }
    }

    fn sequence(&mut self) {
        let token = self.token();
        if matches!(token.kind, Kind::Newline | Kind::Space | Kind::Comment) {
            return self.blank();
        }
        let Some(Node::Sequence(sequence)) = self.stack.last_mut() else {
            return;
        };
        let indent = sequence.indent;
        let Some(item) = sequence.items.last_mut() else {
            return;
        };
        match token.kind {
            Kind::Anchor | Kind::Tag if item.value.is_none() && token.indent > indent => {
                item.start.push(token);
                return;
            }
            Kind::SequenceItem if token.indent == indent => {
                if item.value.is_some() || has(&item.start, Kind::SequenceItem) {
                    sequence.items.push(Item::start(vec![token]));
                } else {
                    item.start.push(token);
                }
                return;
            }
            _ => {}
        }
        if token.indent > indent
            && let Some(value) = self.block_value()
        {
            return self.push(value);
        }
        self.pop(None);
        self.step();
    }

    fn flow(&mut self) {
        if self.kind == Kind::FlowError {
            self.pop(None);
            while matches!(self.stack.last(), Some(Node::Flow(_))) {
                self.pop(None);
            }
            return;
        }
        let token = self.token();
        let Some(Node::Flow(flow)) = self.stack.last_mut() else {
            return;
        };
        if !flow.end.is_empty() {
            return self.after_flow();
        }
        // What the word belongs to: a new item, the last one's value, or its key.
        let item = flow.items.last_mut().filter(|item| item.value.is_none());
        match token.kind {
            Kind::Comma | Kind::ExplicitKey => match flow.items.last_mut() {
                Some(item) if item.separator.is_none() => item.start.push(token),
                _ => flow.items.push(Item::start(vec![token])),
            },
            Kind::MapValue => match item {
                None => flow.items.push(Item::keyed(Vec::new(), None, vec![token])),
                Some(item) => item.separator.get_or_insert_default().push(token),
            },
            Kind::Space | Kind::Comment | Kind::Newline | Kind::Anchor | Kind::Tag => match item {
                None => flow.items.push(Item::start(vec![token])),
                Some(item) => item
                    .separator
                    .as_mut()
                    .unwrap_or(&mut item.start)
                    .push(token),
            },
            kind if kind.is_flow_scalar() => {
                let scalar = Node::Scalar(Scalar { token, end: None });
                match item {
                    None => flow
                        .items
                        .push(Item::keyed(Vec::new(), Some(scalar), Vec::new())),
                    Some(item) if item.separator.is_some() => self.push(scalar),
                    Some(item) => {
                        item.key = Some(scalar);
                        item.separator = Some(Vec::new());
                    }
                }
                self.count_lines();
            }
            Kind::FlowMapEnd | Kind::FlowSequenceEnd => flow.end.push(token),
            _ => match self.block_value() {
                Some(value) => self.push(value),
                None => {
                    self.pop(None);
                    self.step();
                }
            },
        }
    }

    /// What follows a `]` or `}`.
    fn after_flow(&mut self) {
        let indent = self.stack.last().map_or(0, Node::indent);
        let parent = self
            .stack
            .len()
            .checked_sub(2)
            .and_then(|at| self.stack.get(at));
        let goes_on = match (self.kind, parent) {
            (Kind::MapValue, Some(Node::Map(map))) => map.indent == indent,
            (Kind::Newline, Some(Node::Map(map))) => {
                map.items.last().is_none_or(|item| item.separator.is_none())
            }
            _ => false,
        };
        if goes_on {
            self.pop(None);
            return self.step();
        }
        if self.kind != Kind::MapValue || matches!(parent, Some(Node::Flow(_))) {
            return self.line_end();
        }
        let Some(Node::Flow(flow)) = self.stack.last_mut() else {
            return;
        };
        fix_sequence_items(flow);
        let rest = flow.end.split_off(1);
        self.key_of_map(rest);
    }

    /// The value that starts with this word, if one does.
    fn block_value(&mut self) -> Option<Node> {
        let token = self.token();
        let (offset, indent) = (token.offset, token.indent);
        let first = |item| Collection {
            offset,
            indent,
            items: vec![item],
        };
        let parent = self.stack.last_mut()?;
        Some(match token.kind {
            kind if kind.is_flow_scalar() => {
                self.count_lines();
                Node::Scalar(Scalar { token, end: None })
            }
            Kind::BlockHeader => Node::Block(Box::new(Block {
                offset,
                indent,
                header: token,
                rest: Vec::new(),
                source: (0, 0),
            })),
            Kind::FlowMapStart | Kind::FlowSequenceStart => Node::Flow(Box::new(Flow {
                offset,
                indent,
                opening: token,
                items: Vec::new(),
                end: Vec::new(),
            })),
            Kind::SequenceItem => Node::Sequence(first(Item::start(vec![token]))),
            Kind::ExplicitKey => {
                self.on_key_line = true;
                let mut start = parent.first_key_start();
                start.push(token);
                Node::Map(first(Item {
                    start,
                    explicit: true,
                    ..Item::default()
                }))
            }
            Kind::MapValue => {
                self.on_key_line = true;
                let start = parent.first_key_start();
                Node::Map(first(Item::keyed(start, None, vec![token])))
            }
            _ => return None,
        })
    }

    fn document_end(&mut self) {
        if self.kind == Kind::DocumentMode {
            return;
        }
        let token = self.token();
        if let Some(top) = self.stack.last_mut() {
            top.push_end([token]);
        }
        if self.kind == Kind::Newline {
            self.pop(None);
        }
    }

    fn line_end(&mut self) {
        match self.kind {
            Kind::Comma
            | Kind::DocumentStart
            | Kind::DocumentEnd
            | Kind::FlowSequenceEnd
            | Kind::FlowMapEnd
            | Kind::MapValue => {
                self.pop(None);
                self.step();
            }
            kind => {
                let token = self.token();
                if let Some(top) = self.stack.last_mut() {
                    top.push_end([token]);
                }
                if kind == Kind::Newline {
                    self.on_key_line = false;
                    self.pop(None);
                }
            }
        }
    }
}

/// Where the second line break is of the empty lines at the end.
fn second_break(tokens: &[Token], indent: usize) -> Option<usize> {
    let mut breaks = (None, None);
    for (at, token) in tokens.iter().enumerate() {
        match (token.kind, breaks) {
            (Kind::Newline, (None, _)) => breaks.0 = Some(at),
            (Kind::Newline, (_, None)) => breaks.1 = Some(at),
            (Kind::Newline | Kind::Space, _) => {}
            (Kind::Comment, _) if token.indent <= indent => {}
            _ => breaks = (None, None),
        }
    }
    breaks.1
}

/// Puts a `:` where it belongs in a map. Returns the first item of the new map that it starts.
fn map_value(map: &mut Collection, token: Token, start: Vec<Token>, at_next: bool) -> Option<Item> {
    let item = map.items.last_mut()?;
    let has_value = item.value.is_some();
    if item.explicit {
        let Some(separator) = &mut item.separator else {
            if has(&item.start, Kind::Newline) {
                item.key = None;
                item.separator = Some(vec![token]);
                return None;
            }
            let start = split_key_start(&mut item.start);
            return Some(Item::keyed(start, None, vec![token]));
        };
        if has_value {
            map.items.push(Item::keyed(Vec::new(), None, vec![token]));
        } else if has(separator, Kind::MapValue) {
            return Some(Item::keyed(start, None, vec![token]));
        } else if item.key.as_ref().is_some_and(Node::is_flow) && !has(separator, Kind::Newline) {
            let mut separator = item.separator.take().unwrap_or_default();
            separator.push(token);
            let start = split_key_start(&mut item.start);
            return Some(Item::keyed(start, item.key.take(), separator));
        } else {
            separator.extend(start);
            separator.push(token);
        }
        return None;
    }
    let Some(separator) = &mut item.separator else {
        item.key = None;
        item.separator = Some(vec![token]);
        return None;
    };
    if has_value || at_next {
        map.items.push(Item::keyed(start, None, vec![token]));
    } else if has(separator, Kind::MapValue) {
        return Some(Item::keyed(Vec::new(), None, vec![token]));
    } else {
        separator.push(token);
    }
    None
}
