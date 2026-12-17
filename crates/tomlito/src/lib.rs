pub mod ast;
mod build;
pub(crate) mod comments;
mod datetime;
pub mod edit;
pub mod error;
mod layout;
pub(crate) mod lexer;
pub(crate) mod outline;
pub mod parser;
pub mod path;
pub(crate) mod scalar;
pub mod syntax;
pub mod value;

#[cfg(test)]
extern crate self as tomlito;

pub use error::{
    BuildError, EditError, Error, ParseError, ParseErrorKind, ValueError, ValueErrorKind, line_col,
};
pub use layout::{LayoutError, LayoutOptions, Newline, TooWide};
pub use parser::{ParseOptions, parse, parse_recover, parse_recover_with, parse_with};
pub use path::{Key, KeyBuf, Seg, SegBuf, segs};

pub use itocore::{
    AmbiguousKey, BlankPolicy, Children, Classify, CommentError, CommentErrorKind, CommentSlot,
    ErrorClass, Fragment, IndexOutOfRange, InputKind, Internal, InvalidInput, KeyExists, NodeKind,
    NotFound, Occurrence, RemoveOptions, TriviaError, TriviaErrorKind, Unrepresentable,
    UnsupportedKey, WrongKind,
};
pub use rowan::{TextRange, TextSize};
pub use syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree, TomlLang};
pub use value::{
    Date, Datetime, DatetimeKind, DecodeOptions, DuplicateKeys, Float, Integer, Offset, Table,
    Time, Value,
};

#[cfg(test)]
mod tests;
