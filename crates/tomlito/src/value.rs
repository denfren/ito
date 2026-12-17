use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use rowan::TextRange;

use crate::ast::{self, AstNode, ScalarKind};
use crate::error::{Error, ParseError, ValueError, ValueErrorKind};
use crate::parser::{ParseOptions, parse_with};
use crate::path::Seg;
use crate::scalar::{self, decode_string};
use crate::syntax::{SyntaxKind, SyntaxTree};

pub use crate::datetime::{Date, Datetime, DatetimeKind, Offset, Time};

macro_rules! spelled_number {
    (
        $(#[$meta:meta])*
        $name:ident($ty:ty), $parse:path, $noun:literal, $from_str_doc:literal
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone)]
        pub struct $name {
            value: $ty,
            spelling: String,
        }

        impl $name {
            #[doc = concat!("A ", $noun, " from its TOML spelling; `None` if that is not one.")]
            pub fn from_spelling(spelling: &str) -> Option<Self> {
                let value = $parse(spelling).ok()?;
                Some(Self {
                    value,
                    spelling: spelling.to_string(),
                })
            }

            pub fn value(&self) -> $ty {
                self.value
            }

            pub fn spelling(&self) -> &str {
                &self.spelling
            }
        }

        impl FromStr for $name {
            type Err = ParseError;

            #[doc = $from_str_doc]
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                $name::from_spelling(s)
                    .ok_or_else(|| ParseError::new(0, format!(concat!("invalid ", $noun, " {:?}"), s)))
            }
        }

        impl From<$ty> for $name {
            fn from(v: $ty) -> Self {
                Self::new(v)
            }
        }
    };
}

spelled_number! {

    Integer(i64), scalar::parse_integer, "integer",
    "Reads a TOML integer (`0xFF`, `1_000`, `-7`), keeping the spelling."
}

impl Integer {
    pub fn new(value: i64) -> Self {
        Self {
            value,
            spelling: value.to_string(),
        }
    }
}

impl PartialEq for Integer {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

spelled_number! {

    Float(f64), scalar::parse_float, "float",
    "Reads a TOML float (`1e3`, `+inf`, `6.626_070`), keeping the spelling."
}

impl Float {
    pub fn new(value: f64) -> Self {
        let spelling = if value.is_nan() {
            "nan".to_string()
        } else if value.is_infinite() {
            if value < 0.0 { "-inf" } else { "inf" }.to_string()
        } else {
            let s = format!("{value:?}");

            s
        };
        Self { value, spelling }
    }
}

impl PartialEq for Float {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value || (self.value.is_nan() && other.value.is_nan())
    }
}

#[derive(Clone, Default)]
pub struct Table {
    entries: Vec<(String, Value)>,

    index: HashMap<String, usize>,
}

impl Table {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        let i = *self.index.get(key)?;
        Some(&mut self.entries[i].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        let key = key.into();
        match self.index.get(&key) {
            Some(&i) => Some(std::mem::replace(&mut self.entries[i].1, value)),
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
                None
            }
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let i = self.index.remove(key)?;
        let (_, value) = self.entries.remove(i);
        for (k, _) in &self.entries[i..] {
            if let Some(j) = self.index.get_mut(k.as_str()) {
                *j -= 1;
            }
        }
        Some(value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn nth(&self, index: usize) -> Option<(&str, &Value)> {
        self.entries.get(index).map(|(k, v)| (k.as_str(), v))
    }

    pub fn nth_mut(&mut self, index: usize) -> Option<(&str, &mut Value)> {
        self.entries.get_mut(index).map(|(k, v)| (k.as_str(), v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }
}

impl fmt::Debug for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl PartialEq for Table {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl FromIterator<(String, Value)> for Table {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(iter: I) -> Self {
        let mut t = Table::new();
        for (k, v) in iter {
            t.insert(k, v);
        }
        t
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),

    Integer(Integer),

    Float(Float),

    Bool(bool),

    Datetime(Datetime),

    Array(Vec<Value>),

    Table(Table),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DuplicateKeys {
    #[default]
    Error,

    Last,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct DecodeOptions {
    pub duplicate_keys: DuplicateKeys,
}

impl DecodeOptions {
    pub fn with_duplicate_keys(mut self, duplicate_keys: DuplicateKeys) -> Self {
        self.duplicate_keys = duplicate_keys;
        self
    }
}

impl Value {
    pub(crate) fn nests_deeper_than(&self, max_depth: usize) -> bool {
        itocore::exceeds_depth(self, max_depth, |v| match v {
            Value::Array(a) => Some(a.iter().collect::<Vec<_>>()),
            Value::Table(t) => Some(t.iter().map(|(_, v)| v).collect()),
            _ => None,
        })
    }

    pub fn from_tree(tree: &SyntaxTree) -> Result<Value, ValueError> {
        Self::from_tree_with(tree, &DecodeOptions::default())
    }

    pub fn from_tree_with(tree: &SyntaxTree, options: &DecodeOptions) -> Result<Value, ValueError> {
        if tree.is_too_large() {
            return Err(ValueError::new(
                ValueErrorKind::TooLarge,
                TextRange::default(),
                "the source is larger than 4 GiB, which a syntax tree cannot hold",
            ));
        }
        if let Some(t) = tree
            .root()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == SyntaxKind::ERROR)
        {
            return Err(ValueError::new(
                ValueErrorKind::Recovered,
                t.text_range(),
                "the tree holds text that did not parse",
            ));
        }
        let lenient = options.duplicate_keys == DuplicateKeys::Last;
        let mut root = TNode::new(Kind::Header);
        let doc = ast::root(tree);
        for e in doc.syntax().children() {
            if let Some(entry) = ast::Entry::cast(e.clone()) {
                add_entry(&mut root, &entry, lenient)?;
            } else if let Some(table) = ast::Table::cast(e) {
                let Some(key) = table.key() else { continue };
                let ctx = header_ctx(
                    &mut root,
                    &key_path(&key),
                    table.is_array_of_tables(),
                    key.text_range(),
                    lenient,
                )?;
                for entry in table.entries() {
                    add_entry(ctx, &entry, lenient)?;
                }
            }
        }
        Ok(root.into_value())
    }

    pub fn from_node(node: &ast::Node) -> Result<Value, ValueError> {
        Self::from_node_with(node, &DecodeOptions::default())
    }

    pub fn from_node_with(node: &ast::Node, options: &DecodeOptions) -> Result<Value, ValueError> {
        convert(node, options.duplicate_keys == DuplicateKeys::Last)
    }

    pub fn parse(text: &str) -> Result<Value, Error> {
        Self::parse_with(text, &ParseOptions::default(), &DecodeOptions::default())
    }

    pub fn parse_with(
        text: &str,
        parse_options: &ParseOptions,
        decode_options: &DecodeOptions,
    ) -> Result<Value, Error> {
        let tree = parse_with(text, parse_options)?;
        Ok(Value::from_tree_with(&tree, decode_options)?)
    }

    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Self::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&Table> {
        self.as_table()
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(i) => Some(i.value()),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Integer(i) => u64::try_from(i.value()).ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(f.value()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_datetime(&self) -> Option<&Datetime> {
        match self {
            Self::Datetime(d) => Some(d),
            _ => None,
        }
    }

    pub fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, Self::Integer(_))
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Self::Float(_))
    }

    pub fn is_bool(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    pub fn is_datetime(&self) -> bool {
        matches!(self, Self::Datetime(_))
    }

    pub fn is_array(&self) -> bool {
        matches!(self, Self::Array(_))
    }

    pub fn is_table(&self) -> bool {
        matches!(self, Self::Table(_))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_table()?.get(key)
    }

    pub fn nth(&self, index: usize) -> Option<(&str, &Value)> {
        self.as_table()?.nth(index)
    }

    pub fn pairs(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.as_table().into_iter().flat_map(Table::iter)
    }

    pub fn get_index(&self, index: usize) -> Option<&Value> {
        self.as_array()?.get(index)
    }

    pub fn get_path(&self, path: &[Seg<'_>]) -> Option<&Value> {
        let mut cur = self;
        for seg in path {
            cur = match (seg, cur) {
                (Seg::Key(k), _) => cur.get(k.as_str()?)?,
                (Seg::Index(i), Value::Table(t)) => t.nth(*i)?.1,
                (Seg::Index(i), _) => cur.get_index(*i)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        match self {
            Self::Table(t) => t.get_mut(key),
            _ => None,
        }
    }

    pub fn get_index_mut(&mut self, index: usize) -> Option<&mut Value> {
        match self {
            Self::Array(a) => a.get_mut(index),
            _ => None,
        }
    }

    pub fn get_path_mut(&mut self, path: &[Seg<'_>]) -> Option<&mut Value> {
        let mut cur = self;
        for seg in path {
            cur = match (seg, cur) {
                (Seg::Key(k), cur) => cur.get_mut(k.as_str()?)?,
                (Seg::Index(i), Value::Table(t)) => t.nth_mut(*i)?.1,
                (Seg::Index(i), cur) => cur.get_index_mut(*i)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Self::String(_) => "a string",
            Self::Integer(_) => "an integer",
            Self::Float(_) => "a float",
            Self::Bool(_) => "a boolean",
            Self::Datetime(_) => "a date-time",
            Self::Array(_) => "an array",
            Self::Table(_) => "a table",
        }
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

impl From<i64> for Value {
    fn from(i: i64) -> Self {
        Value::Integer(Integer::new(i))
    }
}

impl From<i32> for Value {
    fn from(i: i32) -> Self {
        Value::Integer(Integer::new(i.into()))
    }
}

impl From<u32> for Value {
    fn from(i: u32) -> Self {
        Value::Integer(Integer::new(i.into()))
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Self {
        Value::Float(Float::new(f))
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<Datetime> for Value {
    fn from(d: Datetime) -> Self {
        Value::Datetime(d)
    }
}

impl From<Table> for Value {
    fn from(t: Table) -> Self {
        Value::Table(t)
    }
}

impl From<Vec<Value>> for Value {
    fn from(a: Vec<Value>) -> Self {
        Value::Array(a)
    }
}

impl<'a> From<&'a Value> for itocore::Fragment<'a, Value> {
    fn from(v: &'a Value) -> Self {
        itocore::Fragment::Value(v)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_inline_string())
    }
}

pub fn key_path(key: &ast::Key) -> Vec<String> {
    scalar::key_path(key)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Header,

    Implicit,

    Dotted,
}

enum Slot {
    Table(TNode),

    Aot(Vec<TNode>),

    Val(Value),
}

struct TNode {
    kind: Kind,
    entries: Vec<(String, Slot)>,

    spans: Vec<TextRange>,
    index: HashMap<String, usize>,
}

impl TNode {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            entries: Vec::new(),
            spans: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }

    fn push(&mut self, key: String, slot: Slot, span: TextRange) -> usize {
        self.index.insert(key.clone(), self.entries.len());
        self.entries.push((key, slot));
        self.spans.push(span);
        self.entries.len() - 1
    }

    fn into_value(self) -> Value {
        Value::Table(
            self.entries
                .into_iter()
                .map(|(k, s)| {
                    let v = match s {
                        Slot::Table(t) => t.into_value(),
                        Slot::Aot(v) => {
                            Value::Array(v.into_iter().map(TNode::into_value).collect())
                        }
                        Slot::Val(v) => v,
                    };
                    (k, v)
                })
                .collect(),
        )
    }
}

fn clash<T>(
    kind: ValueErrorKind,
    span: TextRange,
    first: TextRange,
    msg: String,
) -> Result<T, ValueError> {
    Err(ValueError::new(kind, span, msg).with_first(Some(first)))
}

fn header_ctx<'a>(
    root: &'a mut TNode,
    keys: &[String],
    aot: bool,
    span: TextRange,
    lenient: bool,
) -> Result<&'a mut TNode, ValueError> {
    let mut cur = root;
    for (i, k) in keys.iter().enumerate() {
        let last = i + 1 == keys.len();
        let fresh = || match (last, aot) {
            (true, true) => Slot::Aot(vec![TNode::new(Kind::Header)]),
            (true, false) => Slot::Table(TNode::new(Kind::Header)),
            (false, _) => Slot::Table(TNode::new(Kind::Implicit)),
        };
        let idx = match cur.position(k) {
            Some(idx) => {
                let first = cur.spans[idx];
                if last {
                    match (&mut cur.entries[idx].1, aot) {
                        (Slot::Table(t), false) if t.kind == Kind::Implicit => {
                            t.kind = Kind::Header
                        }
                        (Slot::Aot(v), true) => v.push(TNode::new(Kind::Header)),
                        (slot, _) if lenient => {
                            *slot = fresh();
                            cur.spans[idx] = span;
                        }
                        (Slot::Val(_), _) => {
                            return clash(
                                ValueErrorKind::NotATable,
                                span,
                                first,
                                format!("`{k}` is a value, not a table"),
                            );
                        }
                        _ => {
                            return clash(
                                ValueErrorKind::Redefined,
                                span,
                                first,
                                format!("table `{k}` is defined twice"),
                            );
                        }
                    }
                } else if lenient && matches!(cur.entries[idx].1, Slot::Val(_)) {
                    cur.entries[idx].1 = fresh();
                    cur.spans[idx] = span;
                }
                idx
            }
            None => cur.push(k.clone(), fresh(), span),
        };
        let first = cur.spans[idx];
        cur = match &mut cur.entries[idx].1 {
            Slot::Table(t) => t,
            Slot::Aot(v) => v.last_mut().expect("an array of tables is never empty"),
            Slot::Val(_) => {
                return clash(
                    ValueErrorKind::NotATable,
                    span,
                    first,
                    format!("`{k}` is a value, not a table"),
                );
            }
        };
    }
    Ok(cur)
}

fn add_entry(ctx: &mut TNode, entry: &ast::Entry, lenient: bool) -> Result<(), ValueError> {
    let (Some(key), Some(value)) = (entry.key(), entry.value()) else {
        return Ok(());
    };
    let v = convert(&value, lenient)?;
    insert_entry(ctx, &key_path(&key), v, key.text_range(), lenient)
}

fn insert_entry(
    ctx: &mut TNode,
    keys: &[String],
    v: Value,
    span: TextRange,
    lenient: bool,
) -> Result<(), ValueError> {
    let (last, init) = keys.split_last().expect("a key has at least one part");
    let mut cur = ctx;
    for k in init {
        let idx = match cur.position(k) {
            Some(i) => i,
            None => cur.push(k.clone(), Slot::Table(TNode::new(Kind::Dotted)), span),
        };
        if lenient && !matches!(&cur.entries[idx].1, Slot::Table(t) if t.kind == Kind::Dotted) {
            cur.entries[idx].1 = Slot::Table(TNode::new(Kind::Dotted));
            cur.spans[idx] = span;
        }
        let first = cur.spans[idx];
        cur = match &mut cur.entries[idx].1 {
            Slot::Table(t) if t.kind == Kind::Dotted => t,
            Slot::Table(_) | Slot::Aot(_) => {
                return clash(
                    ValueErrorKind::Redefined,
                    span,
                    first,
                    format!(
                        "table `{k}` is already defined and cannot be extended with dotted keys"
                    ),
                );
            }
            Slot::Val(_) => {
                return clash(
                    ValueErrorKind::NotATable,
                    span,
                    first,
                    format!("`{k}` is a value, not a table"),
                );
            }
        };
    }
    match cur.position(last) {
        Some(i) if lenient => {
            cur.entries[i].1 = Slot::Val(v);
            cur.spans[i] = span;
        }
        Some(i) => {
            return clash(
                ValueErrorKind::DuplicateKey,
                span,
                cur.spans[i],
                format!("duplicate key `{last}`"),
            );
        }
        None => {
            cur.push(last.clone(), Slot::Val(v), span);
        }
    }
    Ok(())
}

fn convert(v: &ast::Node, lenient: bool) -> Result<Value, ValueError> {
    let span = v.text_range();
    let bad = |m: String| ValueError::new(ValueErrorKind::InvalidScalar, span, m);
    Ok(match v {
        ast::Node::Scalar(s) => {
            let t = s.token();
            let text = t.text();
            match s.kind() {
                ScalarKind::String => {
                    Value::String(decode_string(t.kind(), text).map_err(|(_, m)| bad(m))?)
                }
                ScalarKind::Integer => Value::Integer(
                    Integer::from_spelling(text)
                        .ok_or_else(|| bad(format!("invalid integer {text:?}")))?,
                ),
                ScalarKind::Float => Value::Float(
                    Float::from_spelling(text)
                        .ok_or_else(|| bad(format!("invalid float {text:?}")))?,
                ),
                ScalarKind::Bool => Value::Bool(text == "true"),
                ScalarKind::Datetime => Value::Datetime(
                    crate::datetime::parse_datetime(text)
                        .map_err(|m| bad(format!("{m} in {text:?}")))?,
                ),
            }
        }
        ast::Node::Array(a) => Value::Array(
            a.elements()
                .map(|e| convert(&e, lenient))
                .collect::<Result<_, _>>()?,
        ),
        ast::Node::InlineTable(t) => {
            let mut node = TNode::new(Kind::Header);
            for e in t.entries() {
                add_entry(&mut node, &e, lenient)?;
            }
            node.into_value()
        }
    })
}
