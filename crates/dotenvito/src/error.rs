use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, column {}", self.line, self.column)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    Dialect {
        field: &'static str,
        setting: &'static str,
    },

    QuoteTheValue,
}

impl fmt::Display for Hint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Hint::Dialect { field, setting } => write!(f, "set `Dialect::{field}` to `{setting}`"),
            Hint::QuoteTheValue => {
                write!(
                    f,
                    "use single quotes, write `\\$`, or set `Dialect::expansion` to `Off`"
                )
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseErrorKind {
    BomNotAllowed,

    StrayCarriageReturn,
    ExportNotAllowed,
    ExpectedKey { found: Option<char> },
    InvalidKeyChar { ch: char },
    BareKeyNotAllowed,
    SpaceBeforeEquals,
    SpaceAfterEquals,
    ExpectedEquals { found: char },

    QuoteNotEnabled { quote: char },
    UnterminatedQuote { quote: char },
    MultilineNotAllowed,

    TextAfterQuote,
    UnknownEscape { ch: char },

    InvalidDollar,
    InvalidExpansion,
    UnterminatedExpansion,

    OperatorNotAllowed,

    AssignmentNotSupported,

    DanglingContinuation,
}

impl ParseErrorKind {
    pub fn hint(&self) -> Option<Hint> {
        use ParseErrorKind::*;
        let dialect = |field, setting| Some(Hint::Dialect { field, setting });
        match self {
            BomNotAllowed => dialect("bom", "Strip"),
            ExportNotAllowed => dialect("export", "Allow"),
            BareKeyNotAllowed => dialect("bare_keys", "Allow"),
            SpaceBeforeEquals | SpaceAfterEquals => dialect("eq_spacing", "Trim"),
            InvalidKeyChar { ch: '.' | '-' } => dialect("key_chars", "Loose"),
            QuoteNotEnabled { quote: '`' } => dialect("quotes.backtick", "true"),
            QuoteNotEnabled { quote: '\'' } => dialect("quotes.single", "true"),
            QuoteNotEnabled { .. } => dialect("quotes.double", "true"),
            MultilineNotAllowed => dialect("multiline", "DoubleQuoted"),
            UnknownEscape { .. } => dialect("escapes", "Posix"),
            InvalidDollar => Some(Hint::QuoteTheValue),
            OperatorNotAllowed => dialect("expansion", "Operators"),
            _ => None,
        }
    }
}

impl fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ParseErrorKind::*;
        match self {
            BomNotAllowed => f.write_str("a byte-order mark is not allowed"),
            StrayCarriageReturn => f.write_str("a carriage return must be followed by a newline"),
            ExportNotAllowed => f.write_str("`export` is not allowed"),
            ExpectedKey { found: Some(c) } => write!(f, "expected a key, found {c:?}"),
            ExpectedKey { found: None } => f.write_str("expected a key"),
            InvalidKeyChar { ch } => write!(f, "{ch:?} is not allowed in a key"),
            BareKeyNotAllowed => f.write_str("a key without `=` is not allowed"),
            SpaceBeforeEquals => f.write_str("whitespace before `=` is not allowed"),
            SpaceAfterEquals => f.write_str("whitespace after `=` is not allowed"),
            ExpectedEquals { found } => write!(f, "expected `=`, found {found:?}"),
            QuoteNotEnabled { quote } => write!(f, "{quote:?} quotes are not enabled"),
            UnterminatedQuote { quote } => write!(f, "unterminated {quote:?} quote"),
            MultilineNotAllowed => f.write_str("a newline is not allowed in this value"),
            TextAfterQuote => f.write_str("unexpected text after the closing quote"),
            UnknownEscape { ch } => write!(f, "unknown escape `\\{}`", ch.escape_debug()),
            InvalidDollar => f.write_str("a `$` must start `$NAME` or `${NAME}`"),
            InvalidExpansion => f.write_str("invalid `${...}` expansion"),
            UnterminatedExpansion => f.write_str("unterminated `${...}` expansion"),
            OperatorNotAllowed => f.write_str("`${NAME<operator>word}` is not allowed"),
            AssignmentNotSupported => {
                f.write_str("`${NAME:=word}` assigns to the environment and is not supported")
            }
            DanglingContinuation => f.write_str("a continuation backslash on the last line"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub kind: ParseErrorKind,
    pub location: Location,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.location, self.kind)?;
        if let Some(h) = self.kind.hint() {
            write!(f, " (hint: {h})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateKey {
    pub key: String,

    pub lines: Vec<usize>,
}

impl fmt::Display for DuplicateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lines: Vec<String> = self.lines.iter().map(|l| l.to_string()).collect();
        write!(
            f,
            "key `{}` is defined {} times (lines {}); choose with get_first, get_last or get_all",
            self.key,
            self.lines.len(),
            lines.join(", ")
        )
    }
}

impl std::error::Error for DuplicateKey {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unrepresentable {
    ControlCharacter(char),

    Newline,

    NoEscape(char),

    NoSuitableQuote,

    ExpansionUnavailable,
    InvalidVariableName(String),
    BareKeysNotAllowed,
}

impl fmt::Display for Unrepresentable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unrepresentable::ControlCharacter(c) => {
                write!(f, "control character {c:?} cannot be written")
            }
            Unrepresentable::Newline => f.write_str("the dialect does not allow a newline here"),
            Unrepresentable::NoEscape(c) => write!(f, "{c:?} cannot be escaped in this dialect"),
            Unrepresentable::NoSuitableQuote => {
                f.write_str("no quote style can hold this value in this dialect")
            }
            Unrepresentable::ExpansionUnavailable => {
                f.write_str("this dialect cannot express a variable reference here")
            }
            Unrepresentable::InvalidVariableName(n) => {
                write!(f, "{n:?} is not a valid variable name")
            }
            Unrepresentable::BareKeysNotAllowed => {
                f.write_str("the dialect does not allow keys without a value")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    InvalidKey {
        key: String,
    },
    NotFound {
        key: String,
    },

    UnknownEntry,
    DuplicateKey(DuplicateKey),
    Unrepresentable(Unrepresentable),

    InvalidRaw {
        reason: String,

        cause: Option<ParseErrorKind>,
    },

    Internal {
        reason: String,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::InvalidKey { key } => {
                write!(f, "{key:?} is not a valid key in this dialect")
            }
            EditError::NotFound { key } => write!(f, "key `{key}` is not in the document"),
            EditError::UnknownEntry => f.write_str("the entry is not in the document"),
            EditError::DuplicateKey(d) => d.fmt(f),
            EditError::Unrepresentable(u) => u.fmt(f),
            EditError::InvalidRaw { reason, .. } => write!(f, "invalid raw value: {reason}"),
            EditError::Internal { reason } => write!(f, "internal error: {reason}"),
        }
    }
}

impl std::error::Error for EditError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpandError {
    Unset {
        name: String,
        at: Location,
    },

    Required {
        name: String,
        message: String,
        at: Location,
    },

    Cycle {
        path: Vec<String>,
        at: Location,
    },

    DuplicateKey(DuplicateKey),

    TooDeep {
        at: Location,
    },
}

impl fmt::Display for ExpandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExpandError::Unset { name, at } => write!(f, "{at}: `{name}` is not set"),
            ExpandError::Required { name, message, at } => {
                write!(f, "{at}: `{name}` is required: {message}")
            }
            ExpandError::Cycle { path, at } => {
                write!(
                    f,
                    "{at}: variables refer to each other: {}",
                    path.join(" -> ")
                )?;
                if path.len() == 2 {
                    write!(f, " (a self-reference needs `Scope::Earlier`)")?;
                }
                Ok(())
            }
            ExpandError::DuplicateKey(d) => d.fmt(f),
            ExpandError::TooDeep { at } => write!(f, "{at}: references nest too deeply"),
        }
    }
}

impl std::error::Error for ExpandError {}
