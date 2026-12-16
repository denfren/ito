use num_enum::TryFromPrimitive;
use rowan::NodeOrToken;
use rowan::WalkEvent;

use crate::error::ParseError;
use crate::parser::ParseOptions;

#[allow(non_camel_case_types)]
#[repr(u16)]
#[allow(clippy::manual_non_exhaustive)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, TryFromPrimitive)]
pub enum SyntaxKind {
    WHITESPACE,
    NEWLINE,
    LINE_COMMENT,
    BLOCK_COMMENT,
    BOM,

    ERROR,

    STRING,
    NUMBER,
    TRUE_KW,
    FALSE_KW,
    NULL_KW,

    COLON,
    COMMA,
    L_BRACE,
    R_BRACE,
    L_BRACKET,
    R_BRACKET,

    STREAM,
    DOCUMENT,
    OBJECT,
    MEMBER,
    ARRAY,
    SCALAR,

    #[doc(hidden)]
    __LAST,
}

impl SyntaxKind {
    pub fn is_trivia(self) -> bool {
        matches!(
            self,
            Self::WHITESPACE | Self::NEWLINE | Self::LINE_COMMENT | Self::BLOCK_COMMENT
        )
    }

    pub fn is_comment(self) -> bool {
        matches!(self, Self::LINE_COMMENT | Self::BLOCK_COMMENT)
    }

    pub fn is_token(self) -> bool {
        (self as u16) < (Self::STREAM as u16)
    }

    pub fn is_node(self) -> bool {
        !self.is_token() && self != Self::__LAST
    }

    pub fn is_value(self) -> bool {
        matches!(self, Self::OBJECT | Self::ARRAY | Self::SCALAR)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JsonLang {}

impl rowan::Language for JsonLang {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> SyntaxKind {
        SyntaxKind::try_from(raw.0).expect("invalid SyntaxKind raw value")
    }

    fn kind_to_raw(kind: SyntaxKind) -> rowan::SyntaxKind {
        rowan::SyntaxKind(kind as u16)
    }
}

pub type SyntaxNode = rowan::SyntaxNode<JsonLang>;

pub type SyntaxToken = rowan::SyntaxToken<JsonLang>;

pub type SyntaxElement = rowan::SyntaxElement<JsonLang>;

#[derive(Debug, Clone)]
pub struct SyntaxTree {
    root: SyntaxNode,
    options: ParseOptions,

    errors: Vec<ParseError>,
}

impl SyntaxTree {
    pub(crate) fn new(root: SyntaxNode, options: ParseOptions, errors: Vec<ParseError>) -> Self {
        Self {
            root,
            options,
            errors,
        }
    }

    pub fn root(&self) -> &SyntaxNode {
        &self.root
    }

    pub fn parse_options(&self) -> &ParseOptions {
        &self.options
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub(crate) fn errors(&self) -> &[ParseError] {
        &self.errors
    }

    pub(crate) fn replace(&mut self, root: SyntaxNode, errors: Vec<ParseError>) {
        self.root = root;
        self.errors = errors;
    }

    pub fn emit(&self) -> String {
        emit_node(&self.root)
    }
}

pub(crate) fn emit_node(node: &SyntaxNode) -> String {
    let mut out = String::with_capacity(usize::from(node.text_range().len()));
    for ev in node.preorder_with_tokens() {
        if let WalkEvent::Enter(NodeOrToken::Token(t)) = ev {
            out.push_str(t.text());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::SyntaxKind::*;
    use super::*;

    #[test]
    fn token_vs_node_split() {
        assert!(WHITESPACE.is_token());
        assert!(R_BRACKET.is_token());
        assert!(DOCUMENT.is_node());
        assert!(STREAM.is_node());
        assert!(!ERROR.is_node() && ERROR.is_token() && !ERROR.is_trivia());
        assert!(SCALAR.is_node());
        assert!(!__LAST.is_node());
    }

    #[test]
    fn raw_round_trip() {
        use rowan::Language;
        for k in [WHITESPACE, STRING, COMMA, DOCUMENT, SCALAR] {
            assert_eq!(JsonLang::kind_from_raw(JsonLang::kind_to_raw(k)), k);
        }
    }
}
