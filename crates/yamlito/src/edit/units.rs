use std::ops::Range;

use crate::ast::{leading_span, read_key, read_leading, read_trailing, trailing_span};
use crate::edit::EditError;
use crate::edit::collection::{ends_with_break, first_content, last_content, line_start};
use crate::shared::{break_len, end_of, excerpt, start_of};
use crate::syntax::tree_utils::prev_token;
use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

pub(crate) const MAPPING: bool = true;

pub(crate) const SEQUENCE: bool = false;

pub(crate) fn shape_of(node: &SyntaxNode) -> Option<(bool, bool)> {
    match node.kind() {
        SyntaxKind::BLOCK_MAPPING => Some((true, true)),
        SyntaxKind::FLOW_MAPPING => Some((true, false)),
        SyntaxKind::BLOCK_SEQUENCE => Some((false, true)),
        SyntaxKind::FLOW_SEQUENCE => Some((false, false)),
        _ => None,
    }
}

pub(crate) fn entry_kind(mapping: bool, block: bool) -> SyntaxKind {
    match (mapping, block) {
        (true, true) => SyntaxKind::BLOCK_MAPPING_ENTRY,
        (true, false) => SyntaxKind::FLOW_MAPPING_ENTRY,
        (false, true) => SyntaxKind::BLOCK_SEQUENCE_ENTRY,
        (false, false) => SyntaxKind::FLOW_SEQUENCE_ENTRY,
    }
}

pub(crate) fn entries_of(node: &SyntaxNode, mapping: bool, block: bool) -> Vec<SyntaxNode> {
    let kind = entry_kind(mapping, block);
    node.children().filter(|c| c.kind() == kind).collect()
}

#[derive(Clone)]
pub(crate) struct BlockUnit {
    pub(crate) lead: Range<usize>,

    pub(crate) line: usize,

    pub(crate) content: usize,

    pub(crate) end: usize,

    pub(crate) next: Option<usize>,

    pub(crate) compact: bool,
}

#[derive(Clone)]
pub(crate) struct FlowUnit {
    pub(crate) core: Range<usize>,

    pub(crate) lead: Option<Range<usize>>,

    pub(crate) trail: Option<Range<usize>>,
}

pub(crate) fn block_unit(
    src: &str,
    entry: &SyntaxNode,
    layout: impl Fn(&str) -> EditError,
) -> Result<BlockUnit, EditError> {
    let no_content = || layout("an entry has no content");
    let content = start_of(&first_content(entry).ok_or_else(no_content)?);
    let line = line_start(src, content);
    let compact = !src[line..content].bytes().all(|b| b == b' ');
    let lead = match leading_span(entry) {
        Some((block, start)) if !compact && start == line => block..line,
        _ if compact => content..content,
        _ => return Err(layout("an entry does not start its line")),
    };
    let end = end_of(&last_content(entry).ok_or_else(no_content)?);

    if ends_with_break(&src[..end]) {
        return Ok(BlockUnit {
            lead,
            line,
            content,
            end,
            next: Some(end),
            compact,
        });
    }
    let rest = &src[end..];
    let tail = &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())];
    let after = tail.trim_start_matches([' ', '\t']);
    if !after.is_empty() && !after.starts_with('#') {
        return Err(layout("an entry shares its last line with other content"));
    }
    let end = end + tail.len();
    Ok(BlockUnit {
        lead,
        line,
        content,
        end,
        next: break_len(&src[end..]).map(|len| end + len),
        compact,
    })
}

pub(crate) fn flow_unit(
    entry: &SyntaxNode,
    layout: impl Fn(&str) -> EditError,
) -> Result<FlowUnit, EditError> {
    let no_content = || layout("an entry has no content");
    let start = start_of(&first_content(entry).ok_or_else(no_content)?);
    let end = end_of(&last_content(entry).ok_or_else(no_content)?);
    let lead = leading_span(entry)
        .filter(|(_, line)| *line <= start)
        .map(|(block, line)| block..line);
    let trail = trailing_span(entry).filter(|trail| trail.start >= end);
    Ok(FlowUnit {
        core: start..end,
        lead,
        trail,
    })
}

pub(crate) type Position = (&'static str, fn(&SyntaxNode) -> Option<String>);

pub(crate) const POSITIONS: [Position; 3] = [
    ("leading", read_leading),
    ("key", read_key),
    ("trailing", read_trailing),
];

pub(crate) fn same_comments(
    before: &SyntaxNode,
    after: &SyntaxNode,
    positions: &[Position],
) -> Result<(), String> {
    for (position, read) in positions {
        let (was, is) = (read(before), read(after));
        if was != is {
            return Err(format!(
                "the entry {:?} would have the {position} comment {is:?} instead of {was:?}",
                excerpt(before)
            ));
        }
    }
    Ok(())
}

pub(crate) fn token_before(node: &SyntaxNode, at: usize) -> Option<SyntaxToken> {
    let at = rowan::TextSize::try_from(at.checked_sub(1)?).ok()?;
    node.ancestors().last()?.token_at_offset(at).right_biased()
}

pub(crate) fn eof_break_start(node: &SyntaxNode, at: usize) -> Option<usize> {
    token_before(node, at)
        .filter(|t| t.kind() == SyntaxKind::NEWLINE)
        .map(|t| start_of(&t))
}

pub(crate) fn introducer(first: &SyntaxToken, lead_start: usize) -> Option<SyntaxToken> {
    let mut previous = prev_token(first);
    let mut comment = false;
    while let Some(t) = previous.as_ref().filter(|t| t.kind().is_trivia()) {
        comment |= t.kind() == SyntaxKind::COMMENT && start_of(t) < lead_start;
        previous = prev_token(t);
    }
    previous.filter(|previous| {
        !comment
            && matches!(
                previous.kind(),
                SyntaxKind::COLON
                    | SyntaxKind::DASH
                    | SyntaxKind::QUESTION
                    | SyntaxKind::DIRECTIVES_END
                    | SyntaxKind::ANCHOR
                    | SyntaxKind::TAG
            )
    })
}
