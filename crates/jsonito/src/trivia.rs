use itocore::trivia::{first_token_difference, not_trivia};
use itocore::{TriviaError, TriviaErrorKind};

use crate::edit::TriviaOptions;
use crate::error::EditError;
use crate::lexer::lex;
use crate::splice::{
    Green, Items, Op, comma_after, doc_newline, document_starts_line, install_checked, kind,
    mk_tok, non_trivia, rebuild,
};
use crate::syntax::SyntaxKind::*;
use crate::syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxTree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Before,
    After,
    Inside,

    Comma,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapKind {
    Lines,

    Inline,

    Comma,

    Owned,
}

#[derive(Debug, Clone)]
pub(crate) struct Gap {
    pub(crate) container: SyntaxNode,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: GapKind,
}

fn no_gap(verb: &str, why: impl std::fmt::Display) -> TriviaError {
    TriviaError::of(verb, TriviaErrorKind::NoGap, why)
}

fn is_ws_or_block(k: Option<SyntaxKind>) -> bool {
    k.is_some_and(|k| k == WHITESPACE || k == BLOCK_COMMENT)
}

fn after_comma(ch: &[SyntaxElement], from: usize) -> usize {
    comma_after(ch, from, true).map_or(from + 1, |j| j + 1)
}

fn span(
    container: &SyntaxNode,
    ch: &[SyntaxElement],
    s: usize,
    stop: usize,
    has_prev_line: bool,
    verb: &str,
) -> Result<Gap, TriviaError> {
    if !ch[s..stop].iter().all(|e| e.kind().is_trivia()) {
        return Err(no_gap(
            verb,
            "the text there is not well-formed (the tree has parse errors)",
        ));
    }
    let first_nl = (s..stop).find(|&i| kind(ch, i) == Some(NEWLINE));
    let inline = |s, stop| {
        let owned = stop == ch.len()
            && container.kind() == DOCUMENT
            && ch[s..stop].iter().any(|e| e.kind() == LINE_COMMENT);
        Gap {
            container: container.clone(),
            start: s,
            end: stop,
            kind: if owned {
                GapKind::Owned
            } else {
                GapKind::Inline
            },
        }
    };

    let gs = match (has_prev_line, first_nl) {
        (true, None) => return Ok(inline(s, stop)),
        (true, Some(n)) => n + 1,
        (false, _) => s,
    };

    let mut ge = stop;
    if stop < ch.len() {
        while ge > gs && is_ws_or_block(kind(ch, ge - 1)) {
            ge -= 1;
        }
        if ge > gs && kind(ch, ge - 1) != Some(NEWLINE) {
            return Err(no_gap(verb, "the line structure there is not plain"));
        }
    }
    Ok(Gap {
        container: container.clone(),
        start: gs,
        end: ge,
        kind: GapKind::Lines,
    })
}

pub(crate) fn find(node: &SyntaxNode, slot: Slot, verb: &str) -> Result<Gap, TriviaError> {
    if slot == Slot::Inside {
        let it = Items::of(node);
        if !matches!(node.kind(), OBJECT | ARRAY) {
            return Err(no_gap(
                verb,
                "only an empty object or array has a gap inside it",
            ));
        }
        if !it.items.is_empty() {
            return Err(no_gap(
                verb,
                "the container has items; address the gap before or after one of them",
            ));
        }
        if it.close == it.ch.len() {
            return Err(no_gap(verb, "the container is not closed"));
        }
        return span(node, &it.ch, 1, it.close, true, verb);
    }
    let container = node
        .parent()
        .filter(|p| matches!(p.kind(), OBJECT | ARRAY | DOCUMENT))
        .ok_or_else(|| no_gap(verb, "the node is not an item of a container"))?;
    let it = Items::of(&container);
    let k = it
        .items
        .iter()
        .position(|&c| c == node.index())
        .ok_or_else(|| no_gap(verb, "the node is not an item of a container"))?;
    let ch = &it.ch;
    let is_doc = container.kind() == DOCUMENT;
    let closed = !is_doc && it.close < ch.len();
    if !is_doc && !closed {
        return Err(no_gap(verb, "the container is not closed"));
    }
    if slot == Slot::Comma {
        if is_doc {
            return Err(no_gap(
                verb,
                "the values of a stream are not separated by commas",
            ));
        }
        let Some(j) = comma_after(ch, node.index(), true) else {
            return Err(no_gap(
                verb,
                "no comma follows the item (the text after it is the gap after the item)",
            ));
        };
        return Ok(Gap {
            container: container.clone(),
            start: node.index() + 1,
            end: j,
            kind: GapKind::Comma,
        });
    }
    let before = |k: usize| -> Result<Gap, TriviaError> {
        let c = it.items[k];
        let (s, prev_line) = if k > 0 {
            (after_comma(ch, it.items[k - 1]), true)
        } else if is_doc {
            (
                usize::from(kind(ch, 0) == Some(BOM)),
                !document_starts_line(&container),
            )
        } else {
            (1, true)
        };
        span(&container, ch, s, c, prev_line, verb)
    };
    match slot {
        Slot::Before => before(k),
        Slot::After if k + 1 < it.items.len() => before(k + 1),
        Slot::After => {
            if is_doc && container.next_sibling().is_some() {
                return Err(no_gap(
                    verb,
                    "the trivia after a document that another follows is that document's header",
                ));
            }
            let stop = if is_doc { ch.len() } else { it.close };
            span(
                &container,
                ch,
                after_comma(ch, it.items[k]),
                stop,
                true,
                verb,
            )
        }
        Slot::Inside | Slot::Comma => unreachable!("handled above"),
    }
}

pub(crate) fn split_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(std::mem::take(&mut cur));
            }
            '\n' => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn split_exact(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = split_lines(text);
    if text.ends_with(['\n', '\r']) {
        out.push(String::new());
    }
    out
}

fn gap_text(gap: &Gap) -> String {
    gap.container
        .children_with_tokens()
        .skip(gap.start)
        .take(gap.end - gap.start)
        .map(|e| match e {
            SyntaxElement::Token(t) => t.text().to_string(),
            SyntaxElement::Node(n) => n.text().to_string(),
        })
        .collect()
}

pub(crate) fn read_gap(gap: &Gap) -> Vec<String> {
    match gap.kind {
        GapKind::Owned => Vec::new(),
        GapKind::Comma => split_exact(&gap_text(gap)),
        _ => split_lines(&gap_text(gap)),
    }
}

fn locate_offset(lines: &[String], eol: &str, off: usize) -> (usize, usize) {
    let mut start = 0;
    for (i, l) in lines.iter().enumerate() {
        let end = start + l.len();
        if off <= end || i + 1 == lines.len() {
            let col = l
                .char_indices()
                .take_while(|(b, _)| start + b < off)
                .count();
            return (i + 1, col + 1);
        }
        start = end + eol.len();
    }
    (1, 1)
}

fn lex_trivia(
    lines: &[String],
    eol: &str,
    text: &str,
    opts: &TriviaOptions,
) -> Result<Vec<(SyntaxKind, String)>, TriviaError> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let not_trivia = |off: usize, found: &str, hint: &str| {
            let (line, col) = locate_offset(lines, eol, off);
            not_trivia(
                line,
                col,
                found,
                format!("line {line}, column {col}: {hint}"),
            )
        };
        match lex(text, pos) {
            Ok(Some((k, end))) => {
                let tok = &text[pos..end];
                match k {
                    WHITESPACE | NEWLINE => {}
                    LINE_COMMENT | BLOCK_COMMENT if opts.comments => {}
                    LINE_COMMENT | BLOCK_COMMENT => {
                        let (line, col) = locate_offset(lines, eol, pos);
                        return Err(itocore::trivia::comments_disabled(
                            line,
                            col,
                            tok,
                            format!(
                                "line {line}, column {col}: comments are not allowed in strict JSON (this document is parsed without comments; enable the comments/JSONC option to write them)"
                            ),
                        ));
                    }
                    _ => {
                        return Err(not_trivia(
                            pos,
                            tok,
                            "only whitespace and comments can be trivia, this is a token of the value",
                        ));
                    }
                }
                out.push((k, tok.to_string()));
                pos = end;
            }
            Ok(None) => break,
            Err(e) => {
                let off = usize::try_from(u32::from(e.error.offset)).unwrap_or(pos);
                let hint = if text[off..].starts_with("/*") {
                    "unterminated block comment"
                } else {
                    "only whitespace and comments can be trivia"
                };
                return Err(not_trivia(off, &text[off..], hint));
            }
        }
    }
    Ok(out)
}

pub(crate) fn write(
    tree: &mut SyntaxTree,
    node: &SyntaxNode,
    slot: Slot,
    lines: &[String],
    opts: &TriviaOptions,
) -> Result<(), EditError> {
    let eol = doc_newline(tree.root());
    let gap = find(node, slot, "set")?;
    let rejected = |e: EditError| -> EditError {
        match e {
            EditError::Internal(i) => TriviaError::new(
                TriviaErrorKind::ChangesValue {
                    detail: i.to_string(),
                },
                "the document would no longer parse",
            )
            .into(),
            other => other,
        }
    };

    let text = match gap.kind {
        GapKind::Lines => lines
            .iter()
            .map(|l| format!("{l}{eol}"))
            .collect::<String>(),
        GapKind::Inline | GapKind::Owned => lines.concat(),
        GapKind::Comma => lines.join(&eol),
    };
    let tokens = lex_trivia(lines, &eol, &text, opts)?;
    if gap.kind == GapKind::Comma {
        if gap_text(&gap) == text {
            return Ok(());
        }
    } else if read_gap(&gap) == lines {
        return Ok(());
    }
    let why = match gap.kind {
        GapKind::Owned => {
            Some("the comment after the value on its line is its trailing comment, not trivia")
        }
        GapKind::Inline if lines.len() > 1 || tokens.iter().any(|(k, _)| *k == LINE_COMMENT) => {
            Some(
                "the gap shares its line with the tokens around it (compact JSON): line comments and several lines would need line breaks, which would reflow the document",
            )
        }
        GapKind::Comma
            if !gap_text(&gap).contains(['\n', '\r'])
                && (lines.len() > 1 || tokens.iter().any(|(k, _)| *k == LINE_COMMENT)) =>
        {
            Some(
                "the item and its comma share a line: several lines would need line breaks, which would reflow the document",
            )
        }
        _ => None,
    };
    if let Some(why) = why {
        return Err(no_gap("set", why).into());
    }
    if gap.kind == GapKind::Comma
        && let Some(last) = lines.last()
        && let Ok(last_tokens) = lex_trivia(std::slice::from_ref(last), &eol, last, opts)
        && let Some((_, c)) = last_tokens.iter().find(|(k, _)| *k == LINE_COMMENT)
    {
        let col = last
            .find(c.as_str())
            .map_or(1, |b| last[..b].chars().count() + 1);
        return Err(itocore::trivia::swallows_following(
                lines.len(),
                col,
                c,
                format!(
                    "line {}, column {col}: a line comment on the last line would swallow the comma that follows",
                    lines.len()
                ),
            )
            .into());
    }
    let greens: Vec<Green> = tokens.iter().map(|(k, t)| mk_tok(*k, t)).collect();
    let mut ops = Vec::new();
    if gap.start < gap.end {
        ops.push(Op::Delete(gap.start..gap.end));
    }
    if !greens.is_empty() {
        ops.push(Op::Insert(gap.end, greens));
    }
    let (green, splices) = rebuild(&gap.container, ops);
    let candidate = SyntaxNode::new_root(gap.container.replace_with(green));
    let old = non_trivia(tree.root());
    install_checked(
        tree,
        &candidate,
        splices,
        "set trivia",
        rejected,
        |reparsed| {
            let new = non_trivia(reparsed.root());
            if old == new {
                return Ok(());
            }
            let detail = first_token_difference(&old, &new).unwrap_or_default();
            Err(TriviaError::new(
                TriviaErrorKind::ChangesValue {
                    detail: detail.clone(),
                },
                format!("it would change the document's content: {detail}"),
            )
            .into())
        },
    )
}
