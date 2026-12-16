use std::ops::Range;

use crate::ast::path::{Missing, locate};
use crate::ast::{AstNode, PathError, Stream, entries};
use crate::edit::reparse::text_of;
use crate::shared::{break_len, end_of, line_end, lines_with_breaks, start_of};
use crate::syntax::tree_utils::{line_start, next_token, prev_token};
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use crate::{Seg, SyntaxTree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapSlot {
    Before,
    After,
    Inside,
}

impl GapSlot {
    pub(crate) fn name(self) -> &'static str {
        match self {
            GapSlot::Before => "before",
            GapSlot::After => "after",
            GapSlot::Inside => "inside",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Line {
    pub(crate) range: Range<usize>,

    pub(crate) text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Gap {
    pub(crate) start: usize,

    pub(crate) end: usize,

    pub(crate) needs_break: bool,

    pub(crate) same_line: bool,
    pub(crate) lines: Vec<Line>,

    pub(crate) indent: String,

    pub(crate) after_block_scalar: bool,
}

impl Gap {
    pub(crate) fn read(&self) -> Vec<String> {
        self.lines
            .iter()
            .map(|l| {
                l.text
                    .strip_prefix(self.indent.as_str())
                    .unwrap_or(&l.text)
                    .to_string()
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Resolve {
    Missing(Missing),

    NoGap(String),
}

impl From<String> for Resolve {
    fn from(reason: String) -> Self {
        Resolve::NoGap(reason)
    }
}

impl From<&str> for Resolve {
    fn from(reason: &str) -> Self {
        Resolve::NoGap(reason.to_string())
    }
}

pub fn trivia_before(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<Vec<String>>, PathError> {
    read(tree, path, GapSlot::Before)
}

pub fn trivia_after(tree: &SyntaxTree, path: &[Seg<'_>]) -> Result<Option<Vec<String>>, PathError> {
    read(tree, path, GapSlot::After)
}

pub fn trivia_inside(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
) -> Result<Option<Vec<String>>, PathError> {
    read(tree, path, GapSlot::Inside)
}

fn read(
    tree: &SyntaxTree,
    path: &[Seg<'_>],
    slot: GapSlot,
) -> Result<Option<Vec<String>>, PathError> {
    match resolve(tree, &text_of(tree), path, slot) {
        Ok(gap) => Ok(Some(gap.read())),
        Err(Resolve::NoGap(_)) => Ok(None),
        Err(Resolve::Missing(missing)) => Err(missing.error(path)),
    }
}

pub(crate) fn resolve(
    tree: &SyntaxTree,
    src: &str,
    path: &[Seg<'_>],
    slot: GapSlot,
) -> Result<Gap, Resolve> {
    let is_document_path = matches!(path, [] | [Seg::Document(0)]);
    let no_documents =
        Stream::cast(tree.root().clone()).is_some_and(|s| s.documents().next().is_none());
    if no_documents && is_document_path {
        return match slot {
            GapSlot::Inside => Ok(between(src, None, None, String::new())),
            _ => Err(Resolve::NoGap(
                "the stream has no document; the only gap is the one inside it".into(),
            )),
        };
    }
    let found = locate(tree, path).map_err(Resolve::Missing)?;
    let value = found.node.as_ref().map(|n| n.syntax().clone());
    gap_of(src, &found.holder, value.as_ref(), slot)
}

pub(crate) fn gap_of(
    src: &str,
    holder: &SyntaxNode,
    value: Option<&SyntaxNode>,
    slot: GapSlot,
) -> Result<Gap, Resolve> {
    if slot == GapSlot::Inside
        && let Some(v) = value
        && v.kind().is_flow()
        && entries(v).next().is_none()
    {
        let open = first_sig(v).ok_or("the collection has no tokens")?;
        let close = next_sig(&open);
        return Ok(between(src, Some(&open), close.as_ref(), String::new()));
    }
    match holder.kind() {
        SyntaxKind::DOCUMENT => document_gap(src, holder, slot),
        SyntaxKind::BLOCK_MAPPING_ENTRY
        | SyntaxKind::BLOCK_SEQUENCE_ENTRY
        | SyntaxKind::FLOW_MAPPING_ENTRY
        | SyntaxKind::FLOW_SEQUENCE_ENTRY => entry_gap(src, holder, slot),
        other => Err(Resolve::NoGap(format!("{other:?} has no gaps"))),
    }
}

fn entry_gap(src: &str, entry: &SyntaxNode, slot: GapSlot) -> Result<Gap, Resolve> {
    let flow = in_flow(entry);
    let first = first_sig(entry).ok_or("the entry has no tokens")?;
    match slot {
        GapSlot::Before => {
            let prev = prev_sig(&first);
            let indent = if flow {
                String::new()
            } else {
                line_prefix(src, &first)
            };
            Ok(between(src, prev.as_ref(), Some(&first), indent))
        }
        GapSlot::After => {
            let mut last = last_sig(entry).ok_or("the entry has no tokens")?;
            if flow && let Some(comma) = next_sig(&last).filter(|t| t.kind() == SyntaxKind::COMMA) {
                last = comma;
            }
            let next = next_sig(&last);
            let indent = if flow {
                String::new()
            } else {
                indent_of(src, &first)
            };
            Ok(between(src, Some(&last), next.as_ref(), indent))
        }
        GapSlot::Inside => {
            let kind = match entry.kind() {
                SyntaxKind::BLOCK_MAPPING_ENTRY | SyntaxKind::FLOW_MAPPING_ENTRY => {
                    SyntaxKind::COLON
                }
                SyntaxKind::BLOCK_SEQUENCE_ENTRY => SyntaxKind::DASH,
                _ => return Err("a flow sequence item has no `key:` line to be a gap after".into()),
            };
            let mut head = entry
                .children_with_tokens()
                .filter_map(|el| el.into_token())
                .find(|t| t.kind() == kind)
                .ok_or("the entry has no indicator, so its value does not start on a later line")?;

            while let Some(t) = next_sig(&head).filter(|t| {
                matches!(t.kind(), SyntaxKind::ANCHOR | SyntaxKind::TAG)
                    && !src[end_of(&head)..start_of(t)].contains(['\n', '\r'])
            }) {
                head = t;
            }
            let next =
                next_sig(&head).filter(|t| start_of(t) < usize::from(entry.text_range().end()));
            let Some(next) = next else {
                return Err("the entry has no value after its indicator".into());
            };
            let indent = if flow {
                String::new()
            } else {
                line_prefix(src, &next)
            };
            let gap = between(src, Some(&head), Some(&next), indent);
            if gap.same_line {
                return Err("the value starts on the line of the indicator".into());
            }
            Ok(gap)
        }
    }
}

fn document_gap(src: &str, doc: &SyntaxNode, slot: GapSlot) -> Result<Gap, Resolve> {
    match slot {
        GapSlot::Before => {
            let first = first_sig(doc).ok_or("the document has no tokens")?;
            let prev = prev_sig(&first);
            Ok(between(src, prev.as_ref(), Some(&first), String::new()))
        }
        GapSlot::After => {
            let last = last_sig(doc).ok_or("the document has no tokens")?;
            let next = next_sig(&last);
            Ok(between(src, Some(&last), next.as_ref(), String::new()))
        }
        GapSlot::Inside => {
            let marker = doc
                .children_with_tokens()
                .filter_map(|el| el.into_token())
                .find(|t| t.kind() == SyntaxKind::DIRECTIVES_END)
                .ok_or(
                    "the document has no `---`: the lines above its content are the gap \
                     before it (or before its first entry)",
                )?;
            let next = next_sig(&marker);
            let gap = between(src, Some(&marker), next.as_ref(), String::new());
            if gap.same_line {
                return Err("the content starts on the line of the `---`".into());
            }
            Ok(gap)
        }
    }
}

pub(crate) fn between(
    src: &str,
    prev: Option<&SyntaxToken>,
    next: Option<&SyntaxToken>,
    indent: String,
) -> Gap {
    let mut needs_break = false;
    let start = match prev {
        None => bom_len(src),
        Some(p) => {
            let end = end_of(p);
            if src[..end].ends_with(['\n', '\r']) {
                end - chomped_blank_len(p, &src[start_of(p)..end])
            } else {
                let at = line_end(src, end);
                match break_len(&src[at..]) {
                    Some(len) => at + len,
                    None => {
                        needs_break = true;
                        src.len()
                    }
                }
            }
        }
    };

    let end = match next {
        Some(n) => {
            let at = start_of(n);
            src[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1)
        }
        None => src.len(),
    };
    let end = if prev.is_none() { end.max(start) } else { end };
    let same_line = next.is_some() && end < start;
    let (start, end) = if same_line {
        (start, start)
    } else {
        (start, end)
    };
    Gap {
        start,
        end,
        needs_break,
        same_line,
        lines: split_lines(src, start, end),
        indent,
        after_block_scalar: prev.is_some_and(is_chomping_block_scalar),
    }
}

fn chomped_blank_len(token: &SyntaxToken, text: &str) -> usize {
    if !token.kind().is_block_scalar() {
        return 0;
    }

    let header = token
        .parent()
        .and_then(|scalar| first_sig(&scalar))
        .map(|t| t.text().to_string())
        .unwrap_or_default();
    let indicators = &header[..crate::lexer::block_scalar_indicators_len(&header)];
    if indicators.contains('+') {
        return 0;
    }

    let mut lens = Vec::new();
    let mut rest = text;
    loop {
        let n = if rest.ends_with("\r\n") {
            2
        } else if rest.ends_with(['\n', '\r']) {
            1
        } else {
            break;
        };
        lens.push(n);
        rest = &rest[..rest.len() - n];
    }
    lens.iter().sum::<usize>() - lens.last().copied().unwrap_or(0)
}

fn is_chomping_block_scalar(token: &SyntaxToken) -> bool {
    if !token.kind().is_block_scalar() {
        return false;
    }
    let header = token
        .parent()
        .and_then(|scalar| first_sig(&scalar))
        .map(|t| t.text().to_string())
        .unwrap_or_default();
    !header[..crate::lexer::block_scalar_indicators_len(&header)].contains('+')
}

fn bom_len(src: &str) -> usize {
    if src.starts_with('\u{FEFF}') {
        '\u{FEFF}'.len_utf8()
    } else {
        0
    }
}

fn split_lines(src: &str, start: usize, end: usize) -> Vec<Line> {
    let mut at = start;
    lines_with_breaks(&src[start..end])
        .map(|(text, brk)| {
            let range = at..at + text.len() + brk.len();
            at = range.end;
            Line {
                range,
                text: text.to_string(),
            }
        })
        .collect()
}

fn is_sig(t: &SyntaxToken) -> bool {
    !t.kind().is_trivia() && t.kind() != SyntaxKind::BOM
}

pub(crate) fn first_sig(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .find(is_sig)
}

pub(crate) fn last_sig(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(is_sig)
        .last()
}

fn next_sig(token: &SyntaxToken) -> Option<SyntaxToken> {
    let mut cur = next_token(token);
    while let Some(t) = cur {
        if is_sig(&t) {
            return Some(t);
        }
        cur = next_token(&t);
    }
    None
}

fn prev_sig(token: &SyntaxToken) -> Option<SyntaxToken> {
    let mut cur = prev_token(token);
    while let Some(t) = cur {
        if is_sig(&t) {
            return Some(t);
        }
        cur = prev_token(&t);
    }
    None
}

pub(super) fn in_flow(entry: &SyntaxNode) -> bool {
    entry.parent().is_some_and(|p| p.kind().is_flow())
}

fn line_prefix(src: &str, token: &SyntaxToken) -> String {
    let at = start_of(token);
    src[line_start(src, at)..at].to_string()
}

fn indent_of(src: &str, token: &SyntaxToken) -> String {
    let prefix = line_prefix(src, token);
    if prefix.chars().all(|c| c == ' ' || c == '\t') {
        prefix
    } else {
        " ".repeat(prefix.chars().count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(src: &str, path: &[Seg<'_>], slot: GapSlot) -> Option<Vec<String>> {
        let tree = crate::parse(src).unwrap();
        resolve(&tree, &text_of(&tree), path, slot)
            .ok()
            .map(|g| g.read())
    }

    fn lines(l: &[&str]) -> Option<Vec<String>> {
        Some(l.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn the_gap_starts_after_the_line_of_the_previous_token() {
        let src = "a: 1 # t\n# c\nb: 2\n";
        let tree = crate::parse(src).unwrap();
        let gap = resolve(&tree, src, &[Seg::key("b")], GapSlot::Before).unwrap();
        assert_eq!(&src[gap.start..gap.end], "# c\n");
        assert!(!gap.same_line && !gap.needs_break);
        assert_eq!(gap.lines[0].range, 9..13);
    }

    #[test]
    fn crlf_and_chomping() {
        let b = [Seg::key("b")];
        assert_eq!(
            read("a: |\r\n  x\r\n\r\n\r\nb: 1\r\n", &b, GapSlot::Before),
            lines(&["", ""])
        );
        assert_eq!(
            read("a: |+\r\n  x\r\n\r\nb: 1\r\n", &b, GapSlot::Before),
            lines(&[])
        );

        assert_eq!(
            read("a: |+ # c\n  x\n\nb: 1\n", &b, GapSlot::Before),
            lines(&[])
        );
        assert_eq!(
            read("a: | # c\n  x\n\nb: 1\n", &b, GapSlot::Before),
            lines(&[""])
        );

        assert_eq!(
            read("a: |\n  x\n \nb: 1\n", &b, GapSlot::Before),
            lines(&[])
        );
    }

    #[test]
    fn a_byte_order_mark_before_a_later_document_is_not_a_line() {
        let src = "a: 1\n...\n# c\n\u{feff}---\nb: 2\n";
        assert_eq!(
            read(src, &[Seg::Document(1)], GapSlot::Before),
            lines(&["# c"])
        );
        assert_eq!(
            read(src, &[Seg::Document(0)], GapSlot::After),
            lines(&["# c"])
        );
    }

    #[test]
    fn places_without_a_gap() {
        assert_eq!(
            read("a: 1\n", &[Seg::key("a"), Seg::Index(0)], GapSlot::Before),
            None
        );

        assert_eq!(read("[a, b]\n", &[Seg::Index(0)], GapSlot::Inside), None);

        assert_eq!(read("a:\nb: 1\n", &[Seg::key("a")], GapSlot::Inside), None);

        assert_eq!(read("a: 1\n", &[], GapSlot::Inside), None);
    }
}
