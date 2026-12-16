use crate::ast::Node;
use crate::ast::comment::{key, leading, trailing};
use crate::error::{CommentError, CommentErrorKind, CommentSlot, NodeKind, node_kind};
use crate::layout::LayoutOptions;
use crate::path::Seg;
use crate::syntax::{SyntaxKind::*, SyntaxNode, SyntaxTree};
use itocore::comment::{CommentStyle, Marker};

use super::plan::{Lay, Plan, indent_at, raw_ends_in_heredoc, target};
use super::{EditError, Options, TextEdit};

const COMMENTED: &[NodeKind] = &[NodeKind::Entry, NodeKind::Block, NodeKind::Expression];

fn no_slot(slot: CommentSlot, set: bool, instead: Option<CommentSlot>, reason: &str) -> EditError {
    CommentError::of(
        if set { "set" } else { "remove" },
        slot,
        CommentErrorKind::NoSlot { instead },
        reason,
    )
    .into()
}

fn commented(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    slot: CommentSlot,
    set: bool,
) -> Result<Option<(SyntaxNode, usize)>, EditError> {
    let (node, base, is_block) = match target(tree, path)? {
        Node::Attribute(a) => (a.syntax().clone(), a.ctx().base, false),
        Node::Block(b) => (b.syntax().clone(), b.ctx().base, true),
        Node::ObjectItem(e) => (e.syntax().clone(), e.ctx().base, false),
        Node::Expr(x) if x.syntax().parent().is_some_and(|p| p.kind() == TUPLE_EXPR) => {
            (x.syntax().clone(), x.ctx().base, false)
        }
        other => {
            return Err(EditError::wrong_kind(
                path,
                COMMENTED,
                match &other {
                    Node::Expr(x) => node_kind(x.syntax().kind()),
                    t => t.kind(),
                },
            ));
        }
    };
    if slot == CommentSlot::Key && !is_block {
        if set {
            return Err(no_slot(
                slot,
                true,
                Some(CommentSlot::Trailing),
                "only a block has a key comment",
            ));
        }
        return Ok(None);
    }
    Ok(Some((node, base)))
}

fn style_of(tokens: &[crate::syntax::SyntaxToken]) -> CommentStyle {
    CommentStyle::first(tokens.iter().map(|t| t.text()), Marker::Hash)
}

fn padding(text: &str, base: usize, at: usize, tokens: &[crate::syntax::SyntaxToken]) -> String {
    let Some(first) = tokens.first() else {
        return " ".to_string();
    };
    let start = base + usize::from(first.text_range().start());
    match text.get(at..start) {
        Some(p) if p.chars().all(|c| c == ' ' || c == '\t') => p.to_string(),
        _ => " ".to_string(),
    }
}

fn check_text(slot: CommentSlot, text: &str) -> Result<(), EditError> {
    itocore::check_comment_text(slot, text).map_err(EditError::from)
}

pub(super) fn ends_in_heredoc(node: &SyntaxNode) -> bool {
    match node.last_token().map(|t| (t.kind(), t.text().to_string())) {
        Some((HEREDOC, _)) => true,
        Some((RAW, raw)) => raw_ends_in_heredoc(&raw),
        _ => false,
    }
}

fn leading_plan(text: &str, tree: &SyntaxTree, path: &[Seg<'_>], comment: Option<&str>) -> Plan {
    let slot = CommentSlot::Leading;
    let lay = Lay::new(text, tree, &Options::of(tree, &LayoutOptions::default()))?;
    if let Some(c) = comment {
        check_text(slot, c)?;
    }
    let Some((node, base)) = commented(tree, path, slot, comment.is_some())? else {
        return Ok(vec![]);
    };
    let Some(l) = leading(&node) else {
        return match comment {
            None => Ok(vec![]),
            Some(_) => Err(no_slot(
                slot,
                true,
                Some(CommentSlot::Trailing),
                "the item does not start its line, so there is no line above it",
            )),
        };
    };
    let from = base + l.block_start();
    let to = base + l.line_start;
    let Some(c) = comment else {
        return Ok(if from == to {
            vec![]
        } else {
            vec![TextEdit::delete(from, to)]
        });
    };
    let c = c.replace("\r\n", "\n");
    let indent = indent_at(text, base + usize::from(node.text_range().start()));
    let style = style_of(&l.tokens);
    let mut out = String::new();
    for line in c.split('\n') {
        out.push_str(&indent);
        out.push_str(&style.line("set", slot, line)?);
        out.push_str(lay.nl);
    }
    Ok(vec![TextEdit::replace(from, to, out)])
}

fn trailing_plan(text: &str, tree: &SyntaxTree, path: &[Seg<'_>], comment: Option<&str>) -> Plan {
    let slot = CommentSlot::Trailing;
    if let Some(c) = comment {
        check_text(slot, c)?;
    }
    let Some((node, base)) = commented(tree, path, slot, comment.is_some())? else {
        return Ok(vec![]);
    };
    let t = trailing(&node);
    let at = base + t.anchor_end;
    if comment.is_some() {
        if ends_in_heredoc(&node) {
            return Err(no_slot(
                slot,
                true,
                Some(CommentSlot::Leading),
                "a heredoc ends its line, so nothing can follow it there",
            ));
        }
        if !t.clean {
            return Err(no_slot(
                slot,
                true,
                Some(CommentSlot::Leading),
                "other code follows the item on its line",
            ));
        }
    } else if !t.clean {
        return Ok(vec![]);
    }
    write_end_of_line(text, base, at, &t.tokens, slot, comment)
}

fn write_end_of_line(
    text: &str,
    base: usize,
    at: usize,
    tokens: &[crate::syntax::SyntaxToken],
    slot: CommentSlot,
    comment: Option<&str>,
) -> Plan {
    let end = tokens
        .last()
        .map(|last| base + usize::from(last.text_range().end()));
    Ok(match (comment, end) {
        (Some(c), end) => {
            let new = format!(
                "{}{}",
                padding(text, base, at, tokens),
                style_of(tokens).line("set", slot, c)?
            );
            vec![match end {
                Some(end) => TextEdit::replace(at, end, new),
                None => TextEdit::insert(at, new),
            }]
        }
        (None, Some(end)) => vec![TextEdit::delete(at, end)],
        (None, None) => vec![],
    })
}

fn key_plan(text: &str, tree: &SyntaxTree, path: &[Seg<'_>], comment: Option<&str>) -> Plan {
    let slot = CommentSlot::Key;
    if let Some(c) = comment {
        check_text(slot, c)?;
    }
    let Some((node, base)) = commented(tree, path, slot, comment.is_some())? else {
        return Ok(vec![]);
    };
    let Some((tokens, end)) = key(&node) else {
        return match comment {
            None => Ok(vec![]),
            Some(_) => Err(no_slot(
                slot,
                true,
                Some(CommentSlot::Trailing),
                "the block's body does not start on the line after its `{`",
            )),
        };
    };
    write_end_of_line(text, base, base + end, &tokens, slot, comment)
}

pub fn set_leading_comment(text: &str, tree: &SyntaxTree, path: &[Seg<'_>], comment: &str) -> Plan {
    leading_plan(text, tree, path, Some(comment))
}

pub fn remove_leading_comment(text: &str, tree: &SyntaxTree, path: &[Seg<'_>]) -> Plan {
    leading_plan(text, tree, path, None)
}

pub fn set_trailing_comment(
    text: &str,
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    comment: &str,
) -> Plan {
    trailing_plan(text, tree, path, Some(comment))
}

pub fn remove_trailing_comment(text: &str, tree: &SyntaxTree, path: &[Seg<'_>]) -> Plan {
    trailing_plan(text, tree, path, None)
}

pub fn set_key_comment(text: &str, tree: &SyntaxTree, path: &[Seg<'_>], comment: &str) -> Plan {
    key_plan(text, tree, path, Some(comment))
}

pub fn remove_key_comment(text: &str, tree: &SyntaxTree, path: &[Seg<'_>]) -> Plan {
    key_plan(text, tree, path, None)
}
