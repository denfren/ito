use super::get::resolve_item;
use super::*;
use crate::error::KeyError;
use crate::path::Seg;

pub(crate) fn payload(text: &str) -> String {
    itocore::comment::payload(text).to_string()
}

fn line_start_of(w: &SyntaxToken) -> usize {
    let start = usize::from(w.text_range().start());
    if start == 0 {
        crate::scalar::bom_len(w.text())
    } else {
        start
    }
}

pub(crate) struct Leading {
    pub tokens: Vec<SyntaxToken>,

    pub line_start: usize,
}

impl Leading {
    pub fn block_start(&self) -> usize {
        self.tokens.first().map_or(self.line_start, |t| {
            let start = usize::from(t.text_range().start());
            match t.prev_sibling_or_token() {
                Some(rowan::NodeOrToken::Token(w)) if w.kind() == WHITESPACE => line_start_of(&w),
                _ => start,
            }
        })
    }
}

fn is_doc_start(parent: &SyntaxNode) -> bool {
    parent.kind() == BODY && parent.parent().is_some_and(|p| p.kind() == ROOT)
}

pub(crate) fn leading(node: &SyntaxNode) -> Option<Leading> {
    let parent = node.parent()?;
    let mut cur = node.prev_sibling_or_token();
    let node_start = usize::from(node.text_range().start());
    let mut line_start = node_start;
    if let Some(rowan::NodeOrToken::Token(w)) = &cur
        && w.kind() == WHITESPACE
    {
        line_start = line_start_of(w);
        cur = w.prev_sibling_or_token();
    }

    match &cur {
        Some(rowan::NodeOrToken::Token(t)) if t.kind() == NEWLINE => {}
        None if is_doc_start(&parent) => {
            return Some(Leading {
                tokens: Vec::new(),
                line_start,
            });
        }
        _ => return None,
    }
    let mut tokens = Vec::new();

    while let Some(rowan::NodeOrToken::Token(nl)) = &cur {
        debug_assert_eq!(nl.kind(), NEWLINE);
        let mut p = nl.prev_sibling_or_token();
        let Some(rowan::NodeOrToken::Token(c)) = &p else {
            break;
        };
        if c.kind() != COMMENT || c.text().contains(['\n', '\r']) {
            break;
        }
        let comment = c.clone();
        p = comment.prev_sibling_or_token();
        if let Some(rowan::NodeOrToken::Token(w)) = &p
            && w.kind() == WHITESPACE
        {
            p = w.prev_sibling_or_token();
        }
        match &p {
            Some(rowan::NodeOrToken::Token(t)) if t.kind() == NEWLINE => {}
            None if is_doc_start(&parent) => {
                tokens.push(comment);
                break;
            }
            _ => break,
        }
        tokens.push(comment);
        cur = p;
    }
    tokens.reverse();
    Some(Leading { tokens, line_start })
}

pub(crate) struct Trailing {
    pub tokens: Vec<SyntaxToken>,

    pub anchor_end: usize,

    pub clean: bool,
}

pub(crate) fn trailing(node: &SyntaxNode) -> Trailing {
    let mut anchor_end = usize::from(node.text_range().end());
    let mut tokens = Vec::new();
    let mut clean = true;
    let mut seen_comma = false;
    let mut cur = node.next_sibling_or_token();
    let parent_is_doc = node.parent().as_ref().is_some_and(is_doc_start);
    loop {
        match &cur {
            None => {
                clean = parent_is_doc;
                break;
            }
            Some(rowan::NodeOrToken::Token(t)) => match t.kind() {
                NEWLINE => break,
                WHITESPACE => {}
                COMMA if !seen_comma && tokens.is_empty() => {
                    seen_comma = true;
                    anchor_end = usize::from(t.text_range().end());
                }
                COMMENT if !t.text().contains(['\n', '\r']) => tokens.push(t.clone()),
                COMMENT => {
                    clean = false;
                    tokens.clear();
                    break;
                }
                _ => {
                    clean = false;
                    tokens.clear();
                    break;
                }
            },
            Some(rowan::NodeOrToken::Node(_)) => {
                clean = false;
                tokens.clear();
                break;
            }
        }
        cur = cur.and_then(|c| c.next_sibling_or_token());
    }
    Trailing {
        tokens,
        anchor_end,
        clean,
    }
}

pub(crate) fn key(block: &SyntaxNode) -> Option<(Vec<SyntaxToken>, usize)> {
    let lbrace = block
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == L_BRACE)?;
    let end = usize::from(lbrace.text_range().end());
    let body = block.children().find(|n| n.kind() == BODY)?;
    let mut tokens = Vec::new();
    for e in body.children_with_tokens() {
        match e {
            rowan::NodeOrToken::Token(t) => match t.kind() {
                WHITESPACE => {}
                COMMENT if !t.text().contains(['\n', '\r']) => tokens.push(t),
                NEWLINE => return Some((tokens, end)),
                _ => return None,
            },
            rowan::NodeOrToken::Node(_) => return None,
        }
    }
    None
}

pub(crate) fn join(tokens: &[SyntaxToken], sep: &str) -> String {
    tokens
        .iter()
        .map(|t| payload(t.text()))
        .collect::<Vec<_>>()
        .join(sep)
}

fn leading_text(node: &SyntaxNode) -> Option<String> {
    let l = leading(node)?;
    (!l.tokens.is_empty()).then(|| join(&l.tokens, "\n"))
}

fn trailing_text(node: &SyntaxNode) -> Option<String> {
    let t = trailing(node);
    (t.clean && !t.tokens.is_empty()).then(|| join(&t.tokens, " "))
}

fn key_text(node: &SyntaxNode) -> Option<String> {
    if node.kind() != BLOCK {
        return None;
    }
    let (tokens, _) = key(node)?;
    (!tokens.is_empty()).then(|| join(&tokens, " "))
}

macro_rules! comments {
    ($($t:ty),*) => {$(
        impl $t {

            pub fn leading_comment(&self) -> Option<String> {
                leading_text(&self.node)
            }

            pub fn trailing_comment(&self) -> Option<String> {
                trailing_text(&self.node)
            }
        }
    )*};
}

comments!(Attribute, Block, ObjectItem);

impl Block {
    pub fn key_comment(&self) -> Option<String> {
        key_text(&self.node)
    }
}

impl Item {
    pub fn leading_comment(&self) -> Option<String> {
        leading_text(self.syntax())
    }

    pub fn trailing_comment(&self) -> Option<String> {
        trailing_text(self.syntax())
    }
}

impl Expr {
    pub fn leading_comment(&self) -> Option<String> {
        leading_text(self.syntax())
    }

    pub fn trailing_comment(&self) -> Option<String> {
        trailing_text(self.syntax())
    }
}

fn node_at(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<SyntaxNode>, KeyError> {
    Ok(Some(match resolve_item(tree, path)? {
        Node::Body(_) => return Ok(None),
        Node::Attribute(n) => n.syntax().clone(),
        Node::Block(n) => n.syntax().clone(),
        Node::ObjectItem(n) => n.syntax().clone(),
        Node::Expr(n) => n.syntax().clone(),
    }))
}

pub fn leading_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, KeyError> {
    Ok(node_at(tree, path)?.and_then(|n| leading_text(&n)))
}

pub fn key_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, KeyError> {
    Ok(node_at(tree, path)?.and_then(|n| key_text(&n)))
}

pub fn trailing_comment(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<String>, KeyError> {
    Ok(node_at(tree, path)?.and_then(|n| trailing_text(&n)))
}
