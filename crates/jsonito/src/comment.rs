use crate::error::{CommentError, CommentErrorKind, CommentSlot};
use crate::splice::{
    Green, Op, at_bol, attached_start, comma_after, doc_newline, document_starts_line,
    install_checked, kind, line_start, mk_tok, mk_ws, newline_before, non_trivia, rebuild,
    scan_trailing, ws_before,
};
use crate::syntax::SyntaxKind::*;
use crate::syntax::{SyntaxElement, SyntaxNode, SyntaxTree};
use itocore::comment::{CommentStyle, Marker};

struct Span {
    start: usize,
    end: usize,
}

fn verb(new: Option<&str>) -> &'static str {
    if new.is_some() { "set" } else { "remove" }
}

fn instead(item: &SyntaxNode, slot: CommentSlot) -> Option<CommentSlot> {
    let other = match slot {
        CommentSlot::Key => CommentSlot::Trailing,
        CommentSlot::Trailing => CommentSlot::Key,
        _ => return None,
    };
    locate_span(item, other).map(|_| other)
}

fn is_item(item: &SyntaxNode) -> bool {
    match (item.kind(), item.parent().map(|p| p.kind())) {
        (MEMBER, Some(OBJECT)) => true,
        (k, Some(ARRAY | DOCUMENT)) => k.is_value(),
        _ => false,
    }
}

fn comment_text(tok: &SyntaxElement) -> Option<String> {
    let t = tok.as_token()?;
    matches!(t.kind(), LINE_COMMENT | BLOCK_COMMENT)
        .then(|| itocore::comment::payload(t.text()).to_string())
}

fn join(ch: &[SyntaxElement], span: &Span) -> String {
    ch[span.start..span.end]
        .iter()
        .filter_map(comment_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn leading_span(ch: &[SyntaxElement], i: usize, parent: &SyntaxNode) -> Option<Span> {
    let bol = document_starts_line(parent);
    let ls = line_start(ch, i);
    if !at_bol(ch, ls, bol) {
        return None;
    }
    Some(Span {
        start: attached_start(ch, i, bol),
        end: ls,
    })
}

fn trailing_span(ch: &[SyntaxElement], i: usize, parent: &SyntaxNode) -> Option<Span> {
    let start = comma_after(ch, i, false).map_or(i + 1, |j| j + 1);
    let (end, nl) = scan_trailing(ch, start);

    let at_doc_end =
        parent.kind() == DOCUMENT && end == ch.len() && parent.next_sibling().is_none();
    (nl.is_some() || at_doc_end).then_some(Span { start, end })
}

fn key_span(ch: &[SyntaxElement]) -> Option<Span> {
    let colon = ch.iter().position(|e| e.kind() == COLON)?;
    let (end, nl) = scan_trailing(ch, colon + 1);
    nl.is_some().then_some(Span {
        start: colon + 1,
        end,
    })
}

fn opener_span(value: &SyntaxNode) -> Option<(SyntaxNode, Vec<SyntaxElement>, Span)> {
    if !matches!(value.kind(), OBJECT | ARRAY) {
        return None;
    }
    let ch: Vec<SyntaxElement> = value.children_with_tokens().collect();
    if !matches!(kind(&ch, 0), Some(L_BRACE | L_BRACKET)) {
        return None;
    }
    let (end, nl) = scan_trailing(&ch, 1);
    nl.is_some()
        .then(|| (value.clone(), ch, Span { start: 1, end }))
}

fn locate_span(
    item: &SyntaxNode,
    slot: CommentSlot,
) -> Option<(SyntaxNode, Vec<SyntaxElement>, Span)> {
    if slot == CommentSlot::Key {
        if item.kind() != MEMBER {
            return opener_span(item);
        }
        let ch: Vec<SyntaxElement> = item.children_with_tokens().collect();
        return match key_span(&ch) {
            Some(span) => Some((item.clone(), ch, span)),
            None => item
                .children()
                .find(|n| n.kind().is_value())
                .and_then(|v| opener_span(&v)),
        };
    }
    let container = item.parent()?;
    let ch: Vec<SyntaxElement> = container.children_with_tokens().collect();
    let span = match slot {
        CommentSlot::Leading => leading_span(&ch, item.index(), &container)?,
        CommentSlot::Trailing => trailing_span(&ch, item.index(), &container)?,
        _ => return None,
    };
    Some((container, ch, span))
}

pub(crate) fn read(item: &SyntaxNode, slot: CommentSlot) -> Option<String> {
    if !is_item(item) {
        return None;
    }
    let (_, ch, span) = locate_span(item, slot)?;
    let comments = &ch[span.start..span.end];
    comments
        .iter()
        .any(|e| e.kind().is_comment())
        .then(|| join(&ch, &span))
}

fn locate(tree: &SyntaxTree, item: &SyntaxNode) -> Option<SyntaxNode> {
    tree.root().descendants().find(|n| {
        n.kind() == item.kind() && n.text_range() == item.text_range() && n.text() == item.text()
    })
}

fn style_of(els: &[SyntaxElement]) -> CommentStyle {
    CommentStyle::first(
        els.iter()
            .filter_map(|e| e.as_token())
            .filter(|t| t.kind().is_comment())
            .map(|t| t.text()),
        Marker::Slashes,
    )
}

fn comment_line(
    style: CommentStyle,
    slot: CommentSlot,
    verb: &str,
    line: &str,
) -> Result<(crate::syntax::SyntaxKind, String), CommentError> {
    let kind = if style.marker == Marker::Block {
        BLOCK_COMMENT
    } else {
        LINE_COMMENT
    };
    Ok((kind, style.line(verb, slot, line)?))
}

fn padding(ch: &[SyntaxElement], span: &Span) -> String {
    let slice = &ch[span.start..span.end];
    let Some(c) = slice.iter().position(|e| e.kind().is_comment()) else {
        return " ".to_string();
    };
    slice[..c]
        .iter()
        .rev()
        .take_while(|e| e.kind() == WHITESPACE)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter_map(|e| e.as_token().map(|t| t.text().to_string()))
        .collect()
}

pub(crate) fn write(
    tree: &mut SyntaxTree,
    item: &SyntaxNode,
    slot: CommentSlot,
    new: Option<&str>,
) -> Result<(), CommentError> {
    let verb = verb(new);
    if let Some(t) = new {
        itocore::check_comment_text(slot, t)?;
    }
    let item = locate(tree, item).ok_or_else(|| {
        CommentError::of(
            verb,
            slot,
            CommentErrorKind::StaleHandle,
            "the handle does not point into this tree (it was edited, or is from another tree)",
        )
    })?;
    if !is_item(&item) {
        if new.is_none() {
            return Ok(());
        }
        return Err(CommentError::new(
            slot,
            CommentErrorKind::NoSlot { instead: None },
            "the node is not an array element, a member or a document's value",
        ));
    }
    let Some((container, ch, span)) = locate_span(&item, slot) else {
        if new.is_none() {
            return Ok(());
        }
        return Err(CommentError::new(
            slot,
            CommentErrorKind::NoSlot {
                instead: instead(&item, slot),
            },
            match slot {
                CommentSlot::Leading => "the item does not start its line",
                CommentSlot::Key => {
                    "there is no line end after the `:` or the opener of the value (it is not an object or array with a line break after its opener)"
                }
                _ => "something else follows the item on its line",
            },
        ));
    };

    if new.is_none()
        && !ch[span.start..span.end]
            .iter()
            .any(|e| e.kind().is_comment())
    {
        return Ok(());
    }
    let i = item.index();

    let shape = style_of(&ch[span.start..span.end]);
    let mut els: Vec<Green> = Vec::new();
    match (slot, new) {
        (CommentSlot::Leading, Some(t)) => {
            let indent = ws_before(&ch, i);
            let nl = if (0..i).any(|k| kind(&ch, k) == Some(NEWLINE)) {
                newline_before(&ch, i)
            } else {
                doc_newline(tree.root())
            };

            for line in t.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
                els.extend(mk_ws(&indent));
                let (k, text) = comment_line(shape, slot, verb, line)?;
                els.push(mk_tok(k, &text));
                els.push(mk_tok(NEWLINE, &nl));
            }
        }
        (_, Some(t)) => {
            els.extend(mk_ws(&padding(&ch, &span)));
            let (k, text) = comment_line(shape, slot, verb, t)?;
            els.push(mk_tok(k, &text));
        }
        (_, None) => {}
    }
    if span.start == span.end && els.is_empty() {
        return Ok(());
    }
    let mut ops = vec![Op::Delete(span.start..span.end)];
    if !els.is_empty() {
        ops.push(Op::Insert(span.end, els));
    }
    let (green, splices) = rebuild(&container, ops);
    let candidate = SyntaxNode::new_root(container.replace_with(green));
    if non_trivia(&candidate) != non_trivia(tree.root()) {
        return Err(CommentError::of(
            verb,
            slot,
            CommentErrorKind::Rejected,
            "the write would have changed more than comments",
        ));
    }
    let operation = if new.is_some() {
        "set a comment"
    } else {
        "remove a comment"
    };
    install_checked(
        tree,
        &candidate,
        splices,
        operation,
        |e| CommentError::of(verb, slot, CommentErrorKind::Rejected, e),
        |_| Ok(()),
    )
}
