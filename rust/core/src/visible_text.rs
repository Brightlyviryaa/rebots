//! Markdown as the text a reader of the page would select, for replies that quote or name a message.
//! Mirrors `visibleTextFromMarkdown` in `packages/core/src/messages/message-quote.ts`, which goes
//! through HTML: what a tree of elements would say is worked out here without building one.

use std::borrow::Cow;
use std::collections::HashMap;

use markdown::ParseOptions;
use markdown::mdast::Node;

use crate::markdown::decode_entities;
use crate::messages::links::label;
use crate::patterns::Pattern;

/// Deeper than people write. The deepest text that can be laid out has to fit the stack.
const DEEPEST: usize = 100;
/// More than long texts hold. Each may have to be tried with every one before it.
const MOST_MARKS: usize = 10_000;
/// Likewise: what holds each line may be looked at again for every line before it.
const MOST_LINES: usize = 5_000;

/// Source that nests too deeply or holds too many marks or lines to lay out in good time is given
/// back as it was written.
pub fn visible_text(source: &str) -> String {
    laid_out(source, false)
}

/// The same, with addresses as short as the apps show them.
pub fn shown_text(source: &str) -> String {
    laid_out(source, true)
}

fn laid_out(source: &str, short: bool) -> String {
    let marks = source.bytes().filter(|byte| b"*_~[".contains(byte));
    let mut lines = source.split(['\n', '\r']);
    if marks.count() > MOST_MARKS
        || lines.clone().count() > MOST_LINES
        || lines.any(starts_too_deep)
    {
        return source.to_owned();
    }
    let laid_out = std::panic::catch_unwind(|| {
        let mut tree = markdown::to_mdast(source, &ParseOptions::gfm()).ok()?;
        if short {
            shorten(&mut tree);
        }
        let text = (depth(&tree) <= DEEPEST).then(|| Page::of(&tree).text(&tree));
        take_apart(tree);
        text
    });
    laid_out.ok().flatten().unwrap_or_else(|| source.to_owned())
}

/// Whether the line opens more quotes and list items than can be laid out.
fn starts_too_deep(line: &str) -> bool {
    let after =
        |c: char| !matches!(c, '>' | '-' | '+' | '*' | '.' | ')' | '0'..='9') && !is_blank(c);
    let start = line.split(after).next().unwrap_or_default().as_bytes();
    let items = start
        .windows(2)
        .filter(|pair| matches!(pair, [b'-' | b'+' | b'*' | b'.' | b')', b' ' | b'\t']));
    let quotes = start.iter().filter(|byte| **byte == b'>');
    quotes.count() + items.count() > DEEPEST
}

/// Gives addresses that stand for themselves the label the apps show.
fn shorten(tree: &mut Node) {
    let mut left = vec![tree];
    while let Some(node) = left.pop() {
        if let Node::Link(link) = node
            && let [Node::Text(text)] = link.children.as_mut_slice()
        {
            text.value = label(&text.value, &link.url).into_owned();
        } else if let Some(children) = node.children_mut() {
            left.extend(children);
        }
    }
}

/// Without recursion, like `take_apart`: what is asked is whether recursion is safe.
fn depth(tree: &Node) -> usize {
    let mut deepest = 0;
    let mut left = vec![(tree, 1)];
    while let Some((node, depth)) = left.pop() {
        deepest = deepest.max(depth);
        left.extend(children(node).iter().map(|child| (child, depth + 1)));
    }
    deepest
}

/// Dropping a tree drops what it holds inside of that, however deep.
fn take_apart(tree: Node) {
    let mut left = vec![tree];
    while let Some(mut node) = left.pop() {
        if let Some(children) = node.children_mut() {
            left.append(children);
        }
    }
}

fn children(node: &Node) -> &[Node] {
    node.children().map_or(&[], Vec::as_slice)
}

/// An element as far as the text it shows depends on it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Paragraph,
    Block,
    Inline,
    Break,
    Preformatted,
    Table,
    RowGroup,
    Row,
    Cell,
}

impl Tag {
    fn is_table_part(self) -> bool {
        matches!(self, Self::RowGroup | Self::Row | Self::Cell)
    }

    fn holds_table_parts(self) -> bool {
        matches!(self, Self::Table | Self::RowGroup | Self::Row)
    }
}

enum Html<'a> {
    Text(Cow<'a, str>),
    Element(Tag, Vec<Html<'a>>),
}

impl Html<'_> {
    fn is(&self, tag: Tag) -> bool {
        matches!(self, Self::Element(own, _) if *own == tag)
    }
}

/// What the page's footnotes are, and which were referred to in what order and how often.
#[derive(Default)]
struct Page<'a> {
    footnotes: HashMap<String, &'a Node>,
    order: Vec<String>,
    counts: HashMap<String, usize>,
}

impl<'a> Page<'a> {
    fn of(tree: &'a Node) -> Self {
        let mut page = Self::default();
        let mut left = vec![tree];
        while let Some(node) = left.pop() {
            if let Node::FootnoteDefinition(definition) = node {
                let id = definition.identifier.to_uppercase();
                page.footnotes.entry(id).or_insert(node);
            }
            left.extend(children(node).iter().rev());
        }
        page
    }

    fn text(mut self, tree: &'a Node) -> String {
        let mut content = lines(self.all(tree, false), false);
        content.extend(self.footer());
        let mut items = Vec::new();
        collect_all(&content, None, false, None, &mut items);
        joined(&items)
    }

    fn all(&mut self, parent: &'a Node, in_cell: bool) -> Vec<Html<'a>> {
        let mut out = Vec::new();
        let mut after_break = false;
        for node in children(parent) {
            let first = out.len();
            self.one(node, in_cell, &mut out);
            if after_break && out.len() == first + 1 {
                let start = match out.last_mut() {
                    Some(Html::Element(_, content)) => content.first_mut(),
                    made => made,
                };
                if let Some(Html::Text(text)) = start {
                    let trimmed = text.trim_start_matches(is_blank);
                    if trimmed.len() < text.len() {
                        *text = Cow::Owned(trimmed.to_owned());
                    }
                }
            }
            after_break = matches!(node, Node::Break(_));
        }
        out
    }

    fn one(&mut self, node: &'a Node, in_cell: bool, out: &mut Vec<Html<'a>>) {
        let made = match node {
            Node::Text(text) => Html::Text(trimmed_lines(&text.value)),
            Node::Html(html) => match in_cell.then(|| dropped_html(&html.value)).flatten() {
                Some(text) => Html::Text(Cow::Owned(trimmed_lines(&text).into_owned())),
                None => return,
            },
            Node::InlineCode(code) => {
                let line = code.value.replace("\r\n", " ").replace(['\n', '\r'], " ");
                Html::Element(Tag::Inline, vec![Html::Text(Cow::Owned(line))])
            }
            Node::Code(code) => {
                let end = if code.value.is_empty() { "" } else { "\n" };
                let text = Html::Text(Cow::Owned(format!("{}{end}", code.value)));
                Html::Element(
                    Tag::Preformatted,
                    vec![Html::Element(Tag::Inline, vec![text])],
                )
            }
            Node::Break(_) => {
                out.push(Html::Element(Tag::Break, Vec::new()));
                Html::Text(Cow::Borrowed("\n"))
            }
            Node::Image(_) | Node::ImageReference(_) => Html::Element(Tag::Inline, Vec::new()),
            Node::ThematicBreak(_) => Html::Element(Tag::Block, Vec::new()),
            Node::FootnoteReference(reference) => {
                let id = reference.identifier.to_uppercase();
                let place = self.order.iter().position(|known| *known == id);
                let place = place.unwrap_or_else(|| {
                    self.order.push(id.clone());
                    self.order.len() - 1
                });
                *self.counts.entry(id).or_default() += 1;
                let number = Html::Text(Cow::Owned((place + 1).to_string()));
                Html::Element(Tag::Inline, vec![Html::Element(Tag::Inline, vec![number])])
            }
            Node::Paragraph(_) => Html::Element(Tag::Paragraph, self.all(node, in_cell)),
            Node::Heading(_) => Html::Element(Tag::Block, self.all(node, in_cell)),
            Node::Blockquote(_) => Html::Element(Tag::Block, lines(self.all(node, in_cell), true)),
            Node::List(list) => {
                let loose = list.spread || list.children.iter().any(is_loose);
                let items = list
                    .children
                    .iter()
                    .map(|item| self.item(item, loose, in_cell));
                let items = items.collect();
                Html::Element(Tag::Block, lines(items, true))
            }
            Node::Table(table) => self.table(table),
            Node::Emphasis(_)
            | Node::Strong(_)
            | Node::Delete(_)
            | Node::Link(_)
            | Node::LinkReference(_) => Html::Element(Tag::Inline, self.all(node, in_cell)),
            _ => return,
        };
        out.push(made);
    }

    fn item(&mut self, node: &'a Node, loose: bool, in_cell: bool) -> Html<'a> {
        let mut made = self.all(node, in_cell);
        if matches!(node, Node::ListItem(item) if item.checked.is_some()) {
            if !made.first().is_some_and(|head| head.is(Tag::Paragraph)) {
                made.insert(0, Html::Element(Tag::Paragraph, Vec::new()));
            }
            if let Some(Html::Element(_, content)) = made.first_mut() {
                if !content.is_empty() {
                    content.insert(0, Html::Text(Cow::Borrowed(" ")));
                }
                content.insert(0, Html::Element(Tag::Inline, Vec::new()));
            }
        }
        let line = || Html::Text(Cow::Borrowed("\n"));
        let last = made.last().map(|last| last.is(Tag::Paragraph));
        let mut content = Vec::new();
        for (index, child) in made.into_iter().enumerate() {
            if loose || index != 0 || !child.is(Tag::Paragraph) {
                content.push(line());
            }
            match child {
                Html::Element(Tag::Paragraph, inside) if !loose => content.extend(inside),
                child => content.push(child),
            }
        }
        if last.is_some_and(|paragraph| loose || !paragraph) {
            content.push(line());
        }
        Html::Element(Tag::Block, content)
    }

    fn table(&mut self, table: &'a markdown::mdast::Table) -> Html<'a> {
        let mut rows = table.children.iter().map(|row| {
            let cells = children(row);
            // A row shorter than the table is filled up, and what is longer is cut.
            let cells = (0..table.align.len()).map(|column| {
                let content = cells.get(column).map(|cell| self.all(cell, true));
                Html::Element(Tag::Cell, content.unwrap_or_default())
            });
            Html::Element(Tag::Row, lines(cells.collect(), true))
        });
        let mut groups = Vec::new();
        if let Some(head) = rows.next() {
            groups.push(Html::Element(Tag::RowGroup, lines(vec![head], true)));
        }
        let body: Vec<_> = rows.collect();
        if !body.is_empty() {
            groups.push(Html::Element(Tag::RowGroup, lines(body, true)));
        }
        Html::Element(Tag::Table, lines(groups, true))
    }

    fn footer(&mut self) -> Vec<Html<'a>> {
        let mut notes = Vec::new();
        // A footnote can refer to one nothing else did, which then follows.
        let mut next = 0;
        while let Some(id) = self.order.get(next) {
            let definition = self.footnotes.get(id).copied();
            notes.push(definition.map(|definition| self.all(definition, false)));
            next += 1;
        }
        let mut items = Vec::new();
        for (id, content) in self.order.iter().zip(notes) {
            let Some(mut content) = content else { continue };
            let mut back = Vec::new();
            for number in 1..=self.counts.get(id).copied().unwrap_or_default() {
                if number > 1 {
                    back.push(Html::Text(Cow::Borrowed(" ")));
                }
                let mut arrow = vec![Html::Text(Cow::Borrowed("↩"))];
                if number > 1 {
                    let number = Html::Text(Cow::Owned(number.to_string()));
                    arrow.push(Html::Element(Tag::Inline, vec![number]));
                }
                back.push(Html::Element(Tag::Inline, arrow));
            }
            match content.last_mut() {
                Some(Html::Element(Tag::Paragraph, tail)) => {
                    match tail.last_mut() {
                        Some(Html::Text(text)) => text.to_mut().push(' '),
                        _ => tail.push(Html::Text(Cow::Borrowed(" "))),
                    }
                    tail.append(&mut back);
                }
                _ => content.append(&mut back),
            }
            items.push(Html::Element(Tag::Block, lines(content, true)));
        }
        if items.is_empty() {
            return Vec::new();
        }
        let line = || Html::Text(Cow::Borrowed("\n"));
        let title = vec![Html::Text(Cow::Borrowed("Footnotes"))];
        let section = vec![
            Html::Element(Tag::Block, title),
            line(),
            Html::Element(Tag::Block, lines(items, true)),
            line(),
        ];
        vec![line(), Html::Element(Tag::Block, section)]
    }
}

fn is_loose(node: &Node) -> bool {
    matches!(node, Node::ListItem(item) if item.spread)
}

fn is_blank(character: char) -> bool {
    matches!(character, '\t' | ' ')
}

/// Line ends between the nodes, and around them where asked.
fn lines(nodes: Vec<Html<'_>>, around: bool) -> Vec<Html<'_>> {
    let line = || Html::Text(Cow::Borrowed("\n"));
    let mut out = Vec::with_capacity(nodes.len() * 2 + 1);
    let any = !nodes.is_empty();
    if around {
        out.push(line());
    }
    for (index, node) in nodes.into_iter().enumerate() {
        if index > 0 {
            out.push(line());
        }
        out.push(node);
    }
    if around && any {
        out.push(line());
    }
    out
}

/// Without the blanks around the line ends inside of the text.
fn trimmed_lines(text: &str) -> Cow<'_, str> {
    if !text.contains(['\n', '\r']) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut first = true;
    loop {
        let end = rest.find(['\n', '\r']);
        let (line, after) = rest.split_at(end.unwrap_or(rest.len()));
        let line = if first {
            line
        } else {
            line.trim_start_matches(is_blank)
        };
        if end.is_none() {
            out.push_str(line);
            return Cow::Owned(out);
        }
        out.push_str(line.trim_end_matches(is_blank));
        let long = if after.starts_with("\r\n") { 2 } else { 1 };
        let (mark, after) = after.split_at(long);
        out.push_str(mark);
        rest = after;
        first = false;
    }
}

/// What HTML the page leaves out of a table still says there: `droppedTableHtmlText` in
/// `packages/contracts/src/text/markdown-text.ts`.
fn dropped_html(html: &str) -> Option<String> {
    static BREAK: Pattern = Pattern::new(r"^<br[\s/>]", "i");
    static IMAGE: Pattern = Pattern::new(r#"^<img(?=[\s/>])((?:[^"'<>]|"[^"]*"|'[^']*')*)>"#, "i");
    static ATTRIBUTE: Pattern = Pattern::new(
        r#"\s([^\s"'<>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?"#,
        "",
    );
    if BREAK.is_in(html) {
        return Some(" ".to_owned());
    }
    let attributes = IMAGE.find(html)?.group(1)?;
    let mut rest = attributes.as_str();
    while let Some(attribute) = ATTRIBUTE.find(rest) {
        if attribute.group(1)?.to_lowercase() == "alt" {
            let value = (2..=4).find_map(|index| attribute.group(index));
            return Some(decode_entities(&value.unwrap_or_default(), "\u{e000}"));
        }
        rest = attribute.rest(rest);
    }
    None
}

/// A piece of the text shown, or how much space there is at least before the next.
enum Item<'a> {
    Space(usize),
    Forced(char),
    Text(Cow<'a, str>),
}

fn collect_all<'a>(
    content: &'a [Html<'a>],
    parent: Option<Tag>,
    preformatted: bool,
    row_after: Option<bool>,
    out: &mut Vec<Item<'a>>,
) {
    for (index, node) in content.iter().enumerate() {
        let later = content.get(index + 1..).unwrap_or_default();
        match node {
            Html::Text(text) => {
                let holds_parts = parent.is_some_and(Tag::holds_table_parts);
                if holds_parts && is_between_parts(text, content, index) {
                    continue;
                }
                if preformatted {
                    out.push(Item::Text(Cow::Borrowed(text)));
                } else {
                    collect_text(text, out);
                }
            }
            Html::Element(tag, inside) => {
                let row_after = match parent {
                    Some(Tag::Table) => Some(later.iter().any(has_row)),
                    Some(Tag::RowGroup) => row_after,
                    _ => None,
                };
                let another = |tag| later.iter().any(|node| node.is(tag));
                let (before, after) = match tag {
                    Tag::Break => (None, Some(Item::Forced('\n'))),
                    Tag::Row if row_after == Some(true) || another(Tag::Row) => {
                        (None, Some(Item::Forced('\n')))
                    }
                    Tag::Paragraph => (Some(2), Some(Item::Space(2))),
                    Tag::Block | Tag::Preformatted => (Some(1), Some(Item::Space(1))),
                    Tag::Cell if another(Tag::Cell) => (None, Some(Item::Forced('\t'))),
                    _ => (None, None),
                };
                out.extend(before.map(Item::Space));
                let preformatted = preformatted || *tag == Tag::Preformatted;
                collect_all(inside, Some(*tag), preformatted, row_after, out);
                out.extend(after);
            }
        }
    }
}

fn has_row(node: &Html<'_>) -> bool {
    match node {
        Html::Element(Tag::Row, _) => true,
        Html::Element(Tag::RowGroup, rows) => rows.iter().any(|row| row.is(Tag::Row)),
        _ => false,
    }
}

fn is_between_parts(text: &str, content: &[Html<'_>], index: usize) -> bool {
    let is_part = |node: Option<&Html<'_>>| match node {
        Some(Html::Element(tag, _)) => tag.is_table_part(),
        Some(Html::Text(_)) => false,
        None => true,
    };
    let before = index.checked_sub(1).and_then(|before| content.get(before));
    !text.is_empty()
        && text
            .chars()
            .all(|c| matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' '))
        && is_part(before)
        && is_part(content.get(index + 1))
}

fn collect_text<'a>(text: &str, out: &mut Vec<Item<'a>>) {
    const NO_WIDTH: char = '\u{200b}';
    let shown = text.replace(
        |c| {
            matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}')
                || ('\u{202a}'..='\u{202e}').contains(&c)
                || ('\u{2066}'..='\u{2069}').contains(&c)
        },
        "",
    );
    if shown.starts_with(is_blank) {
        out.push(Item::Space(0));
    }
    let lines: Vec<String> = shown.split('\n').map(collapsed).collect();
    let mut join = false;
    for (index, line) in lines.iter().enumerate() {
        let next = lines.get(index + 1);
        if line.ends_with(NO_WIDTH) || next.is_some_and(|next| next.starts_with(NO_WIDTH)) {
            out.push(Item::Text(Cow::Owned(line.clone())));
            join = false;
        } else if !line.is_empty() {
            if join {
                out.push(Item::Space(0));
            }
            out.push(Item::Text(Cow::Owned(line.clone())));
            join = true;
        } else if index == 0 || next.is_none() {
            out.push(Item::Space(0));
        }
    }
    if shown.ends_with(is_blank) {
        out.push(Item::Space(0));
    }
}

fn collapsed(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for word in line.split(is_blank).filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn joined(items: &[Item<'_>]) -> String {
    let mut out = String::new();
    // None before the first piece, where space is dropped.
    let mut space: Option<Option<usize>> = None;
    let mut forced = false;
    for item in items {
        let (piece, is_forced) = match item {
            Item::Space(size) => {
                if let Some(known) = &mut space {
                    *known = (*known).max(Some(*size));
                }
                continue;
            }
            Item::Text(text) if text.is_empty() => continue,
            Item::Text(text) => (Cow::Borrowed(text.as_ref()), false),
            Item::Forced(mark) => (Cow::Owned(mark.to_string()), true),
        };
        match space.flatten() {
            Some(0) if !forced && !is_forced => out.push(' '),
            Some(size) => out.extend(std::iter::repeat_n('\n', size)),
            None => {}
        }
        out.push_str(&piece);
        forced = is_forced;
        space = Some(None);
    }
    out
}
