use rowan::{TextRange, TextSize};

pub use itocore::{
    AmbiguousKey, Classify, CommentError, CommentErrorKind, CommentSlot, ErrorClass,
    IndexOutOfRange, InputKind, Internal, InvalidInput, KeyExists, KeyTypeMismatch, NodeKind,
    NotFound, Occurrence, TooWide, TriviaError, TriviaErrorKind, Unrepresentable, UnsupportedKey,
    WrongKind, line_col,
};

use crate::layout::LayoutError;
use crate::syntax::SyntaxKind;

pub(crate) fn node_kind(kind: SyntaxKind) -> NodeKind {
    use SyntaxKind::*;
    match kind {
        ROOT => NodeKind::Document,
        BODY => NodeKind::Body,
        BLOCK => NodeKind::Block,
        ATTRIBUTE | OBJECT_ITEM => NodeKind::Entry,
        TUPLE_EXPR => NodeKind::Sequence,
        OBJECT_EXPR => NodeKind::Mapping,
        LITERAL_EXPR | STRING_EXPR | HEREDOC_EXPR => NodeKind::Scalar,
        ERROR_NODE | ERROR => NodeKind::Error,
        _ => NodeKind::Expression,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Parse(#[from] ParseError),

    #[error(transparent)]
    Value(#[from] ValueError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseErrorKind {
    Syntax,

    DepthLimit { max_depth: usize },

    TooManyErrors,

    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} at byte {}", u32::from(*offset))]
#[non_exhaustive]
pub struct ParseError {
    pub kind: ParseErrorKind,

    pub offset: TextSize,

    pub message: String,
}

impl ParseError {
    pub(crate) fn new(offset: usize, message: impl Into<String>) -> Self {
        Self::with_kind(ParseErrorKind::Syntax, offset, message)
    }

    pub(crate) fn with_kind(
        kind: ParseErrorKind,
        offset: usize,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            offset: itocore::text_size(offset),
            message: message.into(),
        }
    }

    pub fn text_range(&self, source: &str) -> TextRange {
        <Self as itocore::Located>::text_range(self, source)
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        <Self as itocore::Located>::line_col(self, source)
    }
}

impl itocore::Located for ParseError {
    fn offset(&self) -> TextSize {
        self.offset
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueErrorKind {
    Syntax,

    NeedsEvaluation,

    Template,

    Number,

    Malformed,

    DuplicateKey,

    AttributeBlockClash,

    BlockShapeClash,

    DepthLimit { max_depth: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} at byte {}", u32::from(*offset))]
#[non_exhaustive]
pub struct ValueError {
    pub kind: ValueErrorKind,

    pub offset: TextSize,

    pub message: String,
    span: TextRange,
}

impl ValueError {
    pub(crate) fn new(
        kind: ValueErrorKind,
        span: std::ops::Range<usize>,
        message: impl Into<String>,
    ) -> Self {
        let span = crate::ast::text_range_of(span);
        Self {
            kind,
            offset: span.start(),
            message: message.into(),
            span,
        }
    }

    pub(crate) fn from_parse(e: &ParseError) -> Self {
        let kind = match e.kind {
            ParseErrorKind::DepthLimit { max_depth } => ValueErrorKind::DepthLimit { max_depth },
            _ => ValueErrorKind::Syntax,
        };
        Self {
            kind,
            offset: e.offset,
            message: e.message.clone(),
            span: TextRange::empty(e.offset),
        }
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        line_col(self.offset, source)
    }

    pub fn text_range(&self) -> Option<TextRange> {
        Some(self.span)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    #[error("only an object can be a body")]
    NotAnObject,

    #[error("{key:?} is not an identifier, so it cannot be an attribute name")]
    InvalidKey { key: String },

    #[error("the value is nested deeper than {max_depth} levels")]
    TooDeep { max_depth: usize },

    #[error("invalid layout: {0}")]
    Layout(#[from] LayoutError),

    #[error("the value cannot be written as a valid template: {message}")]
    InvalidTemplate { message: String },

    #[error(transparent)]
    Internal(#[from] Internal),
}

impl Classify for BuildError {
    fn class(&self) -> ErrorClass {
        match self {
            BuildError::Internal(_) => ErrorClass::Internal,
            _ => ErrorClass::InvalidInput,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    #[error(transparent)]
    NotFound(#[from] NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] WrongKind),

    #[error(transparent)]
    Ambiguous(#[from] AmbiguousKey),

    #[error(transparent)]
    Unsupported(#[from] UnsupportedKey),

    #[error(transparent)]
    InvalidPath(#[from] InvalidInput),

    #[error("the path runs through a value that does not parse: {source}")]
    UnparsableValue { source: ParseError },
}

impl KeyError {
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            KeyError::NotFound(_) | KeyError::IndexOutOfRange(_) | KeyError::WrongKind(_)
        )
    }
}

itocore::delegate_classify!(KeyError {
    NotFound, IndexOutOfRange, WrongKind, Ambiguous, Unsupported, InvalidPath;
    Self::UnparsableValue { .. } => itocore::ErrorClass::Address,
});
