use std::cell::OnceCell;
use std::rc::Rc;

use num_enum::TryFromPrimitive;

use crate::ParseOptions;
use crate::error::ParseError;

pub use rowan::{TextRange, TextSize};

#[allow(non_camel_case_types, clippy::manual_non_exhaustive)]
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, TryFromPrimitive)]
pub enum SyntaxKind {
    WHITESPACE,

    NEWLINE,

    COMMENT,

    IDENT,

    NUMBER,

    L_BRACE,

    R_BRACE,

    L_BRACKET,

    R_BRACKET,

    L_PAREN,

    R_PAREN,

    COMMA,

    DOT,

    ELLIPSIS,

    COLON,

    COLON_COLON,

    QUESTION,

    EQ,

    FAT_ARROW,

    EQ_EQ,

    BANG_EQ,

    LT,

    GT,

    LT_EQ,

    GT_EQ,

    AMP_AMP,

    PIPE_PIPE,

    BANG,

    PLUS,

    MINUS,

    STAR,

    SLASH,

    PERCENT,

    TILDE,

    QUOTE,

    TEMPLATE_LITERAL,

    L_INTERP,

    L_DIRECTIVE,

    HEREDOC_OPEN,

    HEREDOC_CLOSE,

    RAW,

    STRING,

    HEREDOC,

    ERROR,

    EOF,

    ROOT,

    BODY,

    ATTRIBUTE,

    BLOCK,

    LITERAL_EXPR,

    VARIABLE_EXPR,

    STRING_EXPR,

    HEREDOC_EXPR,

    INTERPOLATION,

    DIRECTIVE,

    TUPLE_EXPR,

    OBJECT_EXPR,

    OBJECT_ITEM,

    CALL_EXPR,

    INDEX_EXPR,

    ATTR_EXPR,

    LEGACY_INDEX_EXPR,

    SPLAT_EXPR,

    UNARY_EXPR,

    BINARY_EXPR,

    CONDITIONAL_EXPR,

    PAREN_EXPR,

    FOR_EXPR,

    FOR_INTRO,

    FOR_COND,

    ERROR_NODE,

    #[doc(hidden)]
    __LAST,
}

impl SyntaxKind {
    pub fn is_trivia(self) -> bool {
        matches!(self, Self::WHITESPACE | Self::NEWLINE | Self::COMMENT)
    }

    pub fn is_token(self) -> bool {
        (self as u16) < (Self::ROOT as u16)
    }

    pub fn is_node(self) -> bool {
        !self.is_token() && self != Self::__LAST
    }

    pub fn is_expr(self) -> bool {
        use SyntaxKind::*;
        matches!(
            self,
            LITERAL_EXPR
                | VARIABLE_EXPR
                | STRING_EXPR
                | HEREDOC_EXPR
                | TUPLE_EXPR
                | OBJECT_EXPR
                | CALL_EXPR
                | INDEX_EXPR
                | ATTR_EXPR
                | LEGACY_INDEX_EXPR
                | SPLAT_EXPR
                | UNARY_EXPR
                | BINARY_EXPR
                | CONDITIONAL_EXPR
                | PAREN_EXPR
                | FOR_EXPR
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HclLang {}

impl rowan::Language for HclLang {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> SyntaxKind {
        SyntaxKind::try_from(raw.0).expect("invalid SyntaxKind raw value")
    }

    fn kind_to_raw(kind: SyntaxKind) -> rowan::SyntaxKind {
        rowan::SyntaxKind(kind as u16)
    }
}

pub type SyntaxNode = rowan::SyntaxNode<HclLang>;

pub type SyntaxToken = rowan::SyntaxToken<HclLang>;

pub type SyntaxElement = rowan::SyntaxElement<HclLang>;

#[derive(Debug, Clone)]
pub struct SyntaxTree {
    root: SyntaxNode,
    options: ParseOptions,

    errors: Rc<[ParseError]>,

    pub(crate) diag_keys: OnceCell<Rc<[DiagKey]>>,
}

pub(crate) type DiagKey = itocore::commit::ErrorKey<(crate::ParseErrorKind, u64)>;

impl SyntaxTree {
    pub(crate) fn new(root: SyntaxNode, options: ParseOptions, errors: Vec<ParseError>) -> Self {
        Self {
            root,
            options,
            errors: errors.into(),
            diag_keys: OnceCell::new(),
        }
    }

    pub fn root(&self) -> &SyntaxNode {
        &self.root
    }

    pub fn parse_options(&self) -> &ParseOptions {
        &self.options
    }

    pub fn structure_errors(&self) -> &[ParseError] {
        &self.errors
    }

    pub fn is_too_large(&self) -> bool {
        self.errors
            .first()
            .is_some_and(|e| e.kind == crate::ParseErrorKind::TooLarge)
    }

    pub fn emit(&self) -> String {
        self.root.text().to_string()
    }
}
