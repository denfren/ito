use itocore::comment::{CommentStyle, Marker};
use itocore::{CommentError, CommentErrorKind, CommentSlot, check_comment_text};

use super::*;
use crate::comments::{lead, trail, trail_anchor};

pub fn set_leading_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    let p = to_p(path)?;
    let lines = lines(CommentSlot::Leading, text)?;
    let doc = Doc::new(tree, &LayoutOptions::default())?;

    let style = match doc.comment_node(&p)? {
        Some(n) => CommentStyle::first(lead(&n).comments.iter().map(|t| t.text()), Marker::Hash),
        None => CommentStyle::new(Marker::Hash),
    };
    let raw = lines
        .iter()
        .map(|t| style.line("set", CommentSlot::Leading, t))
        .collect::<Result<Vec<String>, _>>()?;
    let splices = doc.set_leading_raw(&p, &raw)?;
    doc.commit(tree, splices)
}

pub fn remove_leading_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    apply(tree, path, &LayoutOptions::default(), |doc, p| {
        doc.remove_leading(p)
    })
}

pub fn set_trailing_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    let p = to_p(path)?;
    lines(CommentSlot::Trailing, text)?;
    let doc = Doc::new(tree, &LayoutOptions::default())?;

    let style = match doc
        .comment_node(&p)?
        .and_then(|n| trail_anchor(&n))
        .and_then(|a| trail(&a).comment)
    {
        Some(t) => CommentStyle::first([t.text()], Marker::Hash),
        None => CommentStyle::new(Marker::Hash),
    };
    let line = style.line("set", CommentSlot::Trailing, text)?;
    let splices = doc.set_trailing_raw(&p, &line)?;
    doc.commit(tree, splices)
}

pub fn remove_trailing_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    apply(tree, path, &LayoutOptions::default(), |doc, p| {
        doc.remove_trailing(p)
    })
}

pub fn set_key_comment(
    tree: &mut SyntaxTree,
    path: &[Seg<'_>],
    text: &str,
) -> Result<(), EditError> {
    let p = to_p(path)?;
    lines(CommentSlot::Key, text)?;
    let doc = Doc::new(tree, &LayoutOptions::default())?;
    doc.resolve(&p)?;
    Err(CommentError::new(
        CommentSlot::Key,
        CommentErrorKind::NoSlot {
            instead: Some(CommentSlot::Trailing),
        },
        "TOML has no key comment; nothing can stand between a key and its value",
    )
    .into())
}

pub fn remove_key_comment(tree: &mut SyntaxTree, path: &[Seg<'_>]) -> Result<(), EditError> {
    let p = to_p(path)?;
    let doc = Doc::new(tree, &LayoutOptions::default())?;
    doc.resolve(&p)?;
    Ok(())
}

fn lines(slot: CommentSlot, text: &str) -> Result<Vec<String>, EditError> {
    check_comment_text(slot, text)?;
    let norm = text.replace("\r\n", "\n");
    if let Some(c) = norm
        .chars()
        .find(|&c| c != '\n' && crate::scalar::is_forbidden_control(c))
    {
        return Err(CommentError::new(
            slot,
            CommentErrorKind::InvalidChar { ch: c },
            format_args!("a TOML comment cannot hold {c:?}"),
        )
        .into());
    }
    Ok(norm.split('\n').map(str::to_string).collect())
}

fn no_slot(verb: &str, slot: CommentSlot, reason: impl std::fmt::Display) -> EditError {
    CommentError::of(
        verb,
        slot,
        CommentErrorKind::NoSlot { instead: None },
        reason,
    )
    .into()
}

impl Doc {
    pub(super) fn comment_node(&self, p: &[P]) -> Result<Option<SyntaxNode>, EditError> {
        Ok(match self.resolve(p)? {
            Loc::Section(i) => match &self.items[i].kind {
                IKind::Table { node } => Some(node.clone()),
                IKind::Entry { .. } => unreachable!("a section item is a table"),
            },
            Loc::Member(e) => Some(e),
            Loc::Element(n) => Some(n),
            Loc::Root | Loc::Virtual | Loc::InlineVirtual(..) | Loc::Aot(_) => None,
        })
    }

    fn comment_target(&self, p: &[P], slot: CommentSlot) -> Result<SyntaxNode, EditError> {
        self.comment_node(p)?.ok_or_else(|| {
            no_slot(
                "set",
                slot,
                "it has no node of its own (the document, dotted keys, an implicit table, \
                 or an array of tables)",
            )
        })
    }

    pub(super) fn set_leading_raw(
        &self,
        p: &[P],
        raw: &[String],
    ) -> Result<Vec<Splice>, EditError> {
        let node = self.comment_target(p, CommentSlot::Leading)?;
        let l = lead(&node);
        if !l.at_line_start {
            return Err(no_slot(
                "set",
                CommentSlot::Leading,
                "it does not start its line, so no comment can stand above it",
            ));
        }
        let body: String = raw
            .iter()
            .map(|t| format!("{}{}{}", l.indent, t, self.nl))
            .collect();
        Ok(vec![splice(l.range, body)])
    }

    fn remove_leading(&self, p: &[P]) -> Result<Vec<Splice>, EditError> {
        let Some(node) = self.comment_node(p)? else {
            return Ok(Vec::new());
        };
        let l = lead(&node);
        Ok(if l.comments.is_empty() {
            Vec::new()
        } else {
            vec![splice(l.range, String::new())]
        })
    }

    pub(super) fn set_trailing_raw(
        &self,
        p: &[P],
        comment: &str,
    ) -> Result<Vec<Splice>, EditError> {
        let node = self.comment_target(p, CommentSlot::Trailing)?;
        let anchor = trail_anchor(&node).expect("a TABLE has a header");
        let t = trail(&anchor);
        let comment = comment.to_string();
        if let Some(tok) = &t.comment {
            return Ok(vec![splice(erng(&tok.clone().into()), comment)]);
        }
        match t.insert {
            Some(r) => Ok(vec![splice(r, format!(" {comment}"))]),
            None => Err(no_slot(
                "set",
                CommentSlot::Trailing,
                "more content follows it on its line, so there is no room for a comment",
            )),
        }
    }

    fn remove_trailing(&self, p: &[P]) -> Result<Vec<Splice>, EditError> {
        let Some(node) = self.comment_node(p)? else {
            return Ok(Vec::new());
        };
        let anchor = trail_anchor(&node).expect("a TABLE has a header");
        let t = trail(&anchor);
        let Some(tok) = t.comment else {
            return Ok(Vec::new());
        };
        let end = usize::from(tok.text_range().end());
        let start = t
            .gap
            .map_or(usize::from(tok.text_range().start()), |g| g.start);
        Ok(vec![splice(start..end, String::new())])
    }
}
