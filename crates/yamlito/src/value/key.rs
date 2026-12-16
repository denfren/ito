use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};

use rowan::TextRange;

use crate::ast::{Mapping, Node};
use crate::value::Value;
use crate::value::decode::{Context, ValueError, from_node, tree_key_options};

#[derive(Debug, Clone, Copy)]
pub struct KeyEq<'a>(pub &'a Value);

impl PartialEq for KeyEq<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.key_eq(other.0)
    }
}

impl Eq for KeyEq<'_> {}

impl Hash for KeyEq<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_into(self.0, state);
    }
}

fn hash_into<H: Hasher>(value: &Value, state: &mut H) {
    match value {
        Value::Null => state.write_u8(0),
        Value::Bool(b) => {
            state.write_u8(1);
            state.write_u8(u8::from(*b));
        }
        Value::Integer(n) => {
            state.write_u8(2);
            state.write_i64(*n);
        }
        Value::Float(f) => {
            state.write_u8(3);
            state.write_u64(f.to_bits());
        }
        Value::String(s) => {
            state.write_u8(4);
            s.hash(state);
        }
        Value::Array(items) => {
            state.write_u8(5);
            state.write_usize(items.len());
            for item in items {
                hash_into(item, state);
            }
        }
        Value::Object(pairs) => {
            state.write_u8(6);
            state.write_usize(pairs.len());

            let sum = pairs
                .iter()
                .fold(0u64, |sum, (k, v)| sum.wrapping_add(pair_hash(k, v)));
            state.write_u64(sum);
        }

        Value::Anchored(_, inner) => hash_into(inner, state),
        Value::Tagged(tag, inner) => {
            state.write_u8(8);
            tag.hash(state);
            hash_into(inner, state);
        }
        Value::Alias(name) => {
            state.write_u8(7);
            name.hash(state);
        }
    }
}

fn pair_hash(key: &Value, value: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    hash_into(key, &mut hasher);
    hash_into(value, &mut hasher);
    hasher.finish()
}

pub type AmbiguousKey = itocore::AmbiguousKey<Value>;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum PathError {
    #[error(transparent)]
    AmbiguousKey(Box<AmbiguousKey>),

    #[error(transparent)]
    KeyTypeMismatch(#[from] itocore::KeyTypeMismatch),

    #[error(transparent)]
    InvalidInput(#[from] itocore::InvalidInput),
}

impl From<AmbiguousKey> for PathError {
    fn from(e: AmbiguousKey) -> Self {
        PathError::AmbiguousKey(Box::new(e))
    }
}

itocore::delegate_classify!(PathError {
    AmbiguousKey, KeyTypeMismatch, InvalidInput;
});

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum LookupError {
    Ambiguous(Box<AmbiguousKey>),

    Undecodable(ValueError),
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LookupError::Ambiguous(e) => write!(f, "{e}"),
            LookupError::Undecodable(e) => write!(f, "a key of the mapping cannot be read: {e}"),
        }
    }
}

impl std::error::Error for LookupError {}

#[allow(clippy::type_complexity)]
pub fn get_entry(
    mapping: &dyn Mapping,
    key: &Value,
) -> Result<Option<(Option<Node>, Option<Node>)>, LookupError> {
    let mut ctx = Context::new(&tree_key_options());
    let mut found: Option<(usize, TextRange, (Option<Node>, Option<Node>))> = None;
    for (i, ((k, v), entry)) in mapping.pairs().zip(mapping.entry_ranges()).enumerate() {
        let decoded = match &k {
            Some(k) => from_node(k, &mut ctx).map_err(LookupError::Undecodable)?,
            None => Value::Null,
        };
        if !decoded.key_eq(key) {
            continue;
        }
        let at = k.as_ref().map_or(entry, |k| k.syntax().text_range());
        if let Some((first_index, first, _)) = found {
            return Err(LookupError::Ambiguous(Box::new(AmbiguousKey::with_key(
                Vec::new(),
                decoded,
                itocore::Occurrence::new(first_index, first),
                itocore::Occurrence::new(i, at),
            ))));
        }
        found = Some((i, at, (k, v)));
    }
    Ok(found.map(|(_, _, pair)| pair))
}

pub fn entry_keys(mapping: &dyn Mapping) -> Vec<Result<Value, ValueError>> {
    let mut ctx = Context::new(&tree_key_options());
    mapping
        .pairs()
        .map(|(k, _)| match k {
            Some(k) => from_node(&k, &mut ctx),
            None => Ok(Value::Null),
        })
        .collect()
}

pub fn compare_values(a: &Value, b: &Value) -> Ordering {
    fn rank(value: &Value) -> u8 {
        match value {
            Value::Null => 0,
            Value::Bool(_) => 1,
            Value::Integer(_) | Value::Float(_) => 2,
            Value::String(_) => 3,
            Value::Array(_) => 4,
            Value::Object(_) => 5,
            Value::Alias(_) => 6,

            Value::Tagged(..) | Value::Anchored(..) => 7,
        }
    }
    fn floats(x: f64, y: f64) -> Ordering {
        match (x.is_nan(), y.is_nan()) {
            (false, false) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
            (x_nan, y_nan) => x_nan.cmp(&y_nan),
        }
        .then_with(|| x.total_cmp(&y))
    }

    fn int_float(i: i64, f: f64) -> Ordering {
        if f.is_nan() {
            return Ordering::Less;
        }
        match (i as f64).partial_cmp(&f).unwrap_or(Ordering::Equal) {
            Ordering::Equal => i128::from(i).cmp(&(f as i128)),
            other => other,
        }
    }
    let (bare_a, bare_b) = (a.without_tag(), b.without_tag());
    let by_value = match (bare_a, bare_b) {
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Integer(x), Value::Integer(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => floats(*x, *y),
        (Value::Integer(x), Value::Float(y)) => int_float(*x, *y).then(Ordering::Less),
        (Value::Float(x), Value::Integer(y)) => int_float(*y, *x).reverse().then(Ordering::Greater),
        (Value::String(x), Value::String(y)) => x.as_bytes().cmp(y.as_bytes()),
        (Value::Alias(x), Value::Alias(y)) => x.as_bytes().cmp(y.as_bytes()),
        (Value::Array(x), Value::Array(y)) => x
            .iter()
            .zip(y)
            .map(|(x, y)| compare_values(x, y))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| x.len().cmp(&y.len())),
        (Value::Object(x), Value::Object(y)) => x
            .iter()
            .zip(y)
            .map(|((xk, xv), (yk, yv))| compare_values(xk, yk).then_with(|| compare_values(xv, yv)))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| x.len().cmp(&y.len())),
        (x, y) => rank(x).cmp(&rank(y)),
    };
    by_value.then_with(|| a.tag().cmp(&b.tag()))
}

pub(crate) fn describe(key: &Value) -> String {
    match key {
        Value::String(s) => format!("{s:?}"),
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::Array(_)
        | Value::Object(_)
        | Value::Tagged(..)
        | Value::Anchored(..)
        | Value::Alias(_) => key.to_string(),
    }
}

impl Value {
    pub fn key_eq(&self, other: &Value) -> bool {
        match (self.without_anchor(), other.without_anchor()) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Integer(a), Value::Integer(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.key_eq(y))
            }
            (Value::Object(a), Value::Object(b)) => maps_key_eq(a, b),
            (Value::Alias(a), Value::Alias(b)) => a == b,
            (Value::Tagged(s, a), Value::Tagged(t, b)) => s == t && a.key_eq(b),

            (Value::Anchored(_, a), b) => a.key_eq(b),
            (a, Value::Anchored(_, b)) => a.key_eq(b),
            (
                Value::Null
                | Value::Bool(_)
                | Value::Integer(_)
                | Value::Float(_)
                | Value::String(_)
                | Value::Array(_)
                | Value::Object(_)
                | Value::Tagged(..)
                | Value::Alias(_),
                _,
            ) => false,
        }
    }

    pub fn key_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        hash_into(self, &mut hasher);
        hasher.finish()
    }

    pub fn get<'k>(&self, key: impl Into<crate::Key<'k>>) -> Result<Option<&Value>, PathError> {
        let key = key.into();
        let pairs = self.pairs();
        let mut found = pairs
            .iter()
            .enumerate()
            .filter(|(_, (k, _))| crate::keymatch::key_matches(k, key));
        let Some((first, (_, value))) = found.next() else {
            return match crate::keymatch::value_mismatch(pairs.iter().map(|(k, _)| k), key) {
                Some((there, index)) => Err(PathError::KeyTypeMismatch(
                    itocore::KeyTypeMismatch::new(Vec::new(), key, there).at_index(index),
                )),
                None => Ok(None),
            };
        };
        match found.next() {
            None => Ok(Some(value)),
            Some((second, _)) => Err(PathError::from(AmbiguousKey::with_key(
                Vec::new(),
                pairs[first].0.clone(),
                itocore::Occurrence::index(first),
                itocore::Occurrence::index(second),
            ))),
        }
    }

    pub fn get_key(&self, key: &Value) -> Result<Option<&Value>, PathError> {
        let mut found = self.get_all(key);
        let Some((first, value)) = found.next() else {
            return Ok(None);
        };
        match found.next() {
            None => Ok(Some(value)),
            Some((second, _)) => Err(PathError::from(AmbiguousKey::with_key(
                Vec::new(),
                self.pairs()[first].0.clone(),
                itocore::Occurrence::index(first),
                itocore::Occurrence::index(second),
            ))),
        }
    }

    pub fn get_all<'a, 'k>(
        &'a self,
        key: &'k Value,
    ) -> impl Iterator<Item = (usize, &'a Value)> + use<'a, 'k> {
        self.pairs()
            .iter()
            .enumerate()
            .filter(move |(_, (k, _))| k.key_eq(key))
            .map(|(i, (_, v))| (i, v))
    }

    pub fn pairs(&self) -> &[(Value, Value)] {
        match self {
            Value::Object(pairs) => pairs,
            Value::Anchored(_, value) => value.pairs(),
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Tagged(..)
            | Value::Alias(_) => &[],
        }
    }

    pub fn nth(&self, index: usize) -> Option<(&Value, &Value)> {
        self.pairs().get(index).map(|(k, v)| (k, v))
    }

    pub fn items(&self) -> &[Value] {
        match self {
            Value::Array(items) => items,
            Value::Anchored(_, value) => value.items(),
            Value::Null
            | Value::Bool(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::String(_)
            | Value::Object(_)
            | Value::Tagged(..)
            | Value::Alias(_) => &[],
        }
    }

    pub fn duplicate_key(&self) -> Option<(usize, usize)> {
        first_duplicate(self.pairs().iter().map(|(k, _)| k))
    }
}

pub(crate) fn first_duplicate<'a>(keys: impl Iterator<Item = &'a Value>) -> Option<(usize, usize)> {
    let mut seen: HashMap<KeyEq<'a>, usize> = HashMap::new();
    for (index, key) in keys.enumerate() {
        if let Some(first) = seen.insert(KeyEq(key), index) {
            return Some((first, index));
        }
    }
    None
}

fn maps_key_eq(a: &[(Value, Value)], b: &[(Value, Value)]) -> bool {
    if a.len() != b.len() {
        return false;
    }

    let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, (k, v)) in b.iter().enumerate() {
        buckets.entry(pair_hash(k, v)).or_default().push(i);
    }
    a.iter().all(|(k, v)| {
        let Some(bucket) = buckets.get_mut(&pair_hash(k, v)) else {
            return false;
        };
        let found = bucket
            .iter()
            .position(|&i| b[i].0.key_eq(k) && b[i].1.key_eq(v));
        match found {
            Some(at) => {
                bucket.swap_remove(at);
                true
            }
            None => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(src: &str) -> Value {
        Value::from_tree(&crate::parse(src).expect("parse")).expect("decode")
    }

    fn key_of(src: &str) -> Value {
        value(src).pairs()[0].0.clone()
    }

    #[test]
    fn equality_is_by_resolved_value() {
        assert!(key_of("1: x\n").key_eq(&key_of("0x1: x\n")));
        assert!(key_of("1: x\n").key_eq(&key_of("0o1: x\n")));
        assert!(!key_of("1: x\n").key_eq(&key_of("'1': x\n")));
        assert!(!key_of("1: x\n").key_eq(&key_of("1.0: x\n")));
        assert!(key_of("~: x\n").key_eq(&key_of("null: x\n")));
        assert!(key_of("true: x\n").key_eq(&key_of("True: x\n")));
        assert!(!key_of("true: x\n").key_eq(&key_of("'true': x\n")));
    }

    #[test]
    fn floats_compare_by_bits() {
        let nan = Value::Float(f64::NAN);
        assert!(nan.key_eq(&nan.clone()));
        assert_ne!(nan, nan.clone(), "the derived PartialEq follows f64");
        assert!(!Value::Float(0.0).key_eq(&Value::Float(-0.0)));
        assert_eq!(Value::Float(0.0), Value::Float(-0.0));
        assert!(key_of(".nan: x\n").key_eq(&key_of(".NaN: x\n")));
    }

    #[test]
    fn collections_compare_structurally_and_mappings_ignore_order() {
        assert!(key_of("? [a, 1]\n: x\n").key_eq(&key_of("? [a, 0x1]\n: x\n")));
        assert!(!key_of("? [a, b]\n: x\n").key_eq(&key_of("? [b, a]\n: x\n")));
        let (ab, ba) = (
            key_of("? {a: 1, b: 2}\n: x\n"),
            key_of("? {b: 2, a: 1}\n: x\n"),
        );
        assert_ne!(ab, ba, "the derived PartialEq sees the order");
        assert!(ab.key_eq(&ba));
        assert_eq!(ab.key_hash(), ba.key_hash());
        assert!(!ab.key_eq(&key_of("? {a: 1, b: 3}\n: x\n")));
        assert!(!ab.key_eq(&key_of("? {a: 1}\n: x\n")));

        let twice = Value::Object(vec![
            ("a".into(), Value::Integer(1)),
            ("a".into(), Value::Integer(1)),
        ]);
        assert!(!twice.key_eq(&ab));
        assert!(twice.key_eq(&twice.clone()));
    }

    #[test]
    fn an_anchor_is_not_part_of_a_key_and_an_alias_compares_by_name() {
        let options = crate::DecodeOptions {
            expand_aliases: false,
            ..crate::DecodeOptions::default()
        };
        let tree = crate::parse(
            "&a k: 1\nk: 2\n? &s [x, &i z]\n: 3\n? [x, z]\n: 4\n? *a\n: 5\n? *a\n: 6\n? *s\n: 7\n",
        )
        .unwrap();
        let map = Value::from_tree_with(&tree, &options).unwrap();
        let keys: Vec<&Value> = map.pairs().iter().map(|(k, _)| k).collect();

        assert!(keys[0].key_eq(keys[1]));
        assert_eq!(keys[0].key_hash(), keys[1].key_hash());
        assert_ne!(keys[0], keys[1], "the derived PartialEq sees the anchor");
        assert!(keys[2].key_eq(keys[3]));
        assert_eq!(keys[2].key_hash(), keys[3].key_hash());

        assert!(keys[4].key_eq(keys[5]));
        assert_eq!(keys[4].key_hash(), keys[5].key_hash());
        assert!(!keys[4].key_eq(keys[0]));
        assert!(!keys[4].key_eq(&"a".into()));
        assert!(!keys[4].key_eq(keys[6]));

        assert_eq!(map.duplicate_key(), Some((0, 1)));
        let Err(PathError::AmbiguousKey(err)) = map.get("k") else {
            panic!("ambiguous")
        };
        assert_eq!((err.first.index, err.second.index), (Some(0), Some(1)));
        assert_eq!(
            err.to_string(),
            "key &a k occurs more than once at $ (entry 0 and entry 1); address one by position"
        );
        assert_eq!(
            map.get_all(&Value::Alias("a".into()))
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            [4, 5]
        );
        assert_eq!(
            map.get_key(&Value::Alias("s".into())),
            Ok(Some(&Value::Integer(7)))
        );
        assert_eq!(describe(keys[6]), "*s");
        assert_eq!(describe(keys[2]), "&s [x, &i z]");
    }

    #[test]
    fn hash_agrees_with_equality() {
        let keys = [
            "1: x\n",
            "0x1: x\n",
            "'1': x\n",
            "1.0: x\n",
            "~: x\n",
            "'': x\n",
            "true: x\n",
            "? [1]\n: x\n",
            "? {1: 1}\n: x\n",
            "? {a: [1, {b: c, d: e}]}\n: x\n",
            "? {a: [1, {d: e, b: c}]}\n: x\n",
        ]
        .map(key_of);
        for a in &keys {
            for b in &keys {
                if a.key_eq(b) {
                    assert_eq!(a.key_hash(), b.key_hash(), "{a:?} {b:?}");
                }
                assert_eq!(KeyEq(a) == KeyEq(b), a.key_eq(b));
            }
        }

        assert_ne!(Value::Integer(1).key_hash(), Value::Float(1.0).key_hash());
        assert_ne!(
            Value::Integer(1).key_hash(),
            Value::String("1".into()).key_hash()
        );
    }

    #[test]
    fn get_finds_a_key_of_any_type() {
        let map = value("a: 1\n1: 2\n~: 3\n? [x, y]\n: 4\n1.5: 5\n");
        assert_eq!(map.get("a"), Ok(Some(&Value::Integer(1))));
        assert_eq!(
            map.get_key(&Value::Integer(1)),
            Ok(Some(&Value::Integer(2)))
        );
        assert_eq!(map.get_key(&Value::Null), Ok(Some(&Value::Integer(3))));
        assert_eq!(
            map.get_key(&Value::Array(vec!["x".into(), "y".into()])),
            Ok(Some(&Value::Integer(4)))
        );
        assert_eq!(
            map.get_key(&Value::Float(1.5)),
            Ok(Some(&Value::Integer(5)))
        );

        assert!(matches!(map.get("1"), Err(PathError::KeyTypeMismatch(_))));
        assert_eq!(
            map.get(crate::Key::Integer(1)),
            Ok(Some(&Value::Integer(2)))
        );
        assert_eq!(map.get("missing"), Ok(None));
        assert_eq!(Value::Integer(1).get("a"), Ok(None));
    }

    #[test]
    fn get_refuses_an_ambiguous_key_and_positions_read_it() {
        let map = value("a: 1\nb: 2\n0x1: x\na: 3\n1: y\n");
        let err = map.get("a").unwrap_err();
        assert_eq!(
            err,
            PathError::from(AmbiguousKey::with_key(
                vec![],
                "a".into(),
                itocore::Occurrence::index(0),
                itocore::Occurrence::index(3),
            ))
        );
        assert_eq!(
            err.to_string(),
            "key a occurs more than once at $ (entry 0 and entry 3); address one by position"
        );
        let err = map.get_key(&Value::Integer(1)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "key 1 occurs more than once at $ (entry 2 and entry 4); address one by position"
        );

        assert_eq!(map.get("b"), Ok(Some(&Value::Integer(2))));

        assert_eq!(
            map.get_all(&"a".into()).collect::<Vec<_>>(),
            vec![(0, &Value::Integer(1)), (3, &Value::Integer(3))]
        );
        assert_eq!(map.nth(3), Some((&"a".into(), &Value::Integer(3))));
        assert_eq!(map.pairs().len(), 5);
        assert_eq!(map.duplicate_key(), Some((0, 3)));
        assert_eq!(value("a: 1\nb: 2\n").duplicate_key(), None);
    }

    #[test]
    fn duplicate_detection_is_linear() {
        let pairs: Vec<(Value, Value)> = (0..200_000)
            .map(|i| (Value::Integer(i), Value::Null))
            .collect();
        let mut map = Value::Object(pairs);
        let start = std::time::Instant::now();
        assert_eq!(map.duplicate_key(), None);
        if let Value::Object(pairs) = &mut map {
            pairs.push((Value::Integer(7), Value::Null));
        }
        assert_eq!(map.duplicate_key(), Some((7, 200_000)));
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_tag_is_part_of_a_key() {
        let tagged = |tag: &str, value: Value| Value::Tagged(tag.into(), Box::new(value));
        let a = tagged("!t", "a".into());
        assert!(a.key_eq(&tagged("!t", "a".into())));
        assert!(!a.key_eq(&tagged("!u", "a".into())));
        assert!(!a.key_eq(&tagged("!t", "b".into())));
        assert!(!a.key_eq(&"a".into()));
        assert!(!Value::from("a").key_eq(&a));
        assert_eq!(a.key_hash(), tagged("!t", "a".into()).key_hash());

        assert!(key_of("!t a: 1\n").key_eq(&a));
        assert!(key_of("!<!t> a: 1\n").key_eq(&a));
        assert!(key_of("%TAG !e! !\n---\n!e!t a: 1\n").key_eq(&a));
        assert!(!key_of("%TAG ! tag:x,2000:\n---\n!t a: 1\n").key_eq(&a));

        assert!(key_of("!!str 1: x\n").key_eq(&"1".into()));
        assert!(key_of("!!int '1': x\n").key_eq(&Value::Integer(1)));

        let ab = tagged("!t", value("{a: 1, b: .nan}\n"));
        let ba = tagged("!t", value("{b: .nan, a: 1}\n"));
        assert!(ab.key_eq(&ba));
        assert_eq!(ab.key_hash(), ba.key_hash());
        let anchored = Value::Anchored("x".into(), Box::new(a.clone()));
        assert!(anchored.key_eq(&a));
        assert!(a.key_eq(&anchored));
        assert_eq!(anchored.key_hash(), a.key_hash());

        let map = value("!t a: 1\na: 2\n!u a: 3\n!t a: 4\n");
        assert_eq!(map.duplicate_key(), Some((0, 3)));
        assert_eq!(map.get("a"), Ok(Some(&Value::Integer(2))));
        let err = map.get_key(&a).unwrap_err();
        assert_eq!(
            err.to_string(),
            "key !t a occurs more than once at $ (entry 0 and entry 3); address one by position"
        );
    }
}
