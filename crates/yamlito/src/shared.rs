use itocore::NodeKind;
use itocore::text::{self, LineBreakPolicy};

use crate::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};

pub(crate) fn node_kind(kind: SyntaxKind) -> NodeKind {
    match kind {
        SyntaxKind::STREAM | SyntaxKind::DOCUMENT | SyntaxKind::DIRECTIVES => NodeKind::Document,
        SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING => NodeKind::Mapping,
        SyntaxKind::BLOCK_SEQUENCE | SyntaxKind::FLOW_SEQUENCE => NodeKind::Sequence,
        SyntaxKind::BLOCK_MAPPING_ENTRY
        | SyntaxKind::BLOCK_SEQUENCE_ENTRY
        | SyntaxKind::FLOW_MAPPING_ENTRY
        | SyntaxKind::FLOW_SEQUENCE_ENTRY => NodeKind::Entry,
        SyntaxKind::ALIAS_NODE | SyntaxKind::ALIAS => NodeKind::Alias,
        SyntaxKind::ERROR => NodeKind::Error,
        _ => NodeKind::Scalar,
    }
}

pub(crate) fn token_words(kind: SyntaxKind) -> &'static str {
    match kind {
        SyntaxKind::WHITESPACE => "white space",
        SyntaxKind::NEWLINE => "line break",
        SyntaxKind::COMMENT => "comment",
        SyntaxKind::BOM => "byte order mark (BOM)",
        SyntaxKind::PLAIN_SCALAR => "plain scalar",
        SyntaxKind::SINGLE_QUOTED_SCALAR => "single-quoted scalar",
        SyntaxKind::DOUBLE_QUOTED_SCALAR => "double-quoted scalar",
        SyntaxKind::LITERAL_SCALAR => "literal block scalar",
        SyntaxKind::FOLDED_SCALAR => "folded block scalar",
        SyntaxKind::COLON => "`:`",
        SyntaxKind::DASH => "`-`",
        SyntaxKind::QUESTION => "`?`",
        SyntaxKind::COMMA => "`,`",
        SyntaxKind::L_BRACKET => "`[`",
        SyntaxKind::R_BRACKET => "`]`",
        SyntaxKind::L_BRACE => "`{`",
        SyntaxKind::R_BRACE => "`}`",
        SyntaxKind::ANCHOR => "anchor",
        SyntaxKind::ALIAS => "alias",
        SyntaxKind::TAG => "tag",
        SyntaxKind::DIRECTIVE => "directive",
        SyntaxKind::DIRECTIVES_END => "`---`",
        SyntaxKind::DOCUMENT_END => "`...`",
        SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING => "mapping",
        SyntaxKind::BLOCK_SEQUENCE | SyntaxKind::FLOW_SEQUENCE => "sequence",
        _ => "text",
    }
}

pub(crate) fn is_mapping(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::BLOCK_MAPPING | SyntaxKind::FLOW_MAPPING)
}

pub(crate) fn is_sequence(kind: SyntaxKind) -> bool {
    matches!(kind, SyntaxKind::BLOCK_SEQUENCE | SyntaxKind::FLOW_SEQUENCE)
}

pub(crate) fn start_of(token: &SyntaxToken) -> usize {
    usize::from(token.text_range().start())
}

pub(crate) fn end_of(token: &SyntaxToken) -> usize {
    usize::from(token.text_range().end())
}

pub(crate) const LINE_BREAKS: LineBreakPolicy = LineBreakPolicy::LfCrLfAndCr;

pub(crate) fn break_len(text: &str) -> Option<usize> {
    text::line_break_len(text, LINE_BREAKS)
}

pub(crate) fn line_end(src: &str, at: usize) -> usize {
    text::line_end(src, at, LINE_BREAKS)
}

pub(crate) fn lines_with_breaks(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text::lines_with_breaks(text, LINE_BREAKS)
}

pub(crate) fn column(src: &str, offset: usize) -> usize {
    text::column_from_line_start(
        src,
        crate::syntax::tree_utils::line_start(src, offset),
        offset,
    )
}

pub(crate) fn excerpt(node: &SyntaxNode) -> String {
    text::excerpt(&node.text().to_string(), 40)
}
