pub mod ast;
pub mod diag;
pub mod document;
pub mod edit;
pub mod error;
pub(crate) mod expr;
pub mod layout;
pub(crate) mod lexer;
mod options;
pub mod path;
pub mod quoting;
pub(crate) mod scalar;
pub(crate) mod scan;
pub(crate) mod structure;
pub mod syntax;
pub(crate) mod template;
pub mod value;

pub use document::Document;
pub use edit::EditError;
pub use error::{
    AmbiguousKey, BuildError, Classify, CommentError, CommentErrorKind, CommentSlot, Error,
    ErrorClass, IndexOutOfRange, InputKind, Internal, InvalidInput, KeyError, KeyExists,
    KeyTypeMismatch, NodeKind, NotFound, Occurrence, ParseError, ParseErrorKind, TooWide,
    TriviaError, TriviaErrorKind, Unrepresentable, UnsupportedKey, ValueError, ValueErrorKind,
    WrongKind, line_col,
};
pub use itocore::{BlankPolicy, Children, Fragment, LineCol, RemoveOptions};
pub use layout::{LayoutError, LayoutOptions, Newline};
pub use options::ParseOptions;
pub use path::{Key, KeyBuf, Seg, SegBuf};
pub use syntax::{
    HclLang, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, SyntaxTree, TextRange, TextSize,
};
pub use value::{DecodeOptions, DuplicateKeys, Number, Value};

pub fn parse(src: &str) -> Result<SyntaxTree, ParseError> {
    parse_with(src, &ParseOptions::default())
}

pub fn parse_with(src: &str, o: &ParseOptions) -> Result<SyntaxTree, ParseError> {
    let (tree, _) = structure::parse(src, o, ParseOptions::MAX_ERRORS);
    match diag::diagnostics(&tree).into_iter().next() {
        Some(e) => Err(e),
        None => Ok(tree),
    }
}

pub fn parse_recover(src: &str) -> (SyntaxTree, Vec<ParseError>) {
    parse_recover_with(src, &ParseOptions::default())
}

pub fn parse_recover_with(src: &str, o: &ParseOptions) -> (SyntaxTree, Vec<ParseError>) {
    structure::parse(src, o, ParseOptions::MAX_ERRORS)
}

pub fn diagnostics(tree: &SyntaxTree) -> Vec<ParseError> {
    diag::diagnostics(tree)
}

#[cfg(test)]
mod tests;
