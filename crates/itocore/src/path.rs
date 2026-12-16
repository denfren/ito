use std::fmt;

use crate::key::{Key, KeyBuf, UnsupportedKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Seg<'a> {
    Key(Key<'a>),

    Index(usize),

    Document(usize),
}

impl<'a> Seg<'a> {
    pub const fn key(key: &'a str) -> Self {
        Seg::Key(Key::String(key))
    }

    pub fn as_key(&self) -> Option<Key<'a>> {
        match self {
            Seg::Key(k) => Some(*k),
            _ => None,
        }
    }

    pub fn as_str_key(&self) -> Option<&'a str> {
        self.as_key().and_then(|k| k.as_str())
    }

    pub fn to_buf(&self) -> SegBuf {
        (*self).into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrStep<'a> {
    Key(&'a str),

    Index(usize),
}

impl<'a> Seg<'a> {
    pub fn str_step(&self, format: &'static str) -> Result<Option<StrStep<'a>>, UnsupportedKey> {
        match self {
            Seg::Key(k) => k.require_string(format).map(|k| Some(StrStep::Key(k))),
            Seg::Index(i) => Ok(Some(StrStep::Index(*i))),
            _ => Ok(None),
        }
    }
}

impl<'a> From<&'a str> for Seg<'a> {
    fn from(k: &'a str) -> Self {
        Seg::Key(Key::String(k))
    }
}

impl<'a> From<&'a String> for Seg<'a> {
    fn from(k: &'a String) -> Self {
        Seg::Key(Key::String(k))
    }
}

impl<'a> From<Key<'a>> for Seg<'a> {
    fn from(k: Key<'a>) -> Self {
        Seg::Key(k)
    }
}

impl From<usize> for Seg<'_> {
    fn from(i: usize) -> Self {
        Seg::Index(i)
    }
}

impl fmt::Display for Seg<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Seg::Key(k) => write!(f, ".{k}"),
            Seg::Index(i) => write!(f, "[{i}]"),
            Seg::Document(i) => write!(f, "#{i}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Children {
    Missing,

    Leaf(crate::NodeKind),

    Paths(Vec<Vec<SegBuf>>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SegBuf {
    Key(KeyBuf),

    Index(usize),

    Document(usize),
}

impl SegBuf {
    pub fn as_seg(&self) -> Seg<'_> {
        match self {
            SegBuf::Key(k) => Seg::Key(k.as_key()),
            SegBuf::Index(i) => Seg::Index(*i),
            SegBuf::Document(i) => Seg::Document(*i),
        }
    }
}

impl From<Seg<'_>> for SegBuf {
    fn from(s: Seg<'_>) -> Self {
        match s {
            Seg::Key(k) => SegBuf::Key(k.into()),
            Seg::Index(i) => SegBuf::Index(i),
            Seg::Document(i) => SegBuf::Document(i),
        }
    }
}

impl From<&str> for SegBuf {
    fn from(k: &str) -> Self {
        SegBuf::Key(k.into())
    }
}

impl From<usize> for SegBuf {
    fn from(i: usize) -> Self {
        SegBuf::Index(i)
    }
}

impl fmt::Display for SegBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_seg().fmt(f)
    }
}

pub fn segs(path: &[SegBuf]) -> Vec<Seg<'_>> {
    path.iter().map(SegBuf::as_seg).collect()
}

pub fn to_bufs(path: &[Seg<'_>]) -> Vec<SegBuf> {
    path.iter().map(Seg::to_buf).collect()
}

pub fn describe(path: &[Seg<'_>]) -> String {
    DisplayPath(path).to_string()
}

pub fn describe_buf(path: &[SegBuf]) -> String {
    let mut s = String::from("$");
    for seg in path {
        s.push_str(&seg.to_string());
    }
    s
}

#[derive(Debug, Clone, Copy)]
pub struct DisplayPath<'p, 'a>(pub &'p [Seg<'a>]);

impl fmt::Display for DisplayPath<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("$")?;
        for seg in self.0 {
            seg.fmt(f)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_keys() {
        assert_eq!(
            describe(&[Seg::key("a\"b"), Seg::Index(2), Seg::key("c")]),
            "$.\"a\\\"b\"[2].\"c\""
        );
    }

    #[test]
    fn typed_and_string_keys_render_apart() {
        assert_ne!(
            describe(&[Seg::key("true")]),
            describe(&[Seg::Key(Key::Bool(true))])
        );
        assert_eq!(describe(&[Seg::Key(Key::Null)]), "$.null");
    }

    #[test]
    fn owned_round_trip() {
        let path = [
            Seg::Document(0),
            Seg::key("a"),
            Seg::Index(3),
            Seg::Key(Key::Integer(-1)),
        ];
        let owned = to_bufs(&path);
        assert_eq!(segs(&owned), path);
        assert_eq!(describe_buf(&owned), describe(&path));
    }

    #[test]
    fn conversions() {
        let s = String::from("k");
        let p: Vec<Seg> = vec![
            "a".into(),
            (&s).into(),
            1usize.into(),
            Key::Integer(1).into(),
        ];
        assert_eq!(p[0].as_str_key(), Some("a"));
        assert_eq!(p[1].as_str_key(), Some("k"));
        assert_eq!(p[2].as_str_key(), None);
        assert_eq!(p[3].as_str_key(), None);
        assert_eq!(p[3].as_key(), Some(Key::Integer(1)));
    }
}
