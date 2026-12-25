//! Reads values from what the parser arranged, and finds what is wrong with it. As
//! `compose/composer.js` and the files next to it do. Comments are not kept.

use std::{cell::Cell, collections::HashSet, sync::Arc};

use super::{
    Error,
    directives::Directives,
    parser::{Block, Collection, Document, Flow, Kind, Node, Parsed, Part, Scalar, Token},
    props::{Around, Next, Props},
    scalars, units,
};

/// A value with its name, before the names in it are resolved.
#[derive(Debug)]
pub struct Composed {
    pub anchor: Option<String>,
    pub value: Raw,
    /// Where it starts, where it ends, and where what follows it on its lines ends.
    range: (usize, usize, usize),
}

#[derive(Debug)]
pub enum Raw {
    /// Another value by its name. It points to that value once that is known.
    Alias(String, Cell<Option<usize>>),
    Null,
    Bool(bool),
    Number(f64),
    Text(Arc<str>),
    Map(Vec<(Composed, Option<Composed>)>),
    List(Vec<Composed>),
}

#[derive(Clone, Copy)]
pub struct Options {
    pub text_keys: bool,
    pub unique_keys: bool,
}

/// What is wrong, and where. Only the first thing is ever told.
struct Flaw {
    from: usize,
    to: usize,
    message: String,
}

pub struct Composer<'a> {
    text: &'a [u16],
    options: Options,
    first: Option<Flaw>,
    directives: Directives,
    at_key: bool,
    at_root: bool,
}

/// The value of the only document in the text, `None` for one without any.
pub fn compose(text: &[u16], parsed: Parsed, options: Options) -> Result<Option<Composed>, Error> {
    let mut composer = Composer {
        text,
        options,
        first: None,
        directives: Directives::default(),
        at_key: false,
        at_root: true,
    };
    let mut stream = Directives::default();
    // The document, and what was first wrong with it.
    let mut document: Option<(Composed, Option<Flaw>)> = None;
    let mut at_directives = false;
    for part in parsed.parts {
        match part {
            Part::Token(token) if token.kind == Kind::Directive => {
                let line = units::text(composer.source(&token));
                stream.add(&line, |by, message| {
                    composer.wrong(token.offset + by, token.end(), message);
                });
                at_directives = true;
            }
            Part::Token(_) => {}
            Part::Node(Node::Document(next)) => {
                composer.directives = stream.at_document();
                if composer.directives.is_old {
                    composer.wrong_at(next.offset, "YAML 1.1 is not supported");
                }
                let marked = next
                    .start
                    .iter()
                    .any(|token| token.kind == Kind::DocumentStart);
                let value = composer.document(&next);
                if at_directives && !marked {
                    let message = "Missing directives-end/doc-start indicator line";
                    composer.wrong_at(next.offset, message);
                }
                let own = composer.first.take();
                if let Some((_, first)) = document {
                    let several = Flaw {
                        from: next.offset,
                        to: value.range.2,
                        message: "Source contains multiple documents; please use \
                                  YAML.parseAllDocuments()"
                            .into(),
                    };
                    return Err(told(text, &parsed.lines, &first.unwrap_or(several)));
                }
                document = Some((value, own));
                at_directives = false;
            }
            Part::Node(Node::DocumentEnd(end)) => match &mut document {
                None => composer
                    .wrong_token(&end.token, "Unexpected doc-end without preceding document"),
                Some((_, first)) => {
                    let rest = end.end.as_deref().unwrap_or_default();
                    composer.after(rest, end.token.end(), true);
                    *first = first.take().or(composer.first.take());
                }
            },
            Part::Node(Node::Wrong(wrong)) => {
                let source = (wrong.offset, wrong.source);
                let source_text = composer.piece(wrong.source);
                let message = if source_text.is_empty() {
                    wrong.message
                } else {
                    let source_text = crate::js::json_text(&units::text(source_text));
                    format!("{}: {source_text}", wrong.message)
                };
                let length = source.1.1 - source.1.0;
                match &mut document {
                    Some((_, first)) if !at_directives => {
                        first.get_or_insert(Flaw {
                            from: source.0,
                            to: source.0 + length,
                            message,
                        });
                    }
                    _ => composer.wrong(source.0, source.0 + length, message),
                }
            }
            Part::Node(_) => composer.wrong_at(0, "Unsupported token"),
        }
    }
    let (value, first) = match document {
        Some((value, first)) => (Some(value), first.or(composer.first)),
        None => {
            if at_directives {
                composer.wrong_at(text.len(), "Missing directives-end indicator line");
            }
            (None, composer.first)
        }
    };
    match first {
        Some(first) => Err(told(text, &parsed.lines, &first)),
        None => Ok(value),
    }
}

/// The message with the line that is wrong, as `prettifyError` in `errors.js` writes it.
fn told(text: &[u16], lines: &[usize], flaw: &Flaw) -> Error {
    let place = |at: usize| {
        let line = lines.partition_point(|start| *start < at);
        if line == 0 || lines.get(line) == Some(&at) {
            return (line + 1, 1);
        }
        let start = lines.get(line - 1).copied().unwrap_or_default();
        (line, at - start + 1)
    };
    let piece = |line: usize| {
        let from = lines.get(line - 1).copied().unwrap_or_default();
        let to = lines.get(line).copied().unwrap_or(text.len());
        text.get(from.min(text.len())..to.min(text.len()))
            .unwrap_or_default()
    };
    let (line, column) = place(flaw.from);
    let end = place(flaw.to);
    let mut message = format!("{} at line {line}, column {column}", flaw.message);
    let mut before = column - 1;
    let mut shown = piece(line);
    while let [rest @ .., units::BREAK | units::RETURN] = shown {
        shown = rest;
    }
    let mut shown = shown.to_vec();
    let ellipsis = units::unit('…');
    // At most 80 characters, with the place near the middle.
    if before >= 60 && shown.len() > 80 {
        let cut = (before - 39).min(shown.len() - 79);
        shown = std::iter::once(ellipsis)
            .chain(shown.into_iter().skip(cut))
            .collect();
        before = before + 1 - cut;
    }
    if shown.len() > 80 {
        shown.truncate(79);
        shown.push(ellipsis);
    }
    let is_blank = |units: &[u16]| units.iter().all(|one| *one == units::SPACE);
    if line > 1 && is_blank(shown.get(..before).unwrap_or(&shown)) {
        let mut previous = piece(line - 1).to_vec();
        if previous.len() > 80 {
            previous.truncate(79);
            previous.extend([ellipsis, units::BREAK]);
        }
        previous.extend(shown);
        shown = previous;
    }
    if !is_blank(&shown) {
        let mut count = 1;
        if end.0 == line && end.1 > column {
            count = (end.1 - column).min(80_usize.saturating_sub(before)).max(1);
        }
        message.push_str(&format!(
            ":\n\n{}\n{}{}\n",
            units::text(&shown),
            " ".repeat(before),
            "^".repeat(count)
        ));
    }
    Error::Invalid(message)
}

impl<'a> Composer<'a> {
    fn wrong(&mut self, from: usize, to: usize, message: impl Into<String>) {
        if self.first.is_none() {
            self.first = Some(Flaw {
                from,
                to,
                message: message.into(),
            });
        }
    }

    pub fn wrong_at(&mut self, at: usize, message: impl Into<String>) {
        self.wrong(at, at + 1, message);
    }

    pub fn wrong_token(&mut self, token: &Token, message: impl Into<String>) {
        self.wrong(token.offset, token.end(), message);
    }

    fn wrong_node(&mut self, node: &Node, message: impl Into<String>) {
        let (offset, length) = match node {
            Node::Scalar(scalar) | Node::DocumentEnd(scalar) => {
                (scalar.token.offset, scalar.token.len())
            }
            Node::Block(block) => (block.offset, block.source.1 - block.source.0),
            Node::Wrong(wrong) => (wrong.offset, wrong.source.1 - wrong.source.0),
            Node::Map(one) | Node::Sequence(one) => (one.offset, 1),
            Node::Flow(flow) => (flow.offset, 1),
            Node::Document(document) => (document.offset, 1),
        };
        self.wrong(offset, offset + length, message);
    }

    fn piece(&self, source: (usize, usize)) -> &'a [u16] {
        self.text.get(source.0..source.1).unwrap_or_default()
    }

    pub fn source(&self, token: &Token) -> &'a [u16] {
        self.piece(token.source)
    }

    pub fn text(&self, token: &Token) -> String {
        units::text(self.source(token))
    }

    fn document(&mut self, document: &Document) -> Composed {
        self.at_key = false;
        self.at_root = true;
        let value = document.value.as_ref();
        let props = self.props(
            &document.start,
            Around {
                flow: None,
                indicator: Kind::DocumentStart,
                next: Next::of(value, document.end.as_deref()),
                offset: document.offset,
                parent_indent: 0,
                starts_on_new_line: true,
            },
        );
        if props.found.is_some()
            && matches!(value, Some(Node::Map(_) | Node::Sequence(_)))
            && !props.has_line_break
        {
            let message = "Block collection cannot start on same line with directives-end marker";
            self.wrong_at(props.end, message);
        }
        let read = match value {
            Some(value) => self.node(value, &props),
            None => self.empty(props.end, &document.start, &props),
        };
        let end = document.end.as_deref().unwrap_or_default();
        self.after(end, read.range.2, false);
        read
    }

    fn node(&mut self, node: &Node, props: &Props) -> Composed {
        let at_key = self.at_key;
        let mut read = match node {
            Node::Scalar(scalar) if scalar.token.kind == Kind::Alias => {
                let read = self.alias(scalar);
                if props.anchor.is_some() || props.tag.is_some() {
                    let message = "An alias node must not specify any properties";
                    self.wrong_token(&scalar.token, message);
                }
                read
            }
            Node::Scalar(scalar) => self.scalar(scalar, props.tag),
            Node::Block(block) => self.block(block, props.tag),
            Node::Map(_) | Node::Sequence(_) | Node::Flow(_) => self.collection(node, props),
            Node::Wrong(wrong) => {
                self.wrong_node(node, wrong.message.clone());
                self.empty(wrong.offset, &[], props)
            }
            Node::Document(_) | Node::DocumentEnd(_) => self.empty(0, &[], props),
        };
        self.named(&mut read, props);
        if at_key
            && self.options.text_keys
            && (!matches!(read.value, Raw::Text(_)) || !self.is_text_tag(props.tag, node))
        {
            let message = "With stringKeys, all keys must be strings";
            match props.tag {
                Some(tag) => self.wrong_token(&tag, message),
                None => self.wrong_node(node, message),
            }
        }
        read
    }

    /// Whether a key has no tag, or that of text.
    fn is_text_tag(&mut self, tag: Option<Token>, node: &Node) -> bool {
        let Some(tag) = tag else {
            return true;
        };
        let tag = self.directives.tag_name(&self.text(&tag)).ok().flatten();
        let is_value = matches!(node, Node::Scalar(_) | Node::Block(_));
        !is_value || tag.is_none_or(|tag| tag == scalars::TEXT)
    }

    fn named(&mut self, read: &mut Composed, props: &Props) {
        let Some(anchor) = props.anchor else {
            return;
        };
        if matches!(read.value, Raw::Alias(..)) {
            return;
        }
        let name = units::text(self.source(&anchor).get(1..).unwrap_or_default());
        if name.is_empty() {
            self.wrong_token(&anchor, "Anchor cannot be an empty string");
            return;
        }
        read.anchor = Some(name);
    }

    fn alias(&mut self, scalar: &Scalar) -> Composed {
        let token = scalar.token;
        let name = units::text(self.source(&token).get(1..).unwrap_or_default());
        if name.is_empty() {
            self.wrong_at(token.offset, "Alias cannot be an empty string");
        }
        let rest = scalar.end.as_deref().unwrap_or_default();
        let end = self.after(rest, token.end(), true);
        Composed {
            anchor: None,
            value: Raw::Alias(name, Cell::new(None)),
            range: (token.offset, token.end(), end),
        }
    }

    fn scalar(&mut self, scalar: &Scalar, tag: Option<Token>) -> Composed {
        let token = scalar.token;
        let source = self.source(&token);
        let mut wrong = |by: usize, message: String| self.wrong_at(token.offset + by, message);
        let value = match token.kind {
            Kind::SingleQuoted => scalars::single_quoted(source, &mut wrong),
            Kind::DoubleQuoted => scalars::double_quoted(source, &mut wrong),
            _ => scalars::plain(source, &mut wrong),
        };
        let rest = scalar.end.as_deref().unwrap_or_default();
        let end = self.after(rest, token.end(), true);
        let value = self.tagged(&value, token.kind == Kind::Scalar, tag);
        Composed {
            anchor: None,
            value,
            range: (token.offset, token.end(), end),
        }
    }

    fn block(&mut self, block: &Block, tag: Option<Token>) -> Composed {
        let (value, end) = self.block_text(block);
        let value = self.tagged(&value, false, tag);
        Composed {
            anchor: None,
            value,
            range: (block.offset, end, end),
        }
    }

    /// What a piece of text means, by its tag or by how it looks.
    fn tagged(&mut self, value: &[u16], is_plain: bool, tag: Option<Token>) -> Raw {
        let name = tag.and_then(|tag| self.tag_name(&tag));
        let text = units::text(value);
        if self.options.text_keys && self.at_key {
            return Raw::Text(text.into());
        }
        let Some((name, tag)) = name.zip(tag) else {
            return if is_plain {
                scalars::meaning(&text).unwrap_or_else(|| Raw::Text(text.into()))
            } else {
                Raw::Text(text.into())
            };
        };
        if scalars::NOT_READ.contains(&name.as_str()) {
            self.wrong_token(&tag, format!("Unsupported tag: {name}"));
        }
        scalars::meaning_as(&name, &text).unwrap_or_else(|| Raw::Text(text.into()))
    }

    fn tag_name(&mut self, tag: &Token) -> Option<String> {
        let (name, message) = match self.directives.tag_name(&self.text(tag)) {
            Ok(name) => (name, None),
            Err((name, message)) => (name, Some(message)),
        };
        if let Some(message) = message {
            self.wrong_token(tag, message);
        }
        name
    }

    /// A value that is not there.
    fn empty(&mut self, offset: usize, before: &[Token], props: &Props) -> Composed {
        let mut at = offset;
        for (index, token) in before.iter().enumerate().rev() {
            if matches!(token.kind, Kind::Space | Kind::Comment | Kind::Newline) {
                at -= token.len().min(at);
                continue;
            }
            // Right after the last word, and the space that follows that.
            let spaces = before.iter().skip(index + 1);
            let spaces = spaces.take_while(|token| token.kind == Kind::Space);
            at += spaces.map(Token::len).sum::<usize>();
            break;
        }
        let value = self.tagged(&[], true, props.tag);
        let end = if props.comment > 0 { props.end } else { at };
        let mut read = Composed {
            anchor: None,
            value,
            range: (at, at, end),
        };
        self.named(&mut read, props);
        read
    }

    fn collection(&mut self, node: &Node, props: &Props) -> Composed {
        let name = props.tag.and_then(|tag| self.tag_name(&tag));
        if matches!(node, Node::Sequence(_)) {
            let last = match (props.anchor, props.tag) {
                (Some(anchor), Some(tag)) if anchor.offset <= tag.offset => Some(tag),
                (anchor, tag) => anchor.or(tag),
            };
            if let Some(last) = last
                && props
                    .break_after
                    .is_none_or(|after| after.offset < last.offset)
            {
                self.wrong_token(&last, "Missing newline after block sequence props");
            }
        }
        if let Some((name, tag)) = name.zip(props.tag) {
            let is_map = match node {
                Node::Flow(flow) => flow.opening.kind == Kind::FlowMapStart,
                _ => matches!(node, Node::Map(_)),
            };
            let refused = if is_map {
                scalars::NOT_READ_MAPS
            } else {
                scalars::NOT_READ_LISTS
            };
            if refused.contains(&name.as_str()) {
                self.wrong_token(&tag, format!("Unsupported tag: {name}"));
            }
        }
        match node {
            Node::Map(map) => self.map(map),
            Node::Sequence(sequence) => self.sequence(sequence),
            Node::Flow(flow) => self.flow(flow),
            _ => self.empty(props.end, &[], props),
        }
    }

    fn map(&mut self, map: &Collection) -> Composed {
        const SAME_COLUMN: &str = "All mapping items must start at the same column";
        self.at_root = false;
        let mut entries = Vec::with_capacity(map.items.len());
        let mut keys = Keys::new(self.options);
        let mut offset = map.offset;
        let mut comment_end = None;
        for item in &map.items {
            let separator = item.separator.as_deref();
            let (key, value) = (item.key.as_ref(), item.value.as_ref());
            let key_props = self.props(
                &item.start,
                Around {
                    flow: None,
                    indicator: Kind::ExplicitKey,
                    next: Next::of(key, separator),
                    offset,
                    parent_indent: map.indent,
                    starts_on_new_line: true,
                },
            );
            match key_props.found {
                None => {
                    match key {
                        Some(Node::Sequence(_)) => self.wrong_at(
                            offset,
                            "A block sequence may not be used as an implicit map key",
                        ),
                        Some(key) if own_indent(key).is_some_and(|own| own != map.indent) => {
                            self.wrong_at(offset, SAME_COLUMN);
                        }
                        _ => {}
                    }
                    if key_props.anchor.is_none() && key_props.tag.is_none() && separator.is_none()
                    {
                        comment_end = Some(key_props.end);
                        continue;
                    }
                    if key_props.break_after.is_some() || self.has_line_break(key) {
                        let message = "Implicit keys need to be on a single line";
                        match (key, item.start.last()) {
                            (Some(key), _) => self.wrong_node(key, message),
                            (None, Some(last)) => self.wrong_token(last, message),
                            (None, None) => {}
                        }
                    }
                }
                Some(found) if found.indent != map.indent => self.wrong_at(offset, SAME_COLUMN),
                Some(_) => {}
            }
            self.at_key = true;
            let read_key = match key {
                Some(key) => self.node(key, &key_props),
                None => self.empty(key_props.end, &item.start, &key_props),
            };
            self.at_key = false;
            if keys.has(&read_key) {
                self.wrong_at(key_props.end, "Map keys must be unique");
            }
            let value_props = self.props(
                separator.unwrap_or_default(),
                Around {
                    flow: None,
                    indicator: Kind::MapValue,
                    next: Next::of(value, None),
                    offset: read_key.range.2,
                    parent_indent: map.indent,
                    starts_on_new_line: matches!(key, None | Some(Node::Block(_))),
                },
            );
            offset = value_props.end;
            let Some(found) = value_props.found else {
                if key_props.found.is_none() {
                    let (from, to, _) = read_key.range;
                    self.wrong(
                        from,
                        to,
                        "Implicit map keys need to be followed by map values",
                    );
                }
                entries.push((read_key, None));
                continue;
            };
            if key_props.found.is_none() {
                if matches!(value, Some(Node::Map(_))) && !value_props.has_line_break {
                    let message = "Nested mappings are not allowed in compact mappings";
                    self.wrong_at(offset, message);
                }
                if key_props.start + 1024 < found.offset {
                    let (from, to, _) = read_key.range;
                    let message = "The : indicator must be at most 1024 chars after the start of \
                                   an implicit block mapping key";
                    self.wrong(from, to, message);
                }
            }
            let read = match value {
                Some(value) => self.node(value, &value_props),
                None => self.empty(offset, separator.unwrap_or_default(), &value_props),
            };
            offset = read.range.2;
            entries.push((read_key, Some(read)));
        }
        if let Some(end) = comment_end
            && end > 0
            && end < offset
        {
            self.wrong_at(end, "Map comment with trailing content");
        }
        Composed {
            anchor: None,
            value: Raw::Map(entries),
            range: (map.offset, offset, comment_end.unwrap_or(offset)),
        }
    }

    fn sequence(&mut self, sequence: &Collection) -> Composed {
        self.at_root = false;
        self.at_key = false;
        let mut items = Vec::with_capacity(sequence.items.len());
        let mut offset = sequence.offset;
        let mut comment_end = None;
        for item in &sequence.items {
            let value = item.value.as_ref();
            let props = self.props(
                &item.start,
                Around {
                    flow: None,
                    indicator: Kind::SequenceItem,
                    next: Next::of(value, None),
                    offset,
                    parent_indent: sequence.indent,
                    starts_on_new_line: true,
                },
            );
            if props.found.is_none() {
                if props.anchor.is_none() && props.tag.is_none() && value.is_none() {
                    comment_end = Some(props.end);
                    continue;
                }
                if matches!(value, Some(Node::Sequence(_))) {
                    let message = "All sequence items must start at the same column";
                    self.wrong_at(props.end, message);
                } else {
                    self.wrong_at(offset, "Sequence item without - indicator");
                }
            }
            let read = match value {
                Some(value) => self.node(value, &props),
                None => self.empty(props.end, &item.start, &props),
            };
            offset = read.range.2;
            items.push(read);
        }
        Composed {
            anchor: None,
            value: Raw::List(items),
            range: (sequence.offset, offset, comment_end.unwrap_or(offset)),
        }
    }

    fn flow(&mut self, flow: &Flow) -> Composed {
        const IN_FLOW: &str = "Block collections are not allowed within flow collections";
        const ONE_LINE: &str = "Implicit keys of flow sequence pairs need to be on a single line";
        let is_map = flow.opening.kind == Kind::FlowMapStart;
        let name = if is_map { "flow map" } else { "flow sequence" };
        let was_root = std::mem::take(&mut self.at_root);
        self.at_key = false;
        let mut entries = Vec::new();
        let mut items = Vec::new();
        let mut keys = Keys::new(self.options);
        let mut offset = flow.offset + flow.opening.len();
        for (index, item) in flow.items.iter().enumerate() {
            let separator = item.separator.as_deref();
            let (key, value) = (item.key.as_ref(), item.value.as_ref());
            let mut props = self.props(
                &item.start,
                Around {
                    flow: Some(name),
                    indicator: Kind::ExplicitKey,
                    next: Next::of(key, separator),
                    offset,
                    parent_indent: flow.indent,
                    starts_on_new_line: false,
                },
            );
            if props.found.is_none() {
                if props.anchor.is_none()
                    && props.tag.is_none()
                    && separator.is_none()
                    && value.is_none()
                {
                    match props.comma {
                        Some(comma) if index == 0 => {
                            self.wrong_token(&comma, format!("Unexpected , in {name}"));
                        }
                        _ if index + 1 < flow.items.len() => {
                            self.wrong_at(props.start, format!("Unexpected empty item in {name}"));
                        }
                        _ => {}
                    }
                    offset = props.end;
                    continue;
                }
                if !is_map
                    && let Some(key) = key
                    && self.has_line_break(Some(key))
                {
                    self.wrong_node(key, ONE_LINE);
                }
            }
            match props.comma {
                Some(comma) if index == 0 => {
                    self.wrong_token(&comma, format!("Unexpected , in {name}"));
                }
                None if index > 0 => {
                    self.wrong_at(props.start, format!("Missing , between {name} items"));
                }
                _ => {}
            }
            if index > 0 && props.comment > 0 {
                // A comment right after the comma belongs to the item before it.
                let first = item
                    .start
                    .iter()
                    .find(|token| !matches!(token.kind, Kind::Comma | Kind::Space));
                if let Some(first) = first
                    && first.kind == Kind::Comment
                    && first.len() > 1
                {
                    props.comment = props.comment.saturating_sub(first.len());
                }
            }
            if !is_map && separator.is_none() && props.found.is_none() {
                let read = match value {
                    Some(value) => self.node(value, &props),
                    None => self.empty(props.end, &[], &props),
                };
                offset = read.range.2;
                if is_block(value) {
                    self.wrong(read.range.0, read.range.1, IN_FLOW);
                }
                items.push(read);
                continue;
            }
            self.at_key = true;
            let read_key = match key {
                Some(key) => self.node(key, &props),
                None => self.empty(props.end, &item.start, &props),
            };
            if is_block(key) {
                self.wrong(read_key.range.0, read_key.range.1, IN_FLOW);
            }
            self.at_key = false;
            let value_props = self.props(
                separator.unwrap_or_default(),
                Around {
                    flow: Some(name),
                    indicator: Kind::MapValue,
                    next: Next::of(value, None),
                    offset: read_key.range.2,
                    parent_indent: flow.indent,
                    starts_on_new_line: false,
                },
            );
            if let Some(found) = value_props.found {
                if !is_map && props.found.is_none() {
                    let broken = separator
                        .unwrap_or_default()
                        .iter()
                        .take_while(|token| **token != found)
                        .find(|token| token.kind == Kind::Newline);
                    if let Some(broken) = broken {
                        self.wrong_token(broken, ONE_LINE);
                    }
                    if props.start + 1024 < found.offset {
                        let message = "The : indicator must be at most 1024 chars after the start \
                                       of an implicit flow sequence key";
                        self.wrong_token(&found, message);
                    }
                }
            } else if let Some(value) = value {
                if self.starts_with_colon(value) {
                    self.wrong_node(value, format!("Missing space after : in {name}"));
                } else {
                    let message = format!("Missing , or : between {name} items");
                    self.wrong_at(value_props.start, message);
                }
            }
            let read = match value {
                Some(value) => Some(self.node(value, &value_props)),
                None if value_props.found.is_some() => {
                    let before = separator.unwrap_or_default();
                    Some(self.empty(value_props.end, before, &value_props))
                }
                None => None,
            };
            if let Some(read) = &read
                && is_block(value)
            {
                self.wrong(read.range.0, read.range.1, IN_FLOW);
            }
            offset = read.as_ref().map_or(value_props.end, |read| read.range.2);
            if is_map {
                if keys.has(&read_key) {
                    self.wrong_at(props.end, "Map keys must be unique");
                }
                entries.push((read_key, read));
            } else {
                let ends = read.as_ref().unwrap_or(&read_key).range;
                let range = (read_key.range.0, ends.1, ends.2);
                items.push(Composed {
                    anchor: None,
                    value: Raw::Map(vec![(read_key, read)]),
                    range,
                });
            }
        }
        let (closes, close) = if is_map {
            (Kind::FlowMapEnd, '}')
        } else {
            (Kind::FlowSequenceEnd, ']')
        };
        let mut rest = flow.end.as_slice();
        let mut close_end = offset;
        match flow.end.split_first() {
            Some((first, after)) if first.kind == closes => {
                close_end = first.end();
                rest = after;
            }
            first => {
                let name = if is_map { "Flow map" } else { "Flow sequence" };
                let message = if was_root {
                    format!("{name} must end with a {close}")
                } else {
                    format!(
                        "{name} in block collection must be sufficiently indented and end with a \
                         {close}"
                    )
                };
                self.wrong_at(offset, message);
                if let Some((first, after)) = first
                    && first.len() == 1
                {
                    rest = after;
                }
            }
        }
        let end = if rest.is_empty() {
            close_end
        } else {
            self.after(rest, close_end, true)
        };
        Composed {
            anchor: None,
            value: if is_map {
                Raw::Map(entries)
            } else {
                Raw::List(items)
            },
            range: (flow.offset, close_end, end),
        }
    }

    fn has_line_break(&self, key: Option<&Node>) -> bool {
        let breaks = |tokens: Option<&[Token]>| {
            let mut tokens = tokens.unwrap_or_default().iter();
            tokens.any(|token| token.kind == Kind::Newline)
        };
        match key {
            None => false,
            Some(Node::Scalar(scalar)) => {
                units::contains(self.source(&scalar.token), units::BREAK)
                    || breaks(scalar.end.as_deref())
            }
            Some(Node::Flow(flow)) => flow.items.iter().any(|item| {
                breaks(Some(&item.start))
                    || breaks(item.separator.as_deref())
                    || self.has_line_break(item.key.as_ref())
                    || self.has_line_break(item.value.as_ref())
            }),
            Some(_) => true,
        }
    }

    fn starts_with_colon(&self, value: &Node) -> bool {
        let source = match value {
            Node::Scalar(scalar) => scalar.token.source,
            Node::Block(block) => block.source,
            Node::Wrong(wrong) => wrong.source,
            _ => return false,
        };
        self.piece(source).first() == Some(&units::unit(':'))
    }

    /// The text of a `|` or `>` block, and where the block ends.
    fn block_text(&mut self, block: &Block) -> (Vec<u16>, usize) {
        let mut length = block.header.len();
        let header = self.text(&block.header);
        let folds = header.starts_with('>');
        let mut indent = 0;
        let mut chomp = None;
        let mut extra = None;
        for (at, letter) in header.chars().enumerate().skip(1) {
            match (letter, letter.to_digit(10)) {
                ('-' | '+', _) if chomp.is_none() => chomp = Some(letter),
                (_, Some(digit @ 1..)) if indent == 0 => indent = digit as usize,
                _ => {
                    extra.get_or_insert(block.offset + at);
                }
            }
        }
        if let Some(extra) = extra {
            let message = format!("Block scalar header includes extra characters: {header}");
            self.wrong_at(extra, message);
        }
        let mut has_space = false;
        for token in &block.rest {
            match token.kind {
                Kind::Space => has_space = true,
                Kind::Newline => {}
                Kind::Comment => {
                    if !has_space {
                        let message = "Comments must be separated from other tokens by white space \
                                       characters";
                        self.wrong_token(token, message);
                    }
                }
                _ => {
                    let message = format!("Not a YAML token: {}", self.text(token));
                    self.wrong_token(token, message);
                }
            }
            length += token.len();
        }
        let start = block.offset;
        let source = self.piece(block.source);
        let end = start + length + source.len();
        let offset = start + length;
        let header = scalars::Header {
            folds,
            indent,
            parent_indent: block.indent,
            chomp,
            at_root: self.at_root,
        };
        let text = scalars::block(source, &header, &mut |by, message| {
            self.wrong_at(offset + by, message);
        });
        (text, end)
    }
}

/// The indentation of a key, when it has one.
fn own_indent(key: &Node) -> Option<usize> {
    match key {
        Node::Scalar(scalar) => Some(scalar.token.indent),
        Node::Block(block) => Some(block.indent),
        Node::Map(one) | Node::Sequence(one) => Some(one.indent),
        Node::Flow(flow) => Some(flow.indent),
        Node::Wrong(_) | Node::Document(_) | Node::DocumentEnd(_) => None,
    }
}

fn is_block(node: Option<&Node>) -> bool {
    matches!(node, Some(Node::Map(_) | Node::Sequence(_)))
}

/// The keys of a map so far, when each may be there once.
struct Keys(Option<HashSet<Key>>);

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Null,
    Bool(bool),
    Number(u64),
    Text(Arc<str>),
}

impl Keys {
    fn new(options: Options) -> Self {
        Self(options.unique_keys.then(HashSet::new))
    }

    /// Whether the key was there, and notes it.
    fn has(&mut self, key: &Composed) -> bool {
        let Some(keys) = &mut self.0 else {
            return false;
        };
        let key = match &key.value {
            Raw::Null => Key::Null,
            Raw::Bool(value) => Key::Bool(*value),
            Raw::Number(value) if value.is_nan() => return false,
            // Adding zero makes a negative zero equal to the other.
            Raw::Number(value) => Key::Number((value + 0.0).to_bits()),
            Raw::Text(value) => Key::Text(value.clone()),
            Raw::Alias(..) | Raw::Map(_) | Raw::List(_) => return false,
        };
        !keys.insert(key)
    }
}
