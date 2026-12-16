use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum Key<'a> {
    String(&'a str),

    Integer(i64),

    Float(f64),

    Bool(bool),

    Null,
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum KeyBuf {
    String(String),

    Integer(i64),

    Float(f64),

    Bool(bool),

    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyKind {
    String,

    Integer,

    Float,

    Bool,

    Null,
}

impl KeyKind {
    pub fn name(self) -> &'static str {
        match self {
            KeyKind::String => "string",
            KeyKind::Integer => "integer",
            KeyKind::Float => "float",
            KeyKind::Bool => "boolean",
            KeyKind::Null => "null",
        }
    }
}

impl fmt::Display for KeyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl<'a> Key<'a> {
    pub const fn str(s: &'a str) -> Self {
        Key::String(s)
    }

    pub fn kind(&self) -> KeyKind {
        match self {
            Key::String(_) => KeyKind::String,
            Key::Integer(_) => KeyKind::Integer,
            Key::Float(_) => KeyKind::Float,
            Key::Bool(_) => KeyKind::Bool,
            Key::Null => KeyKind::Null,
        }
    }

    pub fn as_str(&self) -> Option<&'a str> {
        match self {
            Key::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn require_string(self, format: &'static str) -> Result<&'a str, UnsupportedKey> {
        match self {
            Key::String(s) => Ok(s),
            other => Err(UnsupportedKey {
                key: other.into(),
                format,
            }),
        }
    }

    pub fn canonical_text(&self) -> Cow<'a, str> {
        match self {
            Key::String(s) => Cow::Borrowed(s),
            Key::Integer(n) => Cow::Owned(n.to_string()),
            Key::Float(x) => Cow::Owned(format!("{x:?}")),
            Key::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
            Key::Null => Cow::Borrowed("null"),
        }
    }

    pub fn same_spelling(&self, other: &Key<'_>) -> bool {
        self.kind() != other.kind() && self.canonical_text() == other.canonical_text()
    }

    pub fn to_buf(&self) -> KeyBuf {
        (*self).into()
    }
}

impl KeyBuf {
    pub fn as_key(&self) -> Key<'_> {
        match self {
            KeyBuf::String(s) => Key::String(s),
            KeyBuf::Integer(n) => Key::Integer(*n),
            KeyBuf::Float(x) => Key::Float(*x),
            KeyBuf::Bool(b) => Key::Bool(*b),
            KeyBuf::Null => Key::Null,
        }
    }

    pub fn kind(&self) -> KeyKind {
        self.as_key().kind()
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Canon<'a> {
    String(&'a str),
    Integer(i64),
    Float(u64),
    Bool(bool),
    Null,
}

impl<'a> Key<'a> {
    fn canon(&self) -> Canon<'a> {
        match *self {
            Key::String(s) => Canon::String(s),
            Key::Integer(n) => Canon::Integer(n),
            Key::Float(x) => Canon::Float(x.to_bits()),
            Key::Bool(b) => Canon::Bool(b),
            Key::Null => Canon::Null,
        }
    }
}

impl PartialEq for Key<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.canon() == other.canon()
    }
}
impl Eq for Key<'_> {}
impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.canon().hash(state);
    }
}

impl PartialEq for KeyBuf {
    fn eq(&self, other: &Self) -> bool {
        self.as_key() == other.as_key()
    }
}
impl Eq for KeyBuf {}
impl Hash for KeyBuf {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_key().hash(state);
    }
}

impl PartialEq<Key<'_>> for KeyBuf {
    fn eq(&self, other: &Key<'_>) -> bool {
        self.as_key() == *other
    }
}
impl PartialEq<KeyBuf> for Key<'_> {
    fn eq(&self, other: &KeyBuf) -> bool {
        *self == other.as_key()
    }
}

impl<'a> From<&'a str> for Key<'a> {
    fn from(s: &'a str) -> Self {
        Key::String(s)
    }
}
impl<'a> From<&'a String> for Key<'a> {
    fn from(s: &'a String) -> Self {
        Key::String(s)
    }
}
impl From<i64> for Key<'_> {
    fn from(n: i64) -> Self {
        Key::Integer(n)
    }
}
impl From<f64> for Key<'_> {
    fn from(x: f64) -> Self {
        Key::Float(x)
    }
}
impl From<bool> for Key<'_> {
    fn from(b: bool) -> Self {
        Key::Bool(b)
    }
}
impl From<Key<'_>> for KeyBuf {
    fn from(k: Key<'_>) -> Self {
        match k {
            Key::String(s) => KeyBuf::String(s.to_string()),
            Key::Integer(n) => KeyBuf::Integer(n),
            Key::Float(x) => KeyBuf::Float(x),
            Key::Bool(b) => KeyBuf::Bool(b),
            Key::Null => KeyBuf::Null,
        }
    }
}
impl From<&str> for KeyBuf {
    fn from(s: &str) -> Self {
        KeyBuf::String(s.to_string())
    }
}
impl From<String> for KeyBuf {
    fn from(s: String) -> Self {
        KeyBuf::String(s)
    }
}

impl fmt::Display for Key<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::String(s) => write_quoted(f, s),
            other => f.write_str(&other.canonical_text()),
        }
    }
}

impl fmt::Display for KeyBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_key().fmt(f)
    }
}

pub(crate) fn write_quoted(f: &mut impl fmt::Write, s: &str) -> fmt::Result {
    f.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            c if c.is_control() => write!(f, "\\u{:04x}", c as u32)?,
            c => f.write_char(c)?,
        }
    }
    f.write_char('"')
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{format} keys are strings, so the {} key {key} names nothing; use the string key {}",
    key.kind(),
    Key::String(&key.as_key().canonical_text())
)]
#[non_exhaustive]
pub struct UnsupportedKey {
    pub key: KeyBuf,

    pub format: &'static str,
}

impl UnsupportedKey {
    pub fn new(key: impl Into<KeyBuf>, format: &'static str) -> Self {
        Self {
            key: key.into(),
            format,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn literal_inference() {
        assert_eq!(Key::from(200), Key::Integer(200));
        assert_eq!(Key::from(1.5), Key::Float(1.5));
        assert_eq!(Key::from(true), Key::Bool(true));
    }

    #[test]
    fn types_never_equal() {
        assert_ne!(Key::Integer(1), Key::Float(1.0));
        assert_ne!(Key::String("1"), Key::Integer(1));
        assert_ne!(Key::String("null"), Key::Null);
        assert_ne!(Key::Bool(true), Key::String("true"));
    }

    #[test]
    fn hash_agrees_with_eq() {
        let mut set = HashSet::new();
        assert!(set.insert(KeyBuf::Float(f64::NAN)));
        assert!(!set.insert(KeyBuf::Float(f64::NAN)));
        assert!(set.insert(KeyBuf::Float(0.0)));
        assert!(set.insert(KeyBuf::Float(-0.0)));
        assert!(set.insert(KeyBuf::from("1")));
        assert!(set.insert(KeyBuf::Integer(1)));
        assert_eq!(set.len(), 5);
    }

    #[test]
    fn spelling() {
        assert!(Key::String("200").same_spelling(&Key::Integer(200)));
        assert!(Key::Bool(true).same_spelling(&Key::String("true")));
        assert!(!Key::String("200").same_spelling(&Key::String("200")));
        assert!(!Key::String("0200").same_spelling(&Key::Integer(200)));
        assert_eq!(Key::Float(1.0).canonical_text(), "1.0");
    }

    #[test]
    fn display() {
        assert_eq!(Key::String("a\"b\n\u{1}").to_string(), r#""a\"b\n\u0001""#);
        assert_eq!(KeyBuf::Null.to_string(), "null");
        assert_eq!(Key::Float(-0.0).to_string(), "-0.0");
    }

    #[test]
    fn owned_round_trip() {
        let k = Key::String("x");
        assert_eq!(k.to_buf().as_key(), k);
        assert_eq!(k.to_buf(), k);
    }
}
