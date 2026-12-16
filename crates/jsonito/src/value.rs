use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;

use itocore::{Fragment, Occurrence};
use rowan::{TextRange, TextSize};

pub use crate::error::{AmbiguousKey, KeyError, NotFinite};

use crate::ast::{self, AstNode, Node, ScalarKind};
use crate::error::{BuildError, Error, Internal, InvalidInput, ValueError, ValueErrorKind};
use crate::layout::{LayoutOptions, Newline};
use crate::lexer::is_number;
use crate::parser::{ParseOptions, parse, parse_with};
use crate::path::{FORMAT, Seg, describe, to_bufs};
use crate::quoting as strings;
use crate::syntax::{SyntaxNode, SyntaxTree};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Number(String);

impl Number {
    pub fn from_spelling(spelling: &str) -> Option<Number> {
        is_number(spelling).then(|| Number(spelling.to_string()))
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

    pub fn as_i64(&self) -> Option<i64> {
        self.0.parse().ok()
    }

    pub fn as_u64(&self) -> Option<u64> {
        self.0.parse().ok()
    }

    pub fn as_f64(&self) -> Option<f64> {
        self.0.parse::<f64>().ok().filter(|f| f.is_finite())
    }
}

impl std::fmt::Display for Number {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DuplicateKeys {
    #[default]
    Keep,

    Last,

    First,

    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct DecodeOptions {
    pub duplicate_keys: DuplicateKeys,

    pub skip_errors: bool,
}

impl DecodeOptions {
    pub fn with_duplicate_keys(mut self, duplicate_keys: DuplicateKeys) -> Self {
        self.duplicate_keys = duplicate_keys;
        self
    }

    pub fn with_skip_errors(mut self, skip_errors: bool) -> Self {
        self.skip_errors = skip_errors;
        self
    }
}

impl Value {
    pub fn from_tree(tree: &SyntaxTree) -> Result<Value, ValueError> {
        Self::from_tree_with(tree, &DecodeOptions::default())
    }

    pub fn from_tree_with(tree: &SyntaxTree, options: &DecodeOptions) -> Result<Value, ValueError> {
        let mut docs = ast::documents(tree);
        let Some(doc) = docs.next() else {
            return Err(ValueError::new(
                ValueErrorKind::NotADocument,
                TextRange::empty(TextSize::from(0)),
                "the tree has no document",
            ));
        };
        if let Some(second) = docs.next() {
            return Err(ValueError::new(
                ValueErrorKind::MultipleDocuments,
                TextRange::empty(second.text_range().start()),
                "the tree has several documents; use Value::from_stream",
            ));
        }

        let value = document_value(&doc, options)?;
        broken(tree, options)?;
        Ok(value)
    }

    pub fn from_stream(tree: &SyntaxTree) -> Result<Vec<Value>, ValueError> {
        Self::from_stream_with(tree, &DecodeOptions::default())
    }

    pub fn from_stream_with(
        tree: &SyntaxTree,
        options: &DecodeOptions,
    ) -> Result<Vec<Value>, ValueError> {
        let values = ast::documents(tree)
            .map(|d| document_value(&d, options))
            .collect::<Result<Vec<_>, _>>()?;
        broken(tree, options)?;
        Ok(values)
    }

    pub fn from_node(node: &Node) -> Result<Value, ValueError> {
        Self::from_node_with(node, &DecodeOptions::default())
    }

    pub fn from_node_with(node: &Node, options: &DecodeOptions) -> Result<Value, ValueError> {
        decode(node, options)
    }

    pub fn parse(text: &str) -> Result<Value, Error> {
        let tree = parse(text)?;
        Ok(Self::from_tree(&tree)?)
    }

    pub fn parse_with(
        text: &str,
        parse_options: &ParseOptions,
        options: &DecodeOptions,
    ) -> Result<Value, Error> {
        let tree = parse_with(text, parse_options)?;
        if parse_options.multiple_documents {
            let mut all = Self::from_stream_with(&tree, options)?;
            if all.len() == 1 {
                return Ok(all.remove(0));
            }
        }
        Ok(Self::from_tree_with(&tree, options)?)
    }
}

fn broken(tree: &SyntaxTree, options: &DecodeOptions) -> Result<(), ValueError> {
    if options.skip_errors {
        return Ok(());
    }
    match tree.errors().first() {
        Some(e) => Err(ValueError::new(
            ValueErrorKind::Recovered,
            TextRange::empty(e.offset),
            format!("the source has an error: {}", e.message),
        )),
        None => Ok(()),
    }
}

fn no_junk(node: &SyntaxNode, options: &DecodeOptions) -> Result<(), ValueError> {
    if options.skip_errors {
        return Ok(());
    }
    match node
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == crate::syntax::SyntaxKind::ERROR)
    {
        Some(t) => Err(ValueError::new(
            ValueErrorKind::Recovered,
            t.text_range(),
            format!("the source has an error: skipped {:?}", t.text()),
        )),
        None => Ok(()),
    }
}

fn document_value(doc: &ast::Document, options: &DecodeOptions) -> Result<Value, ValueError> {
    no_junk(doc.syntax(), options)?;
    let node = doc.value().ok_or_else(|| {
        ValueError::new(
            ValueErrorKind::NoValue,
            TextRange::empty(doc.text_range().end()),
            "document has no value",
        )
    })?;
    decode(&node, options)
}

fn lone(range: TextRange) -> ValueError {
    ValueError::new(
        ValueErrorKind::LoneSurrogate,
        range,
        "string holds a lone surrogate escape",
    )
}

fn decode(n: &Node, options: &DecodeOptions) -> Result<Value, ValueError> {
    Ok(match n {
        Node::Scalar(s) => match s.kind() {
            ScalarKind::Null => Value::Null,
            ScalarKind::True => Value::Bool(true),
            ScalarKind::False => Value::Bool(false),
            ScalarKind::Number => Value::Number(Number(s.text())),
            ScalarKind::String => Value::String(
                strings::decode_string(&s.text()).ok_or_else(|| lone(s.text_range()))?,
            ),
        },
        Node::Array(a) => Value::Array({
            no_junk(a.syntax(), options)?;
            a.elements()
                .map(|e| decode(&e, options))
                .collect::<Result<_, _>>()?
        }),
        Node::Object(o) => {
            no_junk(o.syntax(), options)?;
            let mut members: Vec<(String, Value)> = Vec::new();

            let mut index: HashMap<String, usize> = HashMap::new();
            for m in o.entries() {
                no_junk(m.syntax(), options)?;
                let token = m.key_token().ok_or_else(|| missing(m.syntax(), "key"))?;
                let key =
                    strings::decode_string(token.text()).ok_or_else(|| lone(token.text_range()))?;
                let value = m.value().ok_or_else(|| missing(m.syntax(), "value"))?;
                let value = decode(&value, options)?;
                if options.duplicate_keys == DuplicateKeys::Keep {
                    members.push((key, value));
                    continue;
                }
                match index.entry(key) {
                    Entry::Vacant(e) => {
                        members.push((e.key().clone(), value));
                        e.insert(members.len() - 1);
                    }
                    Entry::Occupied(e) => match options.duplicate_keys {
                        DuplicateKeys::First => {}
                        DuplicateKeys::Last => members[*e.get()].1 = value,
                        _ => {
                            return Err(ValueError::new(
                                ValueErrorKind::DuplicateKey,
                                token.text_range(),
                                format!("duplicate key {}", strings::quote_string(e.key())),
                            ));
                        }
                    },
                }
            }
            Value::Object(members)
        }
    })
}

fn missing(member: &SyntaxNode, what: &str) -> ValueError {
    ValueError::new(
        ValueErrorKind::NoValue,
        member.text_range(),
        format!("member has no {what}"),
    )
}

impl Value {
    pub fn number(spelling: &str) -> Option<Value> {
        Number::from_spelling(spelling).map(Value::Number)
    }

    pub fn from_f64(f: f64) -> Option<Value> {
        Number::from_f64(f).map(Value::Number)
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

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Number(n) => n.as_i64(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Number(n) => n.as_u64(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => n.as_f64(),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<&Number> {
        match self {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    pub fn as_number_str(&self) -> Option<&str> {
        self.as_number().map(Number::spelling)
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

    pub fn get<'a>(&'a self, key: &str) -> Result<Option<&'a Value>, AmbiguousKey> {
        self.get_in(key, &[])
    }

    fn get_in<'a>(&'a self, key: &str, at: &[Seg<'_>]) -> Result<Option<&'a Value>, AmbiguousKey> {
        let mut found = self
            .pairs()
            .iter()
            .enumerate()
            .filter(|(_, (k, _))| k == key);
        let Some((first, (_, value))) = found.next() else {
            return Ok(None);
        };
        match found.next() {
            None => Ok(Some(value)),
            Some((second, _)) => Err(AmbiguousKey::new(
                to_bufs(at),
                key,
                Occurrence::index(first),
                Occurrence::index(second),
            )),
        }
    }

    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.pairs()
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn pairs(&self) -> &[(String, Value)] {
        self.as_object().unwrap_or_default()
    }

    pub fn nth(&self, index: usize) -> Option<(&str, &Value)> {
        self.pairs().get(index).map(|(k, v)| (k.as_str(), v))
    }

    pub fn items(&self) -> &[Value] {
        self.as_array().unwrap_or_default()
    }

    pub fn get_index(&self, index: usize) -> Option<&Value> {
        self.as_array()?.get(index)
    }

    pub fn get_path(&self, path: &[Seg<'_>]) -> Result<Option<&Value>, KeyError> {
        for (i, seg) in path.iter().enumerate() {
            match seg.str_step(FORMAT)? {
                Some(_) => {}
                None => {
                    return Err(InvalidInput::path(format!(
                        "{}: a Value is one document, a document step names nothing in it",
                        describe(&path[..=i])
                    ))
                    .into());
                }
            }
        }
        let mut cur = self;
        for (i, seg) in path.iter().enumerate() {
            let next = match (seg, cur) {
                (Seg::Key(k), _) => cur.get_in(k.require_string(FORMAT)?, &path[..i])?,
                (Seg::Index(n), Value::Object(o)) => o.get(*n).map(|(_, v)| v),
                (Seg::Index(n), _) => cur.get_index(*n),
                _ => None,
            };
            match next {
                Some(v) => cur = v,
                None => return Ok(None),
            }
        }
        Ok(Some(cur))
    }

    pub fn depth(&self) -> usize {
        itocore::depth(self, Value::children)
    }

    pub(crate) fn exceeds_depth(&self, max_depth: usize) -> bool {
        itocore::exceeds_depth(self, max_depth, Value::children)
    }

    fn children(&self) -> Option<Box<dyn Iterator<Item = &Value> + '_>> {
        match self {
            Value::Array(a) => Some(Box::new(a.iter())),
            Value::Object(o) => Some(Box::new(o.iter().map(|(_, v)| v))),
            _ => None,
        }
    }
}

impl Value {
    pub fn to_compact(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None);
        out
    }

    pub(crate) fn to_pretty_at(&self, indent: &str, base: &str, newline: &str) -> String {
        let mut out = String::new();
        let fmt = Fmt {
            unit: indent,
            base,
            nl: newline,
        };
        self.write(&mut out, Some(&fmt));
        out
    }

    pub fn to_json_string(&self) -> Result<String, BuildError> {
        self.to_json_string_with(&LayoutOptions::default())
    }

    pub fn to_json_string_with(&self, layout: &LayoutOptions) -> Result<String, BuildError> {
        layout.check()?;
        self.check_depth()?;
        let nl = layout.newline.unwrap_or(Newline::Lf).as_str();
        let mut out = String::new();
        match layout.indent {
            None => self.write(&mut out, None),
            Some(n) => {
                let unit = " ".repeat(n);
                let fmt = Fmt {
                    unit: &unit,
                    base: "",
                    nl,
                };
                self.write(&mut out, Some(&fmt));
            }
        }
        if layout.trailing_newline {
            out.push_str(nl);
        }
        Ok(out)
    }

    pub fn build(&self) -> Result<SyntaxTree, BuildError> {
        self.build_with(&LayoutOptions::default())
    }

    pub fn build_with(&self, layout: &LayoutOptions) -> Result<SyntaxTree, BuildError> {
        let text = self.to_json_string_with(layout)?;
        parse(&text)
            .map_err(|e| Internal::new(format!("built text does not parse ({e}): {text:?}")).into())
    }

    pub fn to_multi_string(docs: &[Value]) -> Result<String, BuildError> {
        Self::to_multi_string_with(docs, &LayoutOptions::default())
    }

    pub fn to_multi_string_with(
        docs: &[Value],
        layout: &LayoutOptions,
    ) -> Result<String, BuildError> {
        layout.check()?;
        let each = layout.clone().with_trailing_newline(true);
        let mut out = String::new();
        for doc in docs {
            out.push_str(&doc.to_json_string_with(&each)?);
        }
        Ok(out)
    }

    fn check_depth(&self) -> Result<(), BuildError> {
        let max_depth = ParseOptions::DEFAULT_MAX_DEPTH;
        if self.exceeds_depth(max_depth) {
            return Err(BuildError::TooDeep { max_depth });
        }
        Ok(())
    }

    fn write(&self, out: &mut String, fmt: Option<&Fmt>) {
        enum Open<'a> {
            Array(std::slice::Iter<'a, Value>),
            Object(std::slice::Iter<'a, (String, Value)>),
        }

        let mut stack: Vec<(Open<'_>, bool)> = Vec::new();
        let mut next = Some(self);
        loop {
            if let Some(v) = next.take() {
                match v {
                    Value::Null => out.push_str("null"),
                    Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                    Value::Number(n) => out.push_str(n.spelling()),
                    Value::String(s) => out.push_str(&strings::quote_string(s)),
                    Value::Array(items) if items.is_empty() => out.push_str("[]"),
                    Value::Object(items) if items.is_empty() => out.push_str("{}"),
                    Value::Array(items) => {
                        out.push('[');
                        stack.push((Open::Array(items.iter()), false));
                    }
                    Value::Object(items) => {
                        out.push('{');
                        stack.push((Open::Object(items.iter()), false));
                    }
                }
            }
            let level = stack.len();
            let Some((open, started)) = stack.last_mut() else {
                break;
            };
            let item = match open {
                Open::Array(it) => it.next().map(|v| (None, v)),
                Open::Object(it) => it.next().map(|(k, v)| (Some(k), v)),
            };
            match item {
                Some((key, v)) => {
                    if *started {
                        out.push(',');
                    }
                    *started = true;
                    if let Some(f) = fmt {
                        line(out, f, level);
                    }
                    if let Some(k) = key {
                        out.push_str(&strings::quote_string(k));
                        out.push(':');
                        if fmt.is_some() {
                            out.push(' ');
                        }
                    }
                    next = Some(v);
                }
                None => {
                    let closer = match open {
                        Open::Array(_) => ']',
                        Open::Object(_) => '}',
                    };
                    if let Some(f) = fmt {
                        line(out, f, level - 1);
                    }
                    out.push(closer);
                    stack.pop();
                }
            }
        }
    }
}

struct Fmt<'a> {
    unit: &'a str,
    base: &'a str,
    nl: &'a str,
}

fn line(out: &mut String, fmt: &Fmt, level: usize) {
    out.push_str(fmt.nl);
    out.push_str(fmt.base);
    for _ in 0..level {
        out.push_str(fmt.unit);
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_compact())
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
impl From<Number> for Value {
    fn from(n: Number) -> Self {
        Value::Number(n)
    }
}

macro_rules! from_integer {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Self {
                Value::Number(Number(n.to_string()))
            }
        }
    )*};
}
from_integer!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(items: Vec<T>) -> Self {
        Value::Array(items.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Value>> FromIterator<T> for Value {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Value::Array(iter.into_iter().map(Into::into).collect())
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

impl TryFrom<f64> for Value {
    type Error = NotFinite;

    fn try_from(f: f64) -> Result<Self, NotFinite> {
        Value::from_f64(f).ok_or(NotFinite(f))
    }
}

impl<'a> From<&'a Value> for Fragment<'a, Value> {
    fn from(v: &'a Value) -> Self {
        Fragment::Value(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::LayoutError;

    fn val(s: &str) -> Value {
        Value::from_tree(&crate::parse(s).unwrap()).unwrap()
    }

    #[test]
    fn decode_preserves_order_dups_and_number_spelling() {
        let v = val(r#"{"b": 1.0, "a": [1e2, null, true], "b": "x"}"#);
        assert_eq!(v.to_compact(), r#"{"b":1.0,"a":[1e2,null,true],"b":"x"}"#);
    }

    fn pretty(v: &Value, indent: usize) -> String {
        v.to_json_string_with(&LayoutOptions::default().with_indent(indent))
            .unwrap()
    }

    #[test]
    fn pretty_layout() {
        let v = val(r#"{"a":[1,{"b":[]}],"c":{}}"#);
        assert_eq!(
            pretty(&v, 2),
            "{\n  \"a\": [\n    1,\n    {\n      \"b\": []\n    }\n  ],\n  \"c\": {}\n}"
        );
    }

    #[test]
    fn pretty_at_shifts_to_base_and_newline() {
        let v = Value::Array(vec![
            Value::from(1i64),
            Value::Object(vec![("a".into(), Value::Null)]),
        ]);
        assert_eq!(
            v.to_pretty_at("\t", "  ", "\r\n"),
            "[\r\n  \t1,\r\n  \t{\r\n  \t\t\"a\": null\r\n  \t}\r\n  ]"
        );
    }

    #[test]
    fn output_always_parses() {
        let v = Value::Object(vec![
            (
                "k\"\n".into(),
                Value::Array(vec![Value::from("é\u{1}"), Value::from(-3i64), Value::Null]),
            ),
            ("".into(), Value::from(true)),
        ]);
        for s in [v.to_compact(), pretty(&v, 1)] {
            assert_eq!(val(&s), v);
        }
    }

    #[test]
    fn number_constructor_validates() {
        assert!(Value::number("1.50").is_some());
        assert!(Value::number("-0").is_some());
        assert!(Value::number("01").is_none());
        assert!(Value::number(" 1").is_none());
        assert!(Value::number("1 // c").is_none());
        assert!(Value::number("\"1\"").is_none());
        assert!(Value::number("").is_none());
    }

    #[test]
    fn floats() {
        assert_eq!(Value::from_f64(1.0).unwrap().to_compact(), "1.0");
        assert_eq!(Value::from_f64(0.1).unwrap().to_compact(), "0.1");
        assert!(Value::from_f64(f64::NAN).is_none());
        for f in [1e21, 1e-7, -2.5e300, 123456789.125, f64::MIN_POSITIVE] {
            let j = Value::from_f64(f).unwrap();
            assert!(Value::number(&j.to_compact()).is_some(), "{j}");
        }
        assert_eq!(
            Value::try_from(f64::INFINITY).unwrap_err().to_string(),
            "inf cannot be written as a JSON number"
        );
        assert_eq!(Value::try_from(2.5).unwrap().to_compact(), "2.5");
    }

    #[test]
    fn lone_surrogate_is_a_value_error_with_a_position() {
        let src = r#"["a", "\ud800"]"#;
        let e = Value::from_tree(&crate::parse(src).unwrap()).unwrap_err();
        assert_eq!(e.kind, ValueErrorKind::LoneSurrogate);
        assert_eq!(u32::from(e.offset), 6);
        assert_eq!(e.line_col(src), (1, 6));
        assert_eq!(&src[e.text_range().unwrap()], "\"\\ud800\"");
        assert_eq!(
            e.to_string(),
            "string holds a lone surrogate escape at byte 6"
        );
        let Error::Value(e) = Value::parse(r#"{"\ud800": 1}"#).unwrap_err() else {
            panic!("a value error")
        };
        assert_eq!(e.kind, ValueErrorKind::LoneSurrogate);
    }

    #[test]
    fn accessors() {
        let v = val(
            r#"{"s": "x", "t": true, "n": null, "i": -7, "u": 18446744073709551615, "f": 1.5, "big": 1e999, "a": [1, 2], "o": {"k": 1}, "s": "y"}"#,
        );
        let g = |k: &str| v.get(k).unwrap();
        let e = v.get("s").unwrap_err();
        assert_eq!(
            (e.key.clone(), e.path.clone(), e.first.index, e.second.index),
            ("s".into(), vec![], Some(0), Some(9))
        );
        assert_eq!(v.get_all("s").count(), 2);
        assert_eq!(g("t").and_then(Value::as_bool), Some(true));
        assert!(g("n").unwrap().is_null());
        assert_eq!(g("i").and_then(Value::as_i64), Some(-7));
        assert_eq!(g("i").and_then(Value::as_u64), None);
        assert_eq!(g("u").and_then(Value::as_u64), Some(u64::MAX));
        assert_eq!(g("u").and_then(Value::as_i64), None);
        assert_eq!(g("f").and_then(Value::as_f64), Some(1.5));
        assert_eq!(g("f").and_then(Value::as_i64), None);
        assert_eq!(g("big").and_then(Value::as_f64), None);
        assert_eq!(g("big").and_then(Value::as_number_str), Some("1e999"));
        assert_eq!(g("a").and_then(Value::as_array).map(<[_]>::len), Some(2));
        assert_eq!(g("a").unwrap().items().len(), 2);
        assert_eq!(g("o").and_then(Value::as_object).map(<[_]>::len), Some(1));
        assert_eq!(g("o").unwrap().pairs().len(), 1);
        assert!(g("a").unwrap().pairs().is_empty());
        assert!(g("o").unwrap().items().is_empty());
        assert_eq!(v.pairs().len(), 10);
        assert_eq!(
            g("a").unwrap().get_index(1).and_then(Value::as_i64),
            Some(2)
        );
        assert!(g("a").unwrap().get_index(2).is_none());
        assert!(g("t").unwrap().get("x").unwrap().is_none());
        assert_eq!(g("t").and_then(Value::as_i64), None);
        let p = v.get_path(&[Seg::key("o"), Seg::key("k")]).unwrap();
        assert_eq!(p.and_then(Value::as_i64), Some(1));
        assert_eq!(v.get_path(&[]).unwrap(), Some(&v));

        assert_eq!(
            v.get_path(&[Seg::Index(0)]).unwrap(),
            Some(&Value::from("x"))
        );
        assert_eq!(v.get_path(&[Seg::Index(10)]).unwrap(), None);
        assert!(matches!(
            v.get_path(&[Seg::Document(0)]),
            Err(KeyError::InvalidPath(_))
        ));
        assert!(matches!(
            v.get_path(&[Seg::Key(crate::Key::Integer(1))]),
            Err(KeyError::Unsupported(_))
        ));

        let Err(KeyError::Ambiguous(e)) = v.get_path(&[Seg::key("s")]) else {
            panic!()
        };
        assert!(e.path.is_empty());
        let nested = Value::parse(r#"{"o": [{"k": 1, "k": 2}]}"#).unwrap();
        let e = nested
            .get_path(&[Seg::key("o"), Seg::Index(0), Seg::key("k")])
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("at $.\"o\"[0] (entry 0 and entry 1)"),
            "{e}"
        );
        assert_eq!(v.depth(), 2);
        assert_eq!(Value::Null.depth(), 0);
    }

    #[test]
    fn duplicate_key_policies() {
        let tree = crate::parse(r#"{"a": 1, "b": 2, "a": 3}"#).unwrap();
        let go = |d| {
            Value::from_tree_with(&tree, &DecodeOptions::default().with_duplicate_keys(d))
                .map(|v| v.to_compact())
        };
        assert_eq!(go(DuplicateKeys::Keep).unwrap(), r#"{"a":1,"b":2,"a":3}"#);
        assert_eq!(go(DuplicateKeys::Last).unwrap(), r#"{"a":3,"b":2}"#);
        assert_eq!(go(DuplicateKeys::First).unwrap(), r#"{"a":1,"b":2}"#);
        let e = go(DuplicateKeys::Error).unwrap_err();
        assert_eq!(e.kind, ValueErrorKind::DuplicateKey);
        assert_eq!(u32::from(e.offset), 17);
    }

    #[test]
    fn from_tree_needs_one_document_from_stream_takes_all() {
        let opts = ParseOptions::default().with_multiple_documents(true);
        let tree = parse_with("1\n[2]\n", &opts).unwrap();
        let e = Value::from_tree(&tree).unwrap_err();
        assert_eq!(e.kind, ValueErrorKind::MultipleDocuments);
        let all = Value::from_stream(&tree).unwrap();
        assert_eq!(
            all,
            vec![Value::from(1i64), Value::Array(vec![Value::from(2i64)])]
        );
        let one = parse_with("7", &opts).unwrap();
        assert_eq!(Value::from_stream(&one).unwrap().len(), 1);
    }

    #[test]
    fn parse_shortcut() {
        assert_eq!(
            Value::parse("[1] // c").unwrap(),
            Value::Array(vec![Value::from(1i64)])
        );
        let Error::Parse(e) = Value::parse("[1,").unwrap_err() else {
            panic!("a parse error")
        };
        assert_eq!(e.kind, crate::ParseErrorKind::Syntax);
        assert_eq!(u32::from(e.offset), 3);
        let opts = ParseOptions::default().with_multiple_documents(true);
        let d = DecodeOptions::default();
        assert_eq!(
            Value::parse_with("1", &opts, &d).unwrap(),
            Value::from(1i64)
        );
        assert!(matches!(
            Value::parse_with("1 2", &opts, &d),
            Err(Error::Value(e)) if e.kind == ValueErrorKind::MultipleDocuments
        ));
        assert!(
            Value::parse_with("[[1]]", &ParseOptions::default().with_max_depth(1), &d).is_err()
        );
    }

    #[test]
    fn recovered_trees_without_a_value_are_refused() {
        let (tree, errors) = crate::parse_recover(r#"{"a": }"#);
        assert_eq!(errors.len(), 1);
        let e = Value::from_tree(&tree).unwrap_err();
        assert_eq!(e.kind, ValueErrorKind::NoValue);
        let (tree, _) = crate::parse_recover("");
        assert_eq!(
            Value::from_tree(&tree).unwrap_err().kind,
            ValueErrorKind::NoValue
        );
    }

    #[test]
    fn layout_options() {
        let v = val(r#"{"a":[1,{}],"b":"x"}"#);
        let two = LayoutOptions::default().with_indent(2);
        assert_eq!(
            v.to_json_string_with(&two).unwrap(),
            "{\n  \"a\": [\n    1,\n    {}\n  ],\n  \"b\": \"x\"\n}"
        );
        assert_eq!(v.to_json_string().unwrap(), v.to_compact());
        assert_eq!(
            v.to_json_string_with(&LayoutOptions::default().with_indent(0))
                .unwrap(),
            "{\n\"a\": [\n1,\n{}\n],\n\"b\": \"x\"\n}"
        );
        let too_wide = LayoutOptions::default().with_indent(17);
        assert!(matches!(
            v.to_json_string_with(&too_wide),
            Err(BuildError::Layout(LayoutError::TooWide(w))) if w.option == "indent" && w.width == 17
        ));
        assert!(too_wide.check().is_err());
        assert!(LayoutOptions::default().with_indent(16).check().is_ok());
    }

    #[test]
    fn build_matches_parse_of_the_text() {
        let v = val(r#"{"a":[1,2.50,{"b":null}]}"#);
        for layout in [
            LayoutOptions::default(),
            LayoutOptions::default()
                .with_indent(4)
                .with_trailing_newline(true),
            LayoutOptions::default()
                .with_indent(1)
                .with_newline(Newline::CrLf),
        ] {
            let tree = v.build_with(&layout).unwrap();
            assert_eq!(tree.emit(), v.to_json_string_with(&layout).unwrap());
            assert_eq!(Value::from_tree(&tree).unwrap(), v);
        }
        assert_eq!(v.build().unwrap().emit(), v.to_compact());
    }

    #[test]
    fn too_deep_values_are_refused() {
        let mut v = Value::Null;
        for _ in 0..=ParseOptions::DEFAULT_MAX_DEPTH {
            v = Value::Array(vec![v]);
        }
        assert!(matches!(
            v.to_json_string(),
            Err(BuildError::TooDeep { max_depth: 128 })
        ));
        assert!(matches!(v.build(), Err(BuildError::TooDeep { .. })));
        let ok = match v {
            Value::Array(mut a) => a.remove(0),
            _ => unreachable!(),
        };
        assert!(ok.build().is_ok());
    }

    #[test]
    fn multi_string_is_one_document_per_line() {
        let docs = [
            Value::from(1i64),
            Value::Array(vec![Value::Null]),
            Value::Object(vec![]),
        ];
        assert_eq!(Value::to_multi_string(&docs).unwrap(), "1\n[null]\n{}\n");
        assert_eq!(Value::to_multi_string(&[]).unwrap(), "");
        let two = LayoutOptions::default().with_indent(2);
        assert_eq!(
            Value::to_multi_string_with(&docs, &two).unwrap(),
            "1\n[\n  null\n]\n{}\n"
        );
        let crlf = LayoutOptions::default().with_newline(Newline::CrLf);
        assert_eq!(
            Value::to_multi_string_with(&docs[..1], &crlf).unwrap(),
            "1\r\n"
        );
        let wide = LayoutOptions::default().with_indent(99);
        assert!(matches!(
            Value::to_multi_string_with(&[], &wide),
            Err(BuildError::Layout(_))
        ));

        let opts = ParseOptions::default().with_multiple_documents(true);
        let text = Value::to_multi_string_with(&docs, &two).unwrap();
        let tree = parse_with(&text, &opts).unwrap();
        assert_eq!(Value::from_stream(&tree).unwrap(), docs);
    }

    #[test]
    fn display_is_compact() {
        assert_eq!(val("[1, {\"a\": 2}]").to_string(), "[1,{\"a\":2}]");
    }
}
