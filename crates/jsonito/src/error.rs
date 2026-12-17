use rowan::{TextRange, TextSize};

pub use itocore::{
    AmbiguousKey, Classify, CommentError, CommentErrorKind, CommentSlot, ErrorClass,
    IndexOutOfRange, InputKind, Internal, InvalidInput, KeyExists, NodeKind, NotFound, Occurrence,
    TooWide, TriviaError, TriviaErrorKind, Unrepresentable, UnsupportedKey, WrongKind, line_col,
};

use crate::syntax::SyntaxKind;

pub(crate) fn node_kind(kind: SyntaxKind) -> NodeKind {
    match kind {
        SyntaxKind::OBJECT => NodeKind::Mapping,
        SyntaxKind::ARRAY => NodeKind::Sequence,
        SyntaxKind::SCALAR => NodeKind::Scalar,
        SyntaxKind::MEMBER => NodeKind::Entry,
        SyntaxKind::DOCUMENT | SyntaxKind::STREAM => NodeKind::Document,
        _ => NodeKind::Error,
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
}

impl ParseError {
    pub(crate) fn of(kind: ParseErrorKind, offset: TextSize, message: impl Into<String>) -> Self {
        Self {
            kind,
            offset,
            message: message.into(),
        }
    }

    pub(crate) fn at(pos: usize, message: impl Into<String>) -> Self {
        Self::of(ParseErrorKind::Syntax, itocore::text_size(pos), message)
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        <Self as itocore::Located>::line_col(self, source)
    }

    pub fn text_range(&self, source: &str) -> TextRange {
        <Self as itocore::Located>::text_range(self, source)
    }
}

impl itocore::Located for ParseError {
    fn offset(&self) -> TextSize {
        self.offset
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} at byte {}", u32::from(*.offset))]
#[non_exhaustive]
pub struct ValueError {
    pub kind: ValueErrorKind,

    pub offset: TextSize,

    pub message: String,
    span: TextRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueErrorKind {
    NoValue,

    LoneSurrogate,

    DuplicateKey,

    MultipleDocuments,

    Recovered,

    NotADocument,
}

impl ValueError {
    pub(crate) fn new(kind: ValueErrorKind, span: TextRange, message: impl Into<String>) -> Self {
        Self {
            kind,
            offset: span.start(),
            message: message.into(),
            span,
        }
    }

    pub fn text_range(&self) -> Option<TextRange> {
        Some(self.span)
    }

    pub fn line_col(&self, source: &str) -> (u32, u32) {
        line_col(self.offset, source)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LayoutError {
    #[error(transparent)]
    TooWide(#[from] TooWide),
}

impl Classify for LayoutError {
    fn class(&self) -> ErrorClass {
        ErrorClass::InvalidInput
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    #[error(transparent)]
    Layout(#[from] LayoutError),

    #[error("value nests deeper than {max_depth} levels")]
    TooDeep { max_depth: usize },

    #[error(transparent)]
    Internal(#[from] Internal),
}

impl Classify for BuildError {
    fn class(&self) -> ErrorClass {
        match self {
            BuildError::Layout(_) | BuildError::TooDeep { .. } => ErrorClass::InvalidInput,
            BuildError::Internal(_) => ErrorClass::Internal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    #[error(transparent)]
    Ambiguous(#[from] AmbiguousKey),

    #[error(transparent)]
    Unsupported(#[from] UnsupportedKey),

    #[error(transparent)]
    InvalidPath(#[from] InvalidInput),
}

itocore::delegate_classify!(KeyError {
    Ambiguous, Unsupported, InvalidPath;
});

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PathError {
    #[error(transparent)]
    NotFound(#[from] NotFound),

    #[error(transparent)]
    IndexOutOfRange(#[from] IndexOutOfRange),

    #[error(transparent)]
    WrongKind(#[from] WrongKind),

    #[error(transparent)]
    AmbiguousKey(#[from] AmbiguousKey),

    #[error(transparent)]
    UnsupportedKey(#[from] UnsupportedKey),

    #[error(transparent)]
    InvalidInput(#[from] InvalidInput),
}

impl PathError {
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            PathError::NotFound(_) | PathError::IndexOutOfRange(_) | PathError::WrongKind(_)
        )
    }
}

impl From<KeyError> for PathError {
    fn from(e: KeyError) -> Self {
        match e {
            KeyError::Ambiguous(e) => PathError::AmbiguousKey(e),
            KeyError::Unsupported(e) => PathError::UnsupportedKey(e),
            KeyError::InvalidPath(e) => PathError::InvalidInput(e),
        }
    }
}

itocore::delegate_classify!(PathError {
    NotFound, IndexOutOfRange, WrongKind, AmbiguousKey, UnsupportedKey, InvalidInput;
});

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
    UnsupportedKey(#[from] UnsupportedKey),

    #[error(transparent)]
    InvalidInput(#[from] InvalidInput),

    #[error(transparent)]
    Layout(#[from] LayoutError),

    #[error(transparent)]
    Unrepresentable(#[from] Unrepresentable),

    #[error(transparent)]
    Comment(#[from] CommentError),

    #[error(transparent)]
    Trivia(#[from] TriviaError),

    #[error("cannot remove the document's value: it is not an item of a container")]
    RemoveRoot,

    #[error("cannot move the document's value: it is not an item of a container")]
    MoveRoot,

    #[error(transparent)]
    Internal(#[from] Internal),
}

impl From<PathError> for EditError {
    fn from(e: PathError) -> Self {
        match e {
            PathError::NotFound(e) => e.into(),
            PathError::IndexOutOfRange(e) => e.into(),
            PathError::WrongKind(e) => e.into(),
            PathError::AmbiguousKey(e) => e.into(),
            PathError::UnsupportedKey(e) => e.into(),
            PathError::InvalidInput(e) => e.into(),
        }
    }
}

impl From<TooWide> for EditError {
    fn from(e: TooWide) -> Self {
        EditError::Layout(e.into())
    }
}

itocore::delegate_classify!(EditError {
    NotFound, IndexOutOfRange, WrongKind, AmbiguousKey, KeyExists, UnsupportedKey, InvalidInput, Layout, Unrepresentable, Comment, Trivia, Internal;
    Self::RemoveRoot => itocore::ErrorClass::InvalidInput,
    Self::MoveRoot => itocore::ErrorClass::Address,
});

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("{0} cannot be written as a JSON number")]
pub struct NotFinite(pub f64);

impl Classify for NotFinite {
    fn class(&self) -> ErrorClass {
        ErrorClass::InvalidInput
    }
}
