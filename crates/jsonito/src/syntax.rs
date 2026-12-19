use num_enum::TryFromPrimitive;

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

    itocore::syntax_kind_split!(STREAM);

    pub fn is_value(self) -> bool {
        matches!(self, Self::OBJECT | Self::ARRAY | Self::SCALAR)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JsonLang {}

itocore::rowan_language!(JsonLang, SyntaxKind);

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
    itocore::emit_tokens!(node)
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
