pub mod ast;
pub mod canonical;

#[doc(hidden)]
pub mod debug;
pub mod edit;
mod error;
pub mod fixers;
mod keymatch;
mod layout;
pub(crate) mod lexer;
pub(crate) mod parser;
pub mod path;
pub mod quoting;
mod schema;
mod shared;
mod style;
pub mod syntax;
pub mod value;

pub use ast::{CommentError, CommentErrorKind, CommentSlot};
pub use canonical::{CanonicalizeOptions, CommentPolicy, canonicalize, canonicalize_with};
pub use edit::EditError;
pub use error::{Error, ParseError, ParseErrorKind, line_col};

pub use itocore::{
    BlankPolicy, Children, Classify, ErrorClass, Fragment, IndexOutOfRange, InputKind, Internal,
    InvalidInput, KeyExists, KeyTypeMismatch, LineCol, NodeKind, NotFound, Occurrence,
    RemoveOptions, TooWide, TriviaError, TriviaErrorKind, Unrepresentable, UnsupportedKey,
    WrongKind,
};
pub use layout::{LayoutError, LayoutOptions, Newline};
pub use parser::{ParseOptions, parse, parse_recover, parse_recover_with, parse_with};
pub use path::{Key, KeyBuf, KeyKind, Seg, SegBuf, describe, describe_buf};

pub use rowan::{TextRange, TextSize};
pub use syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree, YamlLang};
pub use value::{
    AmbiguousKey, BIG_FLOAT_TAG, BIG_INTEGER_TAG, BigNumbers, BuildError, DecodeOptions,
    DuplicateKeys, KeyEq, Loss, MergeKeys, PathError, PlainAliases, PlainAnchors, PlainDups,
    PlainError, PlainKeys, PlainOptions, PlainTags, TagMismatch, UnknownTags, Value, ValueError,
    ValueErrorKind,
};

#[cfg(test)]
mod tests;
