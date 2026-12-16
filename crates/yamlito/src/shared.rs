use itocore::NodeKind;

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

pub(crate) fn break_len(text: &str) -> Option<usize> {
    if text.starts_with("\r\n") {
        Some(2)
    } else if text.starts_with(['\n', '\r']) {
        Some(1)
    } else {
        None
    }
}

pub(crate) fn line_end(src: &str, at: usize) -> usize {
    src[at..].find(['\n', '\r']).map_or(src.len(), |i| at + i)
}

pub(crate) fn lines_with_breaks(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = line_end(rest, 0);
        let len = break_len(&rest[end..]).unwrap_or(0);
        let (line, tail) = rest.split_at(end);
        let (brk, after) = tail.split_at(len);
        rest = after;
        Some((line, brk))
    })
}

pub(crate) fn column(src: &str, offset: usize) -> usize {
    src[crate::syntax::tree_utils::line_start(src, offset)..offset]
        .chars()
        .count()
}

pub(crate) fn excerpt(node: &SyntaxNode) -> String {
    let text = node.text().to_string();
    let text = text.trim_end();
    match text.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_end_stops_at_every_break_kind() {
        assert_eq!(line_end("ab\ncd", 0), 2);
        assert_eq!(line_end("ab\r\ncd", 0), 2);
        assert_eq!(line_end("ab\rcd", 0), 2);
        assert_eq!(line_end("ab\rcd", 3), 5);
    }

    #[test]
    fn lines_with_breaks_concatenate_back() {
        let text = "a\nb\r\nc\rd\n\ne";
        let parts: Vec<_> = lines_with_breaks(text).collect();
        assert_eq!(
            parts,
            [
                ("a", "\n"),
                ("b", "\r\n"),
                ("c", "\r"),
                ("d", "\n"),
                ("", "\n"),
                ("e", "")
            ]
        );
        let joined: String = parts.iter().flat_map(|(l, b)| [*l, *b]).collect();
        assert_eq!(joined, text);
        assert_eq!(lines_with_breaks("").count(), 0);
    }
}
