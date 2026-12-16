mod decode;
pub(crate) mod write;

use std::fmt;

use crate::ParseOptions;
use crate::error::{BuildError, Error, KeyError, ValueError};
use crate::layout::LayoutOptions;
use crate::path::{Seg, Step};

pub use crate::error::AmbiguousKey;
use crate::syntax::SyntaxTree;

pub use decode::{
    DecodeOptions, DuplicateKeys, TemplatePiece, label_text, template_parts, template_text,
};

#[derive(Debug, Clone)]
pub struct Number(String);

impl Number {
    pub fn from_spelling(text: &str) -> Option<Number> {
        crate::scalar::is_number(text).then(|| Number(text.to_string()))
    }

    pub fn from_i64(i: i64) -> Number {
        Number(i.to_string())
    }

    pub fn from_u64(u: u64) -> Number {
        Number(u.to_string())
    }

    pub fn from_f64(f: f64) -> Option<Number> {
        f.is_finite().then(|| Number(format!("{f:?}")))
    }

    pub fn spelling(&self) -> &str {
        &self.0
    }

    pub fn is_zero(&self) -> bool {
        self.decimal().digits.is_empty()
    }

    pub fn as_i64(&self) -> Option<i64> {
        crate::scalar::number_i64(&self.0)
    }

    pub fn as_u64(&self) -> Option<u64> {
        crate::scalar::number_u64(&self.0)
    }

    pub fn as_f64(&self) -> Option<f64> {
        crate::scalar::number_f64(&self.0)
    }

    pub(crate) fn negated(&self) -> Number {
        Number(match self.0.strip_prefix('-') {
            Some(rest) => rest.to_string(),
            None => format!("-{}", self.0),
        })
    }
}

impl Number {
    fn decimal(&self) -> crate::scalar::Decimal {
        crate::scalar::Decimal::parse(&self.0).expect("a Number is spelled as a number")
    }
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        self.decimal() == other.decimal()
    }
}

impl Eq for Number {}

impl std::hash::Hash for Number {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.decimal().hash(state);
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,

    Bool(bool),

    Number(Number),

    String(String),

    Array(Vec<Value>),

    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn from_tree(tree: &SyntaxTree) -> Result<Value, ValueError> {
        Self::from_tree_with(tree, &DecodeOptions::default())
    }

    pub fn from_tree_with(tree: &SyntaxTree, o: &DecodeOptions) -> Result<Value, ValueError> {
        decode::decode(tree, o)
    }

    pub fn from_node(node: &crate::ast::Node) -> Result<Value, ValueError> {
        Self::from_node_with(node, &DecodeOptions::default())
    }

    pub fn from_node_with(node: &crate::ast::Node, o: &DecodeOptions) -> Result<Value, ValueError> {
        decode::decode_node(node, o)
    }

    pub fn from_raw(raw: &crate::ast::RawExpr) -> Result<Value, ValueError> {
        Self::from_raw_with(raw, &DecodeOptions::default())
    }

    pub fn from_raw_with(
        raw: &crate::ast::RawExpr,
        o: &DecodeOptions,
    ) -> Result<Value, ValueError> {
        decode::decode_raw(raw, o)
    }

    pub fn from_expr(e: &crate::ast::Expr) -> Result<Value, ValueError> {
        Self::from_expr_with(e, &DecodeOptions::default())
    }

    pub fn from_expr_with(e: &crate::ast::Expr, o: &DecodeOptions) -> Result<Value, ValueError> {
        decode::decode_expr(e, o)
    }

    pub fn parse(src: &str) -> Result<Value, Error> {
        Self::parse_with(src, &ParseOptions::default(), &DecodeOptions::default())
    }

    pub fn parse_with(
        src: &str,
        parse: &ParseOptions,
        decode: &DecodeOptions,
    ) -> Result<Value, Error> {
        let (tree, errors) = crate::structure::parse(src, parse, 1);
        if let Some(e) = errors.into_iter().next() {
            return Err(Error::Parse(e));
        }
        Ok(Self::from_tree_with(&tree, decode)?)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<&Number> {
        match self {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.as_number()?.as_i64()
    }

    pub fn as_u64(&self) -> Option<u64> {
        self.as_number()?.as_u64()
    }

    pub fn as_f64(&self) -> Option<f64> {
        self.as_number()?.as_f64()
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn items(&self) -> &[Value] {
        self.as_array().unwrap_or(&[])
    }

    pub fn pairs(&self) -> &[(String, Value)] {
        self.as_object().unwrap_or(&[])
    }

    pub fn get(&self, key: &str) -> Result<Option<&Value>, AmbiguousKey> {
        let Value::Object(entries) = self else {
            return Ok(None);
        };
        let mut hits = entries.iter().enumerate().filter(|(_, (k, _))| k == key);
        let Some((first, (_, v))) = hits.next() else {
            return Ok(None);
        };
        match hits.next() {
            None => Ok(Some(v)),
            Some((second, _)) => Err(AmbiguousKey::new(
                Vec::new(),
                key,
                itocore::Occurrence::index(first),
                itocore::Occurrence::index(second),
            )),
        }
    }

    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.pairs()
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn get_index(&self, index: usize) -> Option<&Value> {
        match self {
            Value::Array(a) => a.get(index),
            Value::Object(o) => o.get(index).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn nth(&self, index: usize) -> Option<(&str, &Value)> {
        match self {
            Value::Object(o) => o.get(index).map(|(k, v)| (k.as_str(), v)),
            _ => None,
        }
    }

    pub fn get_path(&self, path: &[Seg<'_>]) -> Result<Option<&Value>, KeyError> {
        let mut cur = self;
        for (i, seg) in path.iter().enumerate() {
            let step = crate::path::step(*seg).map_err(|e| match e {
                crate::path::BadSeg::Unsupported(e) => KeyError::Unsupported(e),
                crate::path::BadSeg::Invalid(e) => KeyError::InvalidPath(e),
            })?;
            let next = match step {
                Step::Key(k) => cur.get(k).map_err(|mut e| {
                    e.path = itocore::to_bufs(&path[..i]);
                    e
                })?,
                Step::Index(n) => cur.get_index(n),
            };
            match next {
                Some(v) => cur = v,
                None => return Ok(None),
            }
        }
        Ok(Some(cur))
    }

    pub fn to_hcl_string(&self) -> Result<String, BuildError> {
        self.to_hcl_string_with(&LayoutOptions::default())
    }

    pub fn to_hcl_string_with(&self, layout: &LayoutOptions) -> Result<String, BuildError> {
        write::write(self, layout)
    }

    pub fn to_expr_string(&self) -> Result<String, BuildError> {
        self.to_expr_string_with(&LayoutOptions::default())
    }

    pub fn to_expr_string_with(&self, layout: &LayoutOptions) -> Result<String, BuildError> {
        write::write_expr(self, layout)
    }

    pub fn to_hcl_template_string_with(
        &self,
        layout: &LayoutOptions,
    ) -> Result<String, BuildError> {
        write::write_template(self, layout)
    }

    pub fn to_expr_template_string_with(
        &self,
        layout: &LayoutOptions,
    ) -> Result<String, BuildError> {
        write::write_expr_template(self, layout)
    }

    pub fn build(&self) -> Result<SyntaxTree, BuildError> {
        self.build_with(&LayoutOptions::default())
    }

    pub fn build_with(&self, layout: &LayoutOptions) -> Result<SyntaxTree, BuildError> {
        crate::parse(&self.to_hcl_string_with(layout)?).map_err(|e| {
            BuildError::Internal(itocore::Internal::new(format!(
                "the text written for the value does not parse: {e}"
            )))
        })
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_expr_string().map_err(|_| fmt::Error)?)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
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
    fn from(i: i64) -> Self {
        Value::Number(Number::from_i64(i))
    }
}

impl From<i32> for Value {
    fn from(i: i32) -> Self {
        Value::Number(Number::from_i64(i64::from(i)))
    }
}

impl From<u64> for Value {
    fn from(u: u64) -> Self {
        Value::Number(Number::from_u64(u))
    }
}

impl From<u32> for Value {
    fn from(u: u32) -> Self {
        Value::Number(Number::from_u64(u64::from(u)))
    }
}

impl TryFrom<f64> for Value {
    type Error = NotFinite;

    fn try_from(f: f64) -> Result<Self, NotFinite> {
        Number::from_f64(f).map(Value::Number).ok_or(NotFinite(f))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("{0} is not a finite number, which HCL cannot write")]
pub struct NotFinite(pub f64);

impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Array(v)
    }
}

impl From<Vec<(String, Value)>> for Value {
    fn from(v: Vec<(String, Value)>) -> Self {
        Value::Object(v)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(o: Option<T>) -> Self {
        o.map_or(Value::Null, Into::into)
    }
}

impl<K: Into<String>, V: Into<Value>> FromIterator<(K, V)> for Value {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Value::Object(
            iter.into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }
}
