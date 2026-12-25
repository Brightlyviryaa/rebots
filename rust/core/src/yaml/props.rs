//! What stands before a value: its indicator, its name, its tag and the space around them. As
//! `compose/resolve-props.js` and `compose/resolve-end.js` do.

use super::{
    compose::Composer,
    parser::{Kind, Node, Token},
    units::{TAB, contains},
};

/// What follows the words that are looked at.
#[derive(Clone, Copy)]
pub enum Next {
    Nothing,
    /// Space, a line break, a comma or an empty value.
    Blank,
    FlowCollection(usize),
    BlockCollection(usize),
    Other(usize),
}

impl Next {
    pub fn of(value: Option<&Node>, rest: Option<&[Token]>) -> Self {
        match (value, rest.and_then(|rest| rest.first())) {
            (Some(Node::Flow(flow)), _) => Self::FlowCollection(flow.offset),
            (Some(Node::Map(one) | Node::Sequence(one)), _) => Self::BlockCollection(one.offset),
            (Some(Node::Scalar(scalar)), _)
                if scalar.token.kind == Kind::Scalar && scalar.token.len() == 0 =>
            {
                Self::Blank
            }
            (Some(Node::Scalar(scalar)), _) => Self::Other(scalar.token.offset),
            (Some(Node::Block(block)), _) => Self::Other(block.offset),
            (Some(Node::Wrong(wrong)), _) => Self::Other(wrong.offset),
            (Some(Node::Document(_) | Node::DocumentEnd(_)), _) | (None, None) => Self::Nothing,
            (None, Some(token)) => match token.kind {
                Kind::Space | Kind::Newline | Kind::Comma => Self::Blank,
                _ => Self::Other(token.offset),
            },
        }
    }
}

#[derive(Clone, Copy)]
pub struct Around {
    /// `flow map` or `flow sequence`, inside one.
    pub flow: Option<&'static str>,
    pub indicator: Kind,
    pub next: Next,
    pub offset: usize,
    pub parent_indent: usize,
    pub starts_on_new_line: bool,
}

#[derive(Default)]
pub struct Props {
    pub comma: Option<Token>,
    pub found: Option<Token>,
    /// How long the comments are together.
    pub comment: usize,
    pub has_line_break: bool,
    pub anchor: Option<Token>,
    pub tag: Option<Token>,
    pub break_after: Option<Token>,
    pub end: usize,
    pub start: usize,
}

const NO_SPACE: &str = "Tags and anchors must be separated from the next token by white space";
const COMMENT_SPACE: &str =
    "Comments must be separated from other tokens by white space characters";

impl Composer<'_> {
    pub fn props(&mut self, tokens: &[Token], around: Around) -> Props {
        let Around {
            flow, indicator, ..
        } = around;
        let mut props = Props::default();
        let mut start = None;
        let mut at_new_line = around.starts_on_new_line;
        let mut has_space = around.starts_on_new_line;
        let mut comment_gap = 0;
        let mut wants_space = false;
        let mut tab: Option<Token> = None;
        for token in tokens {
            let token = *token;
            if wants_space {
                if !matches!(token.kind, Kind::Space | Kind::Newline | Kind::Comma) {
                    self.wrong_at(token.offset, NO_SPACE);
                }
                wants_space = false;
            }
            if let Some(tab) = tab.take()
                && at_new_line
                && !matches!(token.kind, Kind::Comment | Kind::Newline)
            {
                self.wrong_token(&tab, "Tabs are not allowed as indentation");
            }
            match token.kind {
                Kind::Space => {
                    // At the top, a tab may be space before a value and not its indentation.
                    let is_indent = indicator != Kind::DocumentStart
                        || !matches!(around.next, Next::FlowCollection(_));
                    if flow.is_none() && is_indent && contains(self.source(&token), TAB) {
                        tab = Some(token);
                    }
                    has_space = true;
                }
                Kind::Comment => {
                    if !has_space {
                        self.wrong_token(&token, COMMENT_SPACE);
                    }
                    let length = (token.len() - 1).max(1);
                    props.comment += if props.comment == 0 {
                        length
                    } else {
                        comment_gap + length
                    };
                    comment_gap = 0;
                    at_new_line = false;
                }
                Kind::Newline => {
                    if !at_new_line {
                        comment_gap += token.len();
                    } else if props.comment > 0 {
                        props.comment += token.len();
                    }
                    at_new_line = true;
                    props.has_line_break = true;
                    if props.anchor.is_some() || props.tag.is_some() {
                        props.break_after = Some(token);
                    }
                    has_space = true;
                }
                Kind::Anchor => {
                    if props.anchor.is_some() {
                        self.wrong_token(&token, "A node can have at most one anchor");
                    }
                    props.anchor = Some(token);
                    start.get_or_insert(token.offset);
                    (at_new_line, has_space, wants_space) = (false, false, true);
                }
                Kind::Tag => {
                    if props.tag.is_some() {
                        self.wrong_token(&token, "A node can have at most one tag");
                    }
                    props.tag = Some(token);
                    start.get_or_insert(token.offset);
                    (at_new_line, has_space, wants_space) = (false, false, true);
                }
                kind if kind == indicator => {
                    let source = self.text(&token);
                    if props.anchor.is_some() || props.tag.is_some() {
                        let message =
                            format!("Anchors and tags must be after the {source} indicator");
                        self.wrong_token(&token, message);
                    }
                    if props.found.is_some() {
                        let place = flow.unwrap_or("collection");
                        self.wrong_token(&token, format!("Unexpected {source} in {place}"));
                    }
                    props.found = Some(token);
                    at_new_line = matches!(indicator, Kind::SequenceItem | Kind::ExplicitKey);
                    has_space = false;
                }
                Kind::Comma if let Some(flow) = flow => {
                    if props.comma.is_some() {
                        self.wrong_token(&token, format!("Unexpected , in {flow}"));
                    }
                    props.comma = Some(token);
                    (at_new_line, has_space) = (false, false);
                }
                kind => {
                    self.wrong_token(&token, format!("Unexpected {} token", kind.name()));
                    (at_new_line, has_space) = (false, false);
                }
            }
        }
        if wants_space
            && let Next::FlowCollection(at) | Next::BlockCollection(at) | Next::Other(at) =
                around.next
        {
            self.wrong_at(at, NO_SPACE);
        }
        if let Some(tab) = tab
            && ((at_new_line && tab.indent <= around.parent_indent)
                || matches!(around.next, Next::BlockCollection(_)))
        {
            self.wrong_token(&tab, "Tabs are not allowed as indentation");
        }
        props.end = tokens.last().map_or(around.offset, Token::end);
        props.start = start.unwrap_or(props.end);
        props
    }

    /// Reads past what follows a value, and returns where that ends.
    pub fn after(&mut self, rest: &[Token], mut offset: usize, wants_space: bool) -> usize {
        let mut has_space = false;
        for token in rest {
            match token.kind {
                Kind::Space | Kind::Newline => has_space = true,
                Kind::Comment => {
                    if wants_space && !has_space {
                        self.wrong_token(token, COMMENT_SPACE);
                    }
                }
                kind => {
                    self.wrong_token(token, format!("Unexpected {} at node end", kind.name()));
                }
            }
            offset += token.len();
        }
        offset
    }
}
