use std::fmt;

use crate::key::KeyBuf;
use crate::path::{SegBuf, describe_buf};
use crate::pos::{LineCol, TextRange, TextSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorClass {
    Address,

    Ambiguous,

    Conflict,

    InvalidInput,

    Unrepresentable,

    Internal,
}

pub trait Classify {
    fn class(&self) -> ErrorClass;
}

pub trait Located {
    fn offset(&self) -> TextSize;

    fn line_col(&self, source: &str) -> (u32, u32) {
        crate::line_col(self.offset(), source)
    }

    fn position(&self, source: &str) -> LineCol {
        LineCol::of(self.offset(), source)
    }

    fn text_range(&self, source: &str) -> TextRange {
        crate::word_range(self.offset(), source)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NodeKind {
    Document,

    Mapping,

    Sequence,

    Scalar,

    Entry,

    Block,

    Body,

    Alias,

    Expression,

    Error,
}

impl NodeKind {
    pub fn noun(self) -> &'static str {
        match self {
            NodeKind::Document => "a document",
            NodeKind::Mapping => "a mapping",
            NodeKind::Sequence => "a sequence",
            NodeKind::Scalar => "a scalar",
            NodeKind::Entry => "an entry",
            NodeKind::Block => "a block",
            NodeKind::Body => "a body",
            NodeKind::Alias => "an alias",
            NodeKind::Expression => "an expression",
            NodeKind::Error => "text that does not parse",
        }
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.noun())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("nothing at {}", describe_buf(path))]
#[non_exhaustive]
pub struct NotFound {
    pub path: Vec<SegBuf>,
}

impl NotFound {
    pub fn new(path: impl Into<Vec<SegBuf>>) -> Self {
        Self { path: path.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error(
    "index {index} is out of range for {len} items at {}",
    describe_buf(path)
)]
#[non_exhaustive]
pub struct IndexOutOfRange {
    pub path: Vec<SegBuf>,

    pub index: usize,

    pub len: usize,
}

impl IndexOutOfRange {
    pub fn new(path: impl Into<Vec<SegBuf>>, index: usize, len: usize) -> Self {
        Self {
            path: path.into(),
            index,
            len,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error(
    "{}: expected {}, found {found}",
    describe_buf(path),
    Expected(expected)
)]
#[non_exhaustive]
pub struct WrongKind {
    pub path: Vec<SegBuf>,

    pub expected: &'static [NodeKind],

    pub found: NodeKind,
}

impl WrongKind {
    pub fn new(
        path: impl Into<Vec<SegBuf>>,
        expected: &'static [NodeKind],
        found: NodeKind,
    ) -> Self {
        Self {
            path: path.into(),
            expected,
            found,
        }
    }
}

struct Expected(&'static [NodeKind]);

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, k) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" or ")?;
            }
            f.write_str(k.noun())?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error(
    "no {} key {wanted} at {}, but {} has the {} key {found}; address it with {} key or by position",
    wanted.kind(),
    describe_buf(path),
    entry(*index),
    found.kind(),
    article(found)
)]
#[non_exhaustive]
pub struct KeyTypeMismatch {
    pub path: Vec<SegBuf>,

    pub wanted: KeyBuf,

    pub found: KeyBuf,

    pub index: Option<usize>,
}

impl KeyTypeMismatch {
    pub fn new(
        path: impl Into<Vec<SegBuf>>,
        wanted: impl Into<KeyBuf>,
        found: impl Into<KeyBuf>,
    ) -> Self {
        Self {
            path: path.into(),
            wanted: wanted.into(),
            found: found.into(),
            index: None,
        }
    }

    #[must_use]
    pub fn at_index(mut self, index: usize) -> Self {
        self.index = Some(index);
        self
    }
}

fn entry(index: Option<usize>) -> String {
    match index {
        Some(i) => format!("entry {i}"),
        None => "an entry".to_string(),
    }
}

fn article(k: &KeyBuf) -> String {
    let name = k.kind().name();
    let a = if name.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("{a} {name}")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("key {key} already exists at {}", describe_buf(path))]
#[non_exhaustive]
pub struct KeyExists {
    pub path: Vec<SegBuf>,

    pub key: KeyBuf,
}

impl KeyExists {
    pub fn new(path: impl Into<Vec<SegBuf>>, key: impl Into<KeyBuf>) -> Self {
        Self {
            path: path.into(),
            key: key.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Occurrence {
    pub index: Option<usize>,

    pub range: Option<TextRange>,
}

impl Occurrence {
    pub fn index(index: usize) -> Self {
        Self {
            index: Some(index),
            range: None,
        }
    }

    pub fn range(range: TextRange) -> Self {
        Self {
            index: None,
            range: Some(range),
        }
    }

    pub fn new(index: usize, range: TextRange) -> Self {
        Self {
            index: Some(index),
            range: Some(range),
        }
    }

    pub fn offset(&self) -> Option<TextSize> {
        self.range.map(TextRange::start)
    }
}

impl fmt::Display for Occurrence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.index, self.range) {
            (Some(i), Some(r)) => write!(f, "entry {i} (byte {})", u32::from(r.start())),
            (Some(i), None) => write!(f, "entry {i}"),
            (None, Some(r)) => write!(f, "byte {}", u32::from(r.start())),
            (None, None) => f.write_str("an entry"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AmbiguousKey<K = KeyBuf> {
    pub path: Vec<SegBuf>,

    pub key: K,

    pub first: Occurrence,

    pub second: Occurrence,
}

impl AmbiguousKey<KeyBuf> {
    pub fn new(
        path: impl Into<Vec<SegBuf>>,
        key: impl Into<KeyBuf>,
        first: Occurrence,
        second: Occurrence,
    ) -> Self {
        Self::with_key(path, key.into(), first, second)
    }
}

impl<K> AmbiguousKey<K> {
    pub fn with_key(
        path: impl Into<Vec<SegBuf>>,
        key: K,
        first: Occurrence,
        second: Occurrence,
    ) -> Self {
        Self {
            path: path.into(),
            key,
            first,
            second,
        }
    }
}

impl<K: fmt::Display> fmt::Display for AmbiguousKey<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "key {} occurs more than once at {} ({} and {}); address one by position",
            self.key,
            describe_buf(&self.path),
            self.first,
            self.second
        )
    }
}

impl<K: fmt::Display + fmt::Debug> std::error::Error for AmbiguousKey<K> {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum InputKind {
    Name,

    Value,

    Comment,

    Path,

    Options,
}

impl InputKind {
    fn name(self) -> &'static str {
        match self {
            InputKind::Name => "name",
            InputKind::Value => "value",
            InputKind::Comment => "comment",
            InputKind::Path => "path",
            InputKind::Options => "options",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{}", self.describe())]
#[non_exhaustive]
pub struct InvalidInput {
    pub kind: InputKind,

    pub text: Option<String>,

    pub reason: String,

    pub offset: Option<TextSize>,
}

impl InvalidInput {
    pub fn new(kind: InputKind, reason: impl Into<String>) -> Self {
        Self {
            kind,
            text: None,
            reason: reason.into(),
            offset: None,
        }
    }

    pub fn name(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::new(InputKind::Name, reason).with_text(name)
    }

    pub fn value(reason: impl Into<String>) -> Self {
        Self::new(InputKind::Value, reason)
    }

    pub fn comment(reason: impl Into<String>) -> Self {
        Self::new(InputKind::Comment, reason)
    }

    pub fn path(reason: impl Into<String>) -> Self {
        Self::new(InputKind::Path, reason)
    }

    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    #[must_use]
    pub fn at(mut self, offset: TextSize) -> Self {
        self.offset = Some(offset);
        self
    }

    fn describe(&self) -> String {
        let mut s = format!("invalid {}", self.kind.name());
        if let Some(t) = &self.text {
            s.push(' ');
            let _ = crate::key::write_quoted(&mut s, t);
        }
        s.push_str(": ");
        s.push_str(&self.reason);
        if let Some(o) = self.offset {
            s.push_str(&format!(" (at byte {} of the input)", u32::from(o)));
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{operation} is not possible here: {reason}")]
#[non_exhaustive]
pub struct Unrepresentable {
    pub operation: &'static str,

    pub reason: String,
}

impl Unrepresentable {
    pub fn new(operation: &'static str, reason: impl Into<String>) -> Self {
        Self {
            operation,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("internal error (please report it with the input): {message}")]
#[non_exhaustive]
pub struct Internal {
    pub message: String,
}

impl Internal {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

macro_rules! classify {
    ($($t:ty => $c:ident),* $(,)?) => {
        $(impl Classify for $t {
            fn class(&self) -> ErrorClass {
                ErrorClass::$c
            }
        })*
    };
}

classify! {
    NotFound => Address,
    IndexOutOfRange => Address,
    WrongKind => Address,
    KeyTypeMismatch => Address,
    KeyExists => Conflict,
    InvalidInput => InvalidInput,
    crate::key::UnsupportedKey => InvalidInput,
    crate::layout::TooWide => InvalidInput,
    Unrepresentable => Unrepresentable,
    Internal => Internal,
}

#[macro_export]
macro_rules! delegate_classify {
    ($t:ty { $($v:ident),* $(,)? ; $($p:pat => $c:expr),* $(,)? }) => {
        impl $crate::Classify for $t {
            fn class(&self) -> $crate::ErrorClass {
                #[allow(unreachable_patterns)]
                match self {
                    $(Self::$v(e) => {

                        use $crate::Classify as _;
                        e.class()
                    })*
                    $($p => $c,)*
                }
            }
        }
    };
}

impl<K> Classify for AmbiguousKey<K> {
    fn class(&self) -> ErrorClass {
        ErrorClass::Ambiguous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::KeyBuf;

    #[test]
    fn messages() {
        let p = vec![SegBuf::from("a"), SegBuf::Index(1)];
        assert_eq!(
            NotFound::new(p.clone()).to_string(),
            "nothing at $.\"a\"[1]"
        );
        assert_eq!(
            IndexOutOfRange::new(p.clone(), 5, 2).to_string(),
            "index 5 is out of range for 2 items at $.\"a\"[1]"
        );
        assert_eq!(
            WrongKind::new(
                p.clone(),
                &[NodeKind::Mapping, NodeKind::Sequence],
                NodeKind::Scalar
            )
            .to_string(),
            "$.\"a\"[1]: expected a mapping or a sequence, found a scalar"
        );
        assert_eq!(
            KeyExists::new(vec![], KeyBuf::Integer(1)).to_string(),
            "key 1 already exists at $"
        );
        assert_eq!(
            KeyTypeMismatch::new(vec![], KeyBuf::Integer(200), "200").to_string(),
            "no integer key 200 at $, but an entry has the string key \"200\"; \
             address it with a string key or by position"
        );
        assert_eq!(
            Unrepresentable::new("set_style", "a comment would be lost").to_string(),
            "set_style is not possible here: a comment would be lost"
        );
    }

    #[test]
    fn ambiguous_with_ranges_and_a_custom_key_type() {
        let r = TextRange::new(TextSize::from(4), TextSize::from(5));
        let err: AmbiguousKey<String> = AmbiguousKey::with_key(
            vec![],
            "[1, 2]".to_string(),
            Occurrence::range(r),
            Occurrence::new(3, r),
        );
        assert_eq!(
            err.to_string(),
            "key [1, 2] occurs more than once at $ (byte 4 and entry 3 (byte 4)); address one by position"
        );
        assert_eq!(err.class(), ErrorClass::Ambiguous);
        assert_eq!(err.first.offset(), Some(TextSize::from(4)));
    }

    #[test]
    fn classes() {
        assert_eq!(Internal::new("x").class(), ErrorClass::Internal);
        assert_eq!(InvalidInput::comment("x").class(), ErrorClass::InvalidInput);
        assert_eq!(NotFound::new(vec![]).class(), ErrorClass::Address);
    }
}
