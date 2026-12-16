mod access;
pub(crate) mod decode;
pub(crate) mod key;
#[cfg(test)]
mod lookup_tests;
pub(crate) mod plain;
#[cfg(feature = "serde")]
mod serde_impl;
#[cfg(feature = "serde")]
pub use serde_impl::{DeError, ValueDeserializer, from_value};
pub(crate) mod write;

pub use decode::{
    BIG_FLOAT_TAG, BIG_INTEGER_TAG, BigNumbers, DecodeOptions, DuplicateKeys, MergeKeys,
    TagMismatch, UnknownTags, ValueError, ValueErrorKind,
};
pub use key::{AmbiguousKey, KeyEq, LookupError, PathError, compare_values, entry_keys, get_entry};
pub use plain::{
    Loss, PlainAliases, PlainAnchors, PlainDups, PlainError, PlainKeys, PlainOptions, PlainTags,
};
pub use write::BuildError;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,

    Bool(bool),

    Integer(i64),

    Float(f64),

    String(String),

    Array(Vec<Value>),

    Object(Vec<(Value, Value)>),

    Tagged(String, Box<Value>),

    Anchored(String, Box<Value>),

    Alias(String),
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s)
    }
}

impl From<&String> for Value {
    fn from(s: &String) -> Self {
        Value::String(s.clone())
    }
}

impl From<i64> for Value {
    fn from(n: i64) -> Self {
        Value::Integer(n)
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Value::Float(f)
    }
}

impl From<crate::Key<'_>> for Value {
    fn from(key: crate::Key<'_>) -> Self {
        Value::from(key.to_buf())
    }
}

impl From<crate::KeyBuf> for Value {
    fn from(key: crate::KeyBuf) -> Self {
        match key {
            crate::KeyBuf::String(s) => Value::String(s),
            crate::KeyBuf::Integer(n) => Value::Integer(n),
            crate::KeyBuf::Float(f) => Value::Float(f),
            crate::KeyBuf::Bool(b) => Value::Bool(b),
            crate::KeyBuf::Null => Value::Null,
            other => unreachable!("a key variant this crate does not know: {other:?}"),
        }
    }
}

impl<'a> From<&'a Value> for itocore::Fragment<'a, Value> {
    fn from(value: &'a Value) -> Self {
        itocore::Fragment::Value(value)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.flow_text() {
            Ok(text) => f.write_str(&text),
            Err(_) => write!(f, "{self:?}"),
        }
    }
}

pub(crate) fn same_shape(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Integer(x), Value::Integer(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Alias(x), Value::Alias(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_shape(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((xk, xv), (yk, yv))| same_shape(xk, yk) && same_shape(xv, yv))
        }
        (Value::Tagged(s, x), Value::Tagged(t, y))
        | (Value::Anchored(s, x), Value::Anchored(t, y)) => s == t && same_shape(x, y),
        _ => false,
    }
}

pub(crate) fn same_shapes(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_shape(x, y))
}

pub fn document_shapes(tree: &crate::SyntaxTree) -> Result<Vec<Value>, ValueError> {
    decode::shape_of_stream(tree)
}
