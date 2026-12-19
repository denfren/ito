mod dialect;
mod document;
mod error;
mod parse;
mod resolve;
mod template;
mod write;

pub use dialect::{
    BareKeys, Bom, Continuation, Dialect, DollarEscape, EqSpacing, Escapes, Expansion, Export,
    InlineComment, KeyChars, Multiline, Quotes,
};
pub use document::{
    Binding, Document, Entry, EntryId, Eol, HasExpansion, QuoteStyle, parse, parse_recover,
};
pub use error::{
    DuplicateKey, EditError, ExpandError, Hint, Location, ParseError, ParseErrorKind,
    Unrepresentable,
};
pub use resolve::{Duplicates, Env, FnEnv, Precedence, Resolution, Resolved, Resolver, Scope};
pub use template::{Offset, OpKind, Operator, Part, Template, VarRef};
pub use write::{NewValue, Quote};

#[cfg(test)]
mod tests;
