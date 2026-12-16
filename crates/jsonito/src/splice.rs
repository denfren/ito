use std::ops::Range;

use itocore::commit::{ErrorKey, Splice, SpliceMap, check};
use itocore::text_size;
use rowan::{GreenNode, GreenToken, Language, NodeOrToken, TextRange, TextSize};

use crate::error::{
    EditError, Internal, InvalidInput, ParseError, ParseErrorKind, Unrepresentable,
};
use crate::parser::{documents_in, reparse};
use crate::syntax::SyntaxKind::{self, *};
use crate::syntax::{JsonLang, SyntaxElement, SyntaxNode, SyntaxTree, emit_node};

pub(crate) type Green = NodeOrToken<GreenNode, GreenToken>;

pub(crate) enum Op {
    Insert(usize, Vec<Green>),
    Delete(Range<usize>),
}

pub(crate) fn to_green(el: &SyntaxElement) -> Green {
    match el {
        NodeOrToken::Node(n) => NodeOrToken::Node(n.green().to_owned()),
        NodeOrToken::Token(t) => NodeOrToken::Token(t.green().to_owned()),
    }
}

pub(crate) fn mk_tok(kind: SyntaxKind, text: &str) -> Green {
    NodeOrToken::Token(GreenToken::new(JsonLang::kind_to_raw(kind), text))
}

pub(crate) fn mk_ws(text: &str) -> Vec<Green> {
    if text.is_empty() {
        vec![]
    } else {
        vec![mk_tok(WHITESPACE, text)]
    }
}

pub(crate) fn rebuild(container: &SyntaxNode, ops: Vec<Op>) -> (GreenNode, Vec<Splice>) {
    let ch: Vec<SyntaxElement> = container.children_with_tokens().collect();
    let at = |i: usize| -> usize {
        usize::from(
            ch.get(i)
                .map_or_else(|| container.text_range().end(), |e| e.text_range().start()),
        )
    };
    let splices = ops
        .iter()
        .map(|op| match op {
            Op::Insert(i, els) => {
                let len: usize = els.iter().map(green_len).sum();
                Splice::new(TextRange::empty(text_size(at(*i))), text_size(len))
            }
            Op::Delete(r) => Splice::new(
                itocore::text_range(at(r.start)..at(r.end)),
                TextSize::from(0),
            ),
        })
        .collect();
    let mut out: Vec<Green> = Vec::new();
    for i in 0..=ch.len() {
        for op in &ops {
            if let Op::Insert(p, els) = op
                && *p == i
            {
                out.extend(els.iter().cloned());
            }
        }
        if i < ch.len()
            && !ops
                .iter()
                .any(|o| matches!(o, Op::Delete(r) if r.contains(&i)))
        {
            out.push(to_green(&ch[i]));
        }
    }
    (
        GreenNode::new(JsonLang::kind_to_raw(container.kind()), out),
        splices,
    )
}

pub(crate) fn green_len(g: &Green) -> usize {
    match g {
        NodeOrToken::Node(n) => usize::from(n.text_len()),
        NodeOrToken::Token(t) => t.text().len(),
    }
}

pub(crate) fn install(
    tree: &mut SyntaxTree,
    container: &SyntaxNode,
    (green, splices): (GreenNode, Vec<Splice>),
    operation: &'static str,
) -> Result<(), EditError> {
    let candidate = SyntaxNode::new_root(container.replace_with(green));
    install_checked(tree, &candidate, splices, operation, |e| e, |_| Ok(()))
}

pub(crate) fn install_checked<E>(
    tree: &mut SyntaxTree,
    candidate: &SyntaxNode,
    splices: Vec<Splice>,
    operation: &'static str,
    map_err: impl FnOnce(EditError) -> E,
    accept: impl FnOnce(&SyntaxTree) -> Result<(), E>,
) -> Result<(), E> {
    let reparsed = commit(tree, candidate, splices, operation).map_err(map_err)?;
    accept(&reparsed)?;
    tree.replace(reparsed.root().clone(), reparsed.errors().to_vec());
    Ok(())
}

pub(crate) fn non_trivia(root: &SyntaxNode) -> Vec<(SyntaxKind, String)> {
    root.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
        .map(|t| (t.kind(), t.text().to_string()))
        .collect()
}

pub(crate) fn commit(
    tree: &SyntaxTree,
    candidate: &SyntaxNode,
    splices: Vec<Splice>,
    operation: &'static str,
) -> Result<SyntaxTree, EditError> {
    let map = SpliceMap::new(splices)
        .map_err(|e| Internal::new(format!("{operation}: inconsistent edit ranges: {e}")))?;
    let text = emit_node(candidate);
    let reparsed = reparse(&text, tree.parse_options());
    let keys = |errors: &[ParseError]| -> Vec<ErrorKey<ParseErrorKind>> {
        errors
            .iter()
            .map(|e| ErrorKey::new(e.kind, e.offset))
            .collect()
    };
    let result = check(&keys(tree.errors()), &keys(reparsed.errors()), &map);
    let docs_before = documents_in(tree.root());
    if result.is_ok() && documents_in(reparsed.root()) == docs_before {
        return Ok(reparsed);
    }
    let Some(e) = result.first_new().map(|i| &reparsed.errors()[i]) else {
        return Err(Internal::new(format!(
            "{operation} would have changed the number of documents: {text:?}"
        ))
        .into());
    };
    if let ParseErrorKind::DepthLimit { max_depth } = e.kind {
        return Err(InvalidInput::value(format!(
            "the value would nest the document deeper than its limit of {max_depth} levels"
        ))
        .into());
    }
    if tree.has_errors() {
        return Err(Unrepresentable::new(
            operation,
            format!(
                "the document already has parse errors, and the edit would add one: {}",
                e.message
            ),
        )
        .into());
    }
    Err(Internal::new(format!(
        "{operation} would have made the document invalid ({e}): {text:?}"
    ))
    .into())
}

pub(crate) struct Items {
    pub(crate) ch: Vec<SyntaxElement>,

    pub(crate) items: Vec<usize>,

    pub(crate) close: usize,
}

impl Items {
    pub(crate) fn index_of(&self, item: &SyntaxNode) -> Result<usize, EditError> {
        self.items
            .iter()
            .position(|&c| c == item.index())
            .ok_or_else(|| Internal::new("an item is not listed in its container").into())
    }

    pub(crate) fn of(container: &SyntaxNode) -> Items {
        let ch: Vec<SyntaxElement> = container.children_with_tokens().collect();
        let items = ch
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, NodeOrToken::Node(n) if n.kind() == MEMBER || n.kind().is_value()))
            .map(|(i, _)| i)
            .collect();

        let close = match ch.last() {
            Some(e) if matches!(e.kind(), R_BRACE | R_BRACKET) => ch.len() - 1,
            _ => ch.len(),
        };
        Items { ch, items, close }
    }
}

pub(crate) fn kind(ch: &[SyntaxElement], i: usize) -> Option<SyntaxKind> {
    ch.get(i).map(|e| e.kind())
}

pub(crate) fn text(ch: &[SyntaxElement], i: usize) -> String {
    match &ch[i] {
        NodeOrToken::Token(t) => t.text().to_string(),
        NodeOrToken::Node(n) => n.text().to_string(),
    }
}

pub(crate) fn prev_nonws(ch: &[SyntaxElement], i: usize) -> Option<usize> {
    let mut j = i.checked_sub(1)?;
    while kind(ch, j) == Some(WHITESPACE) {
        j = j.checked_sub(1)?;
    }
    Some(j)
}

pub(crate) fn own_line(ch: &[SyntaxElement], i: usize) -> bool {
    prev_nonws(ch, i).is_some_and(|j| kind(ch, j) == Some(NEWLINE))
}

pub(crate) fn ws_before(ch: &[SyntaxElement], i: usize) -> String {
    if i > 0 && kind(ch, i - 1) == Some(WHITESPACE) {
        text(ch, i - 1)
    } else {
        String::new()
    }
}

pub(crate) fn line_start(ch: &[SyntaxElement], i: usize) -> usize {
    if i > 0 && kind(ch, i - 1) == Some(WHITESPACE) {
        i - 1
    } else {
        i
    }
}

pub(crate) fn at_bol(ch: &[SyntaxElement], i: usize, start_bol: bool) -> bool {
    match i.checked_sub(1) {
        None => start_bol,
        Some(p) => kind(ch, p) == Some(NEWLINE) || (start_bol && kind(ch, p) == Some(BOM)),
    }
}

pub(crate) fn document_starts_line(container: &SyntaxNode) -> bool {
    container.kind() == DOCUMENT
        && container
            .prev_sibling()
            .is_none_or(|p| p.last_token().is_some_and(|t| t.kind() == NEWLINE))
}

pub(crate) fn attached_start(ch: &[SyntaxElement], i: usize, start_bol: bool) -> usize {
    attached_start_from(ch, line_start(ch, i), start_bol)
}

pub(crate) fn line_head(ch: &[SyntaxElement], i: usize) -> Option<usize> {
    let mut j = i;
    while j > 0 && kind(ch, j - 1).is_some_and(|k| k == WHITESPACE || k == BLOCK_COMMENT) {
        j -= 1;
    }
    (j > 0 && kind(ch, j - 1) == Some(NEWLINE)).then_some(j)
}

#[allow(clippy::while_let_loop)]
pub(crate) fn attached_start_from(ch: &[SyntaxElement], s: usize, start_bol: bool) -> usize {
    let mut s = s;
    loop {
        let Some(nl) = s.checked_sub(1).filter(|&n| kind(ch, n) == Some(NEWLINE)) else {
            break;
        };

        let Some(c) = prev_nonws(ch, nl) else { break };
        if !kind(ch, c).is_some_and(SyntaxKind::is_comment) {
            break;
        }
        let cs = line_start(ch, c);
        if !at_bol(ch, cs, start_bol) {
            break;
        }
        s = cs;
    }
    s
}

pub(crate) fn scan_trailing(ch: &[SyntaxElement], from: usize) -> (usize, Option<usize>) {
    let mut j = from;
    while kind(ch, j).is_some_and(|k| k == WHITESPACE || k.is_comment()) {
        j += 1;
    }
    (j, (kind(ch, j) == Some(NEWLINE)).then_some(j))
}

pub(crate) fn newline_before(ch: &[SyntaxElement], i: usize) -> String {
    match prev_nonws(ch, i) {
        Some(j) if kind(ch, j) == Some(NEWLINE) => text(ch, j),
        _ => "\n".to_string(),
    }
}

pub(crate) fn doc_newline(root: &SyntaxNode) -> String {
    root.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == NEWLINE)
        .map_or_else(|| "\n".to_string(), |t| t.text().to_string())
}

pub(crate) fn doc_unit(root: &SyntaxNode) -> String {
    root.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == WHITESPACE)
        .find(|t| {
            t.prev_token().is_some_and(|p| p.kind() == NEWLINE)
                && t.next_token().is_some_and(|n| !n.kind().is_trivia())
        })
        .map_or_else(|| "  ".to_string(), |t| t.text().to_string())
}

pub(crate) fn doc_is_pretty(root: &SyntaxNode) -> bool {
    root.descendants()
        .filter(|n| n.kind() == MEMBER || n.kind().is_value())
        .filter(|n| matches!(n.parent().map(|p| p.kind()), Some(OBJECT | ARRAY)))
        .any(|n| {
            let mut p = n.prev_sibling_or_token();
            while let Some(e) = &p {
                if e.kind() != WHITESPACE {
                    break;
                }
                p = e.prev_sibling_or_token();
            }
            p.is_some_and(|e| e.kind() == NEWLINE)
        })
}

pub(crate) fn base_indent(container: &SyntaxNode) -> String {
    let mut first = None;
    let mut cur = container.first_token().and_then(|t| t.prev_token());
    while let Some(t) = cur {
        if t.kind() == NEWLINE {
            break;
        }
        cur = t.prev_token();
        first = Some(t);
    }
    match first {
        Some(t) if t.kind() == WHITESPACE => t.text().to_string(),
        _ => String::new(),
    }
}

pub(crate) fn colon_ws(member: &SyntaxNode) -> String {
    let mut after = false;
    for e in member.children_with_tokens() {
        match e.kind() {
            COLON => after = true,
            WHITESPACE if after => {
                return e
                    .as_token()
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
            }
            _ if after => break,
            _ => {}
        }
    }
    String::new()
}

pub(crate) fn comma_before(ch: &[SyntaxElement], c: usize) -> Option<usize> {
    (0..c).rev().find(|&k| kind(ch, k) == Some(COMMA))
}

pub(crate) fn comma_after(ch: &[SyntaxElement], c: usize, across_lines: bool) -> Option<usize> {
    let mut j = c + 1;
    while kind(ch, j).is_some_and(|k| {
        if across_lines {
            k.is_trivia()
        } else {
            k == WHITESPACE || k == BLOCK_COMMENT
        }
    }) {
        j += 1;
    }
    (kind(ch, j) == Some(COMMA)).then_some(j)
}
