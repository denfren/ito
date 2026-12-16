use super::get::resolve_item;
use super::*;
use crate::path::Seg;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Before,
    After,
    Inside,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gap {
    pub start: usize,
    pub end: usize,
    pub lines: Vec<String>,
}

fn split_lines(raw: &str) -> Vec<String> {
    raw.split_inclusive('\n')
        .map(|l| {
            let l = l
                .strip_suffix('\n')
                .map_or(l, |l| l.strip_suffix('\r').unwrap_or(l));
            l.to_string()
        })
        .collect()
}

pub(crate) fn gap_between(
    body: &SyntaxNode,
    left: Option<&SyntaxNode>,
    right: Option<&SyntaxNode>,
) -> Option<Gap> {
    let is_root = body.parent().is_some_and(|p| p.kind() == ROOT);
    let mut toks: Vec<SyntaxToken> = Vec::new();
    let mut cur = match left {
        Some(l) => l.next_sibling_or_token(),
        None => body.first_child_or_token(),
    };
    while let Some(e) = cur {
        match &e {
            NodeOrToken::Node(n) => {
                if right == Some(n) {
                    break;
                }
                return None;
            }
            NodeOrToken::Token(t) => match t.kind() {
                WHITESPACE | NEWLINE | COMMENT => toks.push(t.clone()),
                _ => return None,
            },
        }
        cur = e.next_sibling_or_token();
    }
    let x = left.map_or(body.text_range().start(), |l| l.text_range().end());
    let x = usize::from(x);
    let all: String = toks.iter().map(|t| t.text()).collect();
    let at_doc_start = left.is_none() && is_root;
    let at_doc_end = right.is_none() && is_root;
    let bom = if at_doc_start {
        crate::scalar::bom_len(&all)
    } else {
        0
    };

    let mut gs = at_doc_start.then_some(bom);
    let mut ls = gs;
    let mut ls_in_comment = false;
    let mut pos = 0usize;
    for t in &toks {
        let txt = t.text();
        let end = pos + txt.len();
        match t.kind() {
            NEWLINE => {
                gs.get_or_insert(end);
                ls = Some(end);
                ls_in_comment = false;
            }
            COMMENT if txt.contains('\n') => {
                gs?;
                ls = Some(pos + txt.rfind('\n')? + 1);
                ls_in_comment = true;
            }
            _ => {}
        }
        pos = end;
    }
    let (gs, ge) = match gs {
        None if at_doc_end => (pos, pos),
        None => return None,
        Some(gs) if at_doc_end => (gs, pos),
        Some(_) if ls_in_comment => return None,
        Some(gs) => (gs, ls.unwrap_or(gs)),
    };
    Some(Gap {
        start: x + gs,
        end: x + ge,
        lines: split_lines(&all[gs..ge]),
    })
}

fn is_item(n: &SyntaxNode) -> bool {
    matches!(n.kind(), ATTRIBUTE | BLOCK)
}

pub(crate) fn gap_at(target: &Node, slot: Slot) -> Result<Gap, &'static str> {
    let item = match target {
        Node::Attribute(a) => Some(a.syntax().clone()),
        Node::Block(b) => Some(b.syntax().clone()),
        _ => None,
    };
    let base = match target {
        Node::Attribute(a) => a.ctx().base,
        Node::Block(b) => b.ctx().base,
        Node::Body(b) => b.ctx().base,
        Node::ObjectItem(e) => e.ctx().base,
        Node::Expr(x) => x.ctx().base,
    };
    let shift = |mut g: Gap| {
        g.start += base;
        g.end += base;
        g
    };
    const NO_ITEM: &str = "only the items of a body have gaps; there is none inside a value \
                           (a tuple, an object, a string, a heredoc or a parenthesised expression)";
    match slot {
        Slot::Inside => {
            let body = match target {
                Node::Body(b) => b.syntax().clone(),
                Node::Block(b) => b
                    .syntax()
                    .children()
                    .find(|n| n.kind() == BODY)
                    .ok_or("the block has no body")?,
                _ => return Err("only a block or the document can hold a gap inside it"),
            };
            if body.children().next().is_some() {
                return Err("the body has items: address the gap before or after one of them");
            }
            gap_between(&body, None, None)
                .map(shift)
                .ok_or("there is no line break inside, so no whole line to hold trivia")
        }
        Slot::Before | Slot::After => {
            let Some(node) = item else {
                return Err(if matches!(target, Node::Body(_)) {
                    "the document has no neighbours: use the gap inside it (an empty file) or \
                     the gap before or after an item"
                } else {
                    NO_ITEM
                });
            };
            let body = node
                .parent()
                .filter(|p| p.kind() == BODY)
                .ok_or("the item is not in a body")?;
            let (left, right) = match slot {
                Slot::Before => (node.prev_sibling(), Some(node)),
                _ => (Some(node.clone()), node.next_sibling()),
            };
            if left.as_ref().is_some_and(|l| !is_item(l))
                || right.as_ref().is_some_and(|r| !is_item(r))
            {
                return Err("the neighbour is not an attribute or a block (a broken item)");
            }
            gap_between(&body, left.as_ref(), right.as_ref())
                .map(shift)
                .ok_or(
                    "no whole line separates the two sides (one-line block, or a multi-line \
                     comment shares a line with an item)",
                )
        }
    }
}

fn read(tree: &SyntaxTree, path: &[Seg<'_>], slot: Slot) -> Result<Option<Vec<String>>, KeyError> {
    let t = resolve_item(tree, path)?;
    Ok(gap_at(&t, slot).ok().map(|g| g.lines))
}

pub fn trivia_before(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
    read(tree, path, Slot::Before)
}

pub fn trivia_after(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
    read(tree, path, Slot::After)
}

pub fn trivia_inside(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, KeyError> {
    read(tree, path, Slot::Inside)
}
