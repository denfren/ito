pub mod ast;
mod comment;
#[doc(hidden)]
pub mod debug;
pub mod edit;
pub mod error;
pub mod layout;
mod lexer;
pub mod parser;
pub mod path;
pub mod quoting;
mod splice;
pub mod syntax;
mod trivia;
pub mod value;

#[cfg(test)]
extern crate self as jsonito;

pub use error::{
    AmbiguousKey, BuildError, Classify, CommentError, CommentErrorKind, CommentSlot, EditError,
    Error, ErrorClass, IndexOutOfRange, InputKind, Internal, InvalidInput, KeyError, KeyExists,
    LayoutError, NodeKind, NotFinite, NotFound, Occurrence, ParseError, ParseErrorKind, PathError,
    TooWide, TriviaError, TriviaErrorKind, Unrepresentable, UnsupportedKey, ValueError,
    ValueErrorKind, WrongKind, line_col,
};
pub use itocore::{BlankPolicy, Children, Fragment, Key, KeyBuf, KeyKind, LineCol, RemoveOptions};
pub use layout::{LayoutOptions, Newline};
pub use parser::{ParseOptions, parse, parse_recover, parse_recover_with, parse_with};
pub use path::{Seg, SegBuf, describe, segs};
pub use rowan::{TextRange, TextSize};
pub use syntax::{JsonLang, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree};
pub use value::{DecodeOptions, DuplicateKeys, Number, Value};

#[cfg(test)]
mod tests;
