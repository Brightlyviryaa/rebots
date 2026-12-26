//! HTML, read as a browser reads it.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use html5ever::interface::{Attribute, ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{ExpandedName, LocalName, ParseOpts, QualName, ns, parse_fragment};

/// How deep a page may nest before the rest of it is left out. The parser looks through what is open
/// again and again, so that a page made for it could keep it busy for long.
const DEEPEST: u16 = 512;
/// How much is read between two looks at that.
const PART: usize = 4 * 1024;

#[derive(Default)]
struct Node {
    depth: u16,
    parent: Option<usize>,
    before: Option<usize>,
    after: Option<usize>,
    first: Option<usize>,
    last: Option<usize>,
    element: Option<Element>,
    /// What a `<template>` holds, which is not part of the page.
    content: Option<usize>,
}

pub struct Element {
    name: Rc<QualName>,
    attributes: Vec<Attribute>,
}

impl Element {
    pub fn is(&self, name: &str) -> bool {
        &*self.name.local == name
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        let is_own = |own: &&Attribute| own.name.prefix.is_none() && &*own.name.local == name;
        let found = self.attributes.iter().find(is_own);
        found.map(|found| &*found.value)
    }
}

/// A node, with its name because the parser asks for that all the time.
#[derive(Clone)]
struct Handle {
    at: usize,
    name: Rc<QualName>,
}

/// The nodes as they are added. The text of a page is not kept: nothing reads it yet.
struct Growing {
    nodes: RefCell<Vec<Node>>,
    deepest: Cell<u16>,
    nameless: Rc<QualName>,
}

impl Growing {
    fn new() -> Self {
        Self {
            nodes: RefCell::new(vec![Node::default()]),
            deepest: Cell::new(0),
            nameless: Rc::new(QualName::new(None, ns!(), LocalName::from(""))),
        }
    }

    fn add(&self, name: Rc<QualName>, node: Node) -> Handle {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(node);
        Handle {
            at: nodes.len() - 1,
            name,
        }
    }

    fn change(&self, at: Option<usize>, change: impl FnOnce(&mut Node)) {
        let mut nodes = self.nodes.borrow_mut();
        if let Some(node) = at.and_then(|at| nodes.get_mut(at)) {
            change(node);
        }
    }

    fn read(&self, at: usize, read: impl FnOnce(&Node) -> Option<usize>) -> Option<usize> {
        self.nodes.borrow().get(at).and_then(read)
    }

    fn detach(&self, at: usize) {
        let parent = self.read(at, |node| node.parent);
        let before = self.read(at, |node| node.before);
        let after = self.read(at, |node| node.after);
        self.change(before, |node| node.after = after);
        self.change(after, |node| node.before = before);
        self.change(parent, |node| {
            if before.is_none() {
                node.first = after;
            }
            if after.is_none() {
                node.last = before;
            }
        });
        self.change(Some(at), |node| {
            (node.parent, node.before, node.after) = (None, None, None);
        });
    }

    /// Puts a node into `parent`, before the child `after` or as the last one.
    fn attach(&self, parent: usize, at: usize, after: Option<usize>) {
        self.detach(at);
        let before = match after {
            Some(after) => self.read(after, |node| node.before),
            None => self.read(parent, |node| node.last),
        };
        let depth = self.nodes.borrow().get(parent).map_or(0, |node| node.depth);
        let depth = depth.saturating_add(1);
        self.deepest.set(self.deepest.get().max(depth));
        self.change(Some(at), |node| {
            node.depth = depth;
            (node.parent, node.before, node.after) = (Some(parent), before, after);
        });
        self.change(before, |node| node.after = Some(at));
        self.change(after, |node| node.before = Some(at));
        self.change(Some(parent), |node| {
            if before.is_none() {
                node.first = Some(at);
            }
            if after.is_none() {
                node.last = Some(at);
            }
        });
    }
}

impl TreeSink for Growing {
    type Handle = Handle;
    type Output = Html;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> Html {
        Html {
            nodes: self.nodes.into_inner(),
        }
    }

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn get_document(&self) -> Handle {
        Handle {
            at: 0,
            name: self.nameless.clone(),
        }
    }

    fn elem_name<'a>(&'a self, target: &'a Handle) -> ExpandedName<'a> {
        target.name.expanded()
    }

    fn create_element(
        &self,
        name: QualName,
        attributes: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Handle {
        let content = flags
            .template
            .then(|| self.add(self.nameless.clone(), Node::default()));
        let name = Rc::new(name);
        let element = Element {
            name: name.clone(),
            attributes,
        };
        let node = Node {
            element: Some(element),
            content: content.map(|content| content.at),
            ..Node::default()
        };
        self.add(name, node)
    }

    fn create_comment(&self, _: StrTendril) -> Handle {
        self.add(self.nameless.clone(), Node::default())
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Handle {
        self.add(self.nameless.clone(), Node::default())
    }

    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        if let NodeOrText::AppendNode(child) = child {
            self.attach(parent.at, child.at, None);
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        previous: &Handle,
        child: NodeOrText<Handle>,
    ) {
        if self.read(element.at, |node| node.parent).is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &Handle) -> Handle {
        let content = self.read(target.at, |node| node.content);
        Handle {
            at: content.unwrap_or(target.at),
            name: self.nameless.clone(),
        }
    }

    fn same_node(&self, one: &Handle, other: &Handle) -> bool {
        one.at == other.at
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Handle, node: NodeOrText<Handle>) {
        if let NodeOrText::AppendNode(node) = node
            && let Some(parent) = self.read(sibling.at, |sibling| sibling.parent)
        {
            self.attach(parent, node.at, Some(sibling.at));
        }
    }

    fn add_attrs_if_missing(&self, target: &Handle, attributes: Vec<Attribute>) {
        self.change(Some(target.at), |node| {
            let Some(element) = &mut node.element else {
                return;
            };
            for attribute in attributes {
                let mut own = element.attributes.iter();
                if own.all(|own| own.name != attribute.name) {
                    element.attributes.push(attribute);
                }
            }
        });
    }

    fn remove_from_parent(&self, target: &Handle) {
        self.detach(target.at);
    }

    fn reparent_children(&self, node: &Handle, parent: &Handle) {
        while let Some(child) = self.read(node.at, |node| node.first) {
            self.attach(parent.at, child, None);
        }
    }

    fn allow_declarative_shadow_roots(&self, _: &Handle) -> bool {
        false
    }
}

pub struct Html {
    nodes: Vec<Node>,
}

impl Html {
    /// Reads HTML on its own, as what a `<template>` holds: a page without what goes around it.
    pub fn read(text: &str) -> Self {
        let around = QualName::new(None, ns!(html), LocalName::from("template"));
        let options = ParseOpts::default();
        let mut parser = parse_fragment(Growing::new(), options, around, Vec::new(), true);
        let mut rest = text;
        while !rest.is_empty() && parser.tokenizer.sink.sink.deepest.get() <= DEEPEST {
            let (part, after) = rest.split_at(rest.floor_char_boundary(PART));
            parser.process(part.into());
            rest = after;
        }
        parser.finish()
    }

    /// Every element in the order of the text.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        let mut next = self.nodes.first().and_then(|root| root.first);
        let nodes = std::iter::from_fn(move || {
            let node = self.nodes.get(next?)?;
            next = node.first.or_else(|| {
                let mut node = node;
                while node.after.is_none() {
                    node = self.nodes.get(node.parent?)?;
                }
                node.after
            });
            Some(node)
        });
        nodes.filter_map(|node| node.element.as_ref())
    }
}
