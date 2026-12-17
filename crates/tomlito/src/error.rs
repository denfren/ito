use rowan::{TextRange, TextSize};

use itocore::{
    AmbiguousKey, Classify, CommentError, ErrorClass, IndexOutOfRange, Internal, InvalidInput,
    KeyExists, NotFound, TriviaError, Unrepresentable, UnsupportedKey, WrongKind,
};

use crate::layout::LayoutError;

pub use itocore::line_col;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} at byte {}", u32::from(*.offset))]
#[non_exhaustive]
pub struct ParseError {
    pub kind: ParseErrorKind,

    pub offset: TextSize,

    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseErrorKind {
    Syntax,

    DepthLimit { max_depth: usize },

    TooManyErrors,

    TooLarge,
}

impl ParseError {
    pub(crate) fn new(offset: usize, message: impl Into<String>) -> Self {
        Self::of(ParseErrorKind::Syntax, offset, message)
    }

    pub(crate) fn of(kind: ParseErrorKind, offset: usize, message: impl Into<String>) -> Self {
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

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValueError {
    pub kind: ValueErrorKind,

    pub offset: TextSize,

    pub message: String,

    pub first: Option<TextRange>,

    end: TextSize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueErrorKind {
    Recovered,

    InvalidScalar,

    DuplicateKey,

    Redefined,

    NotATable,

    TooLarge,
}

impl ValueError {
    pub(crate) fn new(kind: ValueErrorKind, span: TextRange, message: impl Into<String>) -> Self {
        Self {
            kind,
            offset: span.start(),
            message: message.into(),
            first: None,
            end: span.end(),
        }
    }

    pub(crate) fn with_first(mut self, first: Option<TextRange>) -> Self {
        self.first = first;
        self
    }

    pub fn text_range(&self) -> Option<TextRange> {
        Some(TextRange::new(self.offset, self.end.max(self.offset)))
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        line_col(self.offset, source)
    }
}

impl std::fmt::Display for ValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at byte {}", self.message, u32::from(self.offset))
    }
}

impl std::error::Error for ValueError {}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EditError {
    #[error(transparent)]
    NotFound(#[from] NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] WrongKind),

    #[error(transparent)]
    AmbiguousKey(#[from] AmbiguousKey),

    #[error(transparent)]
    KeyExists(#[from] KeyExists),

    #[error(transparent)]
    InvalidInput(#[from] InvalidInput),

    #[error(transparent)]
    UnsupportedKey(#[from] UnsupportedKey),

    #[error(transparent)]
    Unrepresentable(#[from] Unrepresentable),

    #[error(transparent)]
    Comment(#[from] CommentError),

    #[error(transparent)]
    Trivia(#[from] TriviaError),

    #[error(transparent)]
    Layout(#[from] LayoutError),

    #[error("cannot remove the document")]
    RemoveRoot,

    #[error(transparent)]
    Internal(#[from] Internal),
}

itocore::delegate_classify!(EditError {
    NotFound, IndexOutOfRange, WrongKind, AmbiguousKey, KeyExists, InvalidInput, UnsupportedKey, Unrepresentable, Comment, Trivia, Layout, Internal;
    Self::RemoveRoot => itocore::ErrorClass::InvalidInput,
});

impl EditError {
    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::Internal(Internal::new(message))
    }

    pub(crate) fn unrepresentable(operation: &'static str, reason: impl Into<String>) -> Self {
        Self::Unrepresentable(Unrepresentable::new(operation, reason))
    }

    pub(crate) fn invalid_value(reason: impl Into<String>) -> Self {
        Self::InvalidInput(InvalidInput::value(reason))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    #[error("the root of a document must be a table, not {found}")]
    RootNotTable { found: &'static str },

    #[error("the value nests deeper than {max_depth} levels")]
    TooDeep { max_depth: usize },

    #[error(transparent)]
    Layout(#[from] LayoutError),

    #[error("internal error: {message}")]
    Internal { message: String },
}

impl Classify for BuildError {
    fn class(&self) -> ErrorClass {
        match self {
            BuildError::RootNotTable { .. } | BuildError::TooDeep { .. } => {
                ErrorClass::InvalidInput
            }
            BuildError::Layout(e) => e.class(),
            BuildError::Internal { .. } => ErrorClass::Internal,
        }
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
