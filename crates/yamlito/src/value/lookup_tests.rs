use crate::ast::Mapping;
use crate::quoting::ScalarText;
use crate::value::{LookupError as KeyError, ValueError, entry_keys, get_entry};

trait ValueKeys {
    #[allow(clippy::type_complexity)]
    fn vget(&self, key: &Value) -> Result<Option<(Option<Node>, Option<Node>)>, KeyError>;
    fn vkeys(&self) -> Vec<Result<Value, ValueError>>;
}
impl ValueKeys for dyn Mapping + '_ {
    fn vget(&self, key: &Value) -> Result<Option<(Option<Node>, Option<Node>)>, KeyError> {
        get_entry(self, key)
    }
    fn vkeys(&self) -> Vec<Result<Value, ValueError>> {
        entry_keys(self)
    }
}

use crate::Value;
use crate::ast::AstNode;
use crate::ast::{Node, Stream};

fn value_of(found: Option<(Option<Node>, Option<Node>)>) -> Node {
    found.expect("found").1.expect("value")
}

fn root(src: &str) -> Node {
    let tree = crate::parse(src).expect("parse");
    Stream::cast(tree.root().clone())
        .expect("stream")
        .documents()
        .next()
        .unwrap()
        .root_node()
        .unwrap()
}

#[test]
fn block_mapping_len() {
    let n = root("a: 1\nb: 2\nc: 3\n");
    assert_eq!(n.as_mapping().unwrap().len(), 3);
}

#[test]
fn block_mapping_get_returns_value_node() {
    let n = root("a: 1\nb: 2\n");
    let val = value_of(n.as_mapping().unwrap().vget(&"b".into()).unwrap());
    match val {
        Node::Scalar(s) => assert_eq!(
            crate::Value::from_node(&Node::Scalar(s)).unwrap(),
            Value::Integer(2)
        ),
        _ => panic!(),
    }
}

#[test]
fn block_mapping_get_missing() {
    let n = root("a: 1\n");
    let found = n.as_mapping().unwrap().vget(&"missing".into());
    assert_eq!(found.map(|f| f.is_some()), Ok(false));
}

#[test]
fn block_mapping_keys() {
    let n = root("a: 1\nb: 2\nc: 3\n");
    let keys: Vec<Value> = n
        .as_mapping()
        .unwrap()
        .vkeys()
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(keys, vec!["a".into(), "b".into(), "c".into()]);
}

#[test]
fn block_mapping_get_nested() {
    let n = root("outer:\n  inner: 42\n");
    let inner_node = value_of(n.as_mapping().unwrap().vget(&"outer".into()).unwrap());
    let inner = inner_node.as_mapping().unwrap();
    assert_eq!(inner.len(), 1);
    match value_of(inner.vget(&"inner".into()).unwrap()) {
        Node::Scalar(s) => assert_eq!(
            crate::Value::from_node(&Node::Scalar(s)).unwrap(),
            Value::Integer(42)
        ),
        _ => panic!(),
    }
}

#[test]
fn flow_mapping_get() {
    let n = root("{a: 1, b: 2}\n");
    let val = value_of(n.as_mapping().unwrap().vget(&"a".into()).unwrap());
    match val {
        Node::Scalar(s) => assert_eq!(
            crate::Value::from_node(&Node::Scalar(s)).unwrap(),
            Value::Integer(1)
        ),
        _ => panic!(),
    }
}

#[test]
fn flow_mapping_key_only_entry() {
    let n = root("{a}\n");
    let m = n.as_mapping().unwrap();
    assert_eq!(m.len(), 1);

    let (key, value) = m.vget(&"a".into()).unwrap().expect("present");
    assert!(matches!(key, Some(Node::Scalar(_))));
    assert!(value.is_none());
    assert_eq!(m.vget(&"b".into()).map(|f| f.is_some()), Ok(false));
}

#[test]
fn get_compares_by_resolved_value() {
    let n = root("1: a\n'1': b\n~: c\n? [x, y]\n: d\n");
    let m = n.as_mapping().unwrap();
    let text = |key: Value| match value_of(m.vget(&key).unwrap()) {
        Node::Scalar(s) => s.decoded_text().unwrap(),
        _ => panic!(),
    };
    assert_eq!(text(Value::Integer(1)), "a");
    assert_eq!(text("1".into()), "b");
    assert_eq!(text(Value::Null), "c");
    assert_eq!(text(Value::Array(vec!["x".into(), "y".into()])), "d");
    assert_eq!(m.vget(&Value::Float(1.0)).map(|f| f.is_some()), Ok(false));
}

#[test]
fn get_refuses_an_ambiguous_key_with_both_positions() {
    let n = root("a: 1\nb: 2\n0x1: x\na: 3\n1: y\n");
    let m = n.as_mapping().unwrap();
    let err = m.vget(&"a".into()).unwrap_err();
    assert_eq!(
        err,
        KeyError::Ambiguous(Box::new(crate::AmbiguousKey::with_key(
            vec![],
            "a".into(),
            itocore::Occurrence::new(0, rowan::TextRange::new(0.into(), 1.into())),
            itocore::Occurrence::new(3, rowan::TextRange::new(17.into(), 18.into())),
        )))
    );
    assert_eq!(
        err.to_string(),
        "key a occurs more than once at $ (entry 0 (byte 0) and entry 3 (byte 17)); address one by position"
    );
    let err = m.vget(&Value::Integer(1)).unwrap_err();
    assert_eq!(
        err.to_string(),
        "key 1 occurs more than once at $ (entry 2 (byte 10) and entry 4 (byte 22)); address one by position"
    );

    assert!(m.vget(&"b".into()).unwrap().is_some());
    assert_eq!(m.pairs().count(), 5);
}

#[test]
fn an_alias_key_is_the_value_of_its_anchor() {
    let n = root("names: [&n web, &m db]\nports:\n  ? *n\n  : 80\n  *m : 5432\n  <<: lit\n");
    let ports = value_of(n.as_mapping().unwrap().vget(&"ports".into()).unwrap());
    let m = ports.as_mapping().unwrap();
    let keys = m.vkeys();
    assert_eq!(keys, [Ok("web".into()), Ok("db".into()), Ok("<<".into())]);
    let (key, value) = m.vget(&"db".into()).unwrap().unwrap();
    assert!(matches!(key, Some(Node::Alias(_))));
    assert_eq!(value.unwrap().syntax().text().to_string(), "5432");
    assert!(matches!(m.vget(&"other".into()), Ok(None)));

    let n = root("a: &k web\n? *k\n: 1\nweb: 2\n");
    let err = n.as_mapping().unwrap().vget(&"web".into()).unwrap_err();
    assert!(matches!(err, KeyError::Ambiguous { .. }), "{err}");

    let n = root("? *nope\n: 1\nb: 2\n");
    let err = n.as_mapping().unwrap().vget(&"b".into()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "a key of the mapping cannot be read: alias *nope has no anchor &nope before it \
         in its document at byte 2"
    );
}

#[test]
fn an_undecodable_key_is_reported_not_skipped() {
    let n = root("a: 1\n99999999999999999999: 2\nb: 3\n");
    let m = n.as_mapping().unwrap();
    let keys = m.vkeys();
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[0], Ok("a".into()));
    assert!(keys[1].is_err());
    assert_eq!(keys[2], Ok("b".into()));

    assert!(matches!(m.vget(&"b".into()), Err(KeyError::Undecodable(_))));
}

#[test]
fn an_entry_whose_key_is_only_properties_is_yielded() {
    let n = root("a: 1\n? &x\n? &y\n: 2\n? !!str\n: 3\nb: 4\n");
    let m = n.as_mapping().unwrap();
    assert_eq!(m.len(), 5);
    let pairs: Vec<_> = m.pairs().collect();
    assert_eq!(pairs.len(), 5);
    let text = |n: &Option<Node>| n.as_ref().map(|n| n.syntax().text().to_string());
    let shown: Vec<_> = pairs.iter().map(|(k, v)| (text(k), text(v))).collect();
    let s = |s: &str| Some(s.to_string());
    assert_eq!(
        shown,
        [
            (s("a"), s("1")),
            (s(""), None),
            (s(""), s("2")),
            (s(""), s("3")),
            (s("b"), s("4")),
        ]
    );

    let keys: Vec<Value> = m.vkeys().into_iter().map(Result::unwrap).collect();
    assert_eq!(
        keys,
        ["a".into(), Value::Null, Value::Null, "".into(), "b".into()]
    );
    assert_eq!(m.entry_ranges().count(), 5);

    let err = m.vget(&Value::Null).unwrap_err();
    assert_eq!(
        err.to_string(),
        "key null occurs more than once at $ (entry 1 (byte 9) and entry 2 (byte 14)); address one by position"
    );
    let n = root("a: 1\n? &x\n");
    let (key, value) = n.as_mapping().unwrap().vget(&Value::Null).unwrap().unwrap();
    assert!(matches!(key, Some(Node::Scalar(k)) if k.is_null()) && value.is_none());
}

#[test]
fn pairs_of_entries_with_empty_keys_and_values() {
    for (src, expected) in [
        ("{a}\n", [(Some("a"), None)]),
        ("? a\n", [(Some("a"), None)]),
        (": v\n", [(Some(""), Some("v"))]),
        ("k:\n", [(Some("k"), Some(""))]),
        ("? \n: v\n", [(Some(""), Some("v"))]),
        ("{? &x}\n", [(Some(""), None)]),
        ("&x : v\n", [(Some(""), Some("v"))]),
    ] {
        let n = root(src);
        let got: Vec<_> = n
            .as_mapping()
            .unwrap()
            .pairs()
            .map(|(k, v)| {
                let text = |n: Option<Node>| n.map(|n| n.syntax().text().to_string());
                (text(k), text(v))
            })
            .collect();
        let expected = expected.map(|(k, v)| (k.map(String::from), v.map(String::from)));
        assert_eq!(got, expected, "{src:?}");
    }
}

#[test]
fn block_sequence_len() {
    let n = root("- 1\n- 2\n- 3\n");
    assert_eq!(n.as_sequence().unwrap().len(), 3);
}

#[test]
fn block_sequence_iter() {
    let n = root("- 1\n- 2\n- 3\n");
    let vals: Vec<Value> = n
        .as_sequence()
        .unwrap()
        .iter()
        .map(|n| match n {
            Node::Scalar(s) => crate::Value::from_node(&Node::Scalar(s)).unwrap(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        vals,
        vec![Value::Integer(1), Value::Integer(2), Value::Integer(3)]
    );
}

#[test]
fn flow_sequence_len() {
    let n = root("[a, b, c]\n");
    assert_eq!(n.as_sequence().unwrap().len(), 3);
}

#[test]
fn flow_sequence_iter() {
    let n = root("[1, 2]\n");
    let vals: Vec<Value> = n
        .as_sequence()
        .unwrap()
        .iter()
        .map(|n| match n {
            Node::Scalar(s) => crate::Value::from_node(&Node::Scalar(s)).unwrap(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(vals, vec![Value::Integer(1), Value::Integer(2)]);
}

#[test]
fn scalar_is_not_mapping_or_sequence() {
    let n = root("42\n");
    assert!(n.as_mapping().is_none());
    assert!(n.as_sequence().is_none());
}

#[test]
fn mapping_is_not_sequence() {
    let n = root("a: 1\n");
    assert!(n.as_sequence().is_none());
}

#[test]
fn sequence_is_not_mapping() {
    let n = root("- 1\n");
    assert!(n.as_mapping().is_none());
}

#[test]
fn get_takes_a_tag_for_part_of_the_key_and_does_not_judge_it() {
    let tagged = |tag: &str, value: Value| Value::Tagged(tag.into(), Box::new(value));
    let n = root(
        "%TAG !e! tag:example.com,2000:\n---\n!t a: 1\na: 2\n!!int b: 3\n!!str 4: 4\n!e!x a: 5\n",
    );
    let m = n.as_mapping().unwrap();
    let text = |key: Value| match value_of(m.vget(&key).unwrap()) {
        Node::Scalar(s) => s.decoded_text().unwrap(),
        _ => panic!(),
    };
    assert_eq!(text(tagged("!t", "a".into())), "1");
    assert_eq!(text("a".into()), "2");

    assert_eq!(text(tagged("tag:yaml.org,2002:int", "b".into())), "3");
    assert_eq!(m.vget(&"b".into()).map(|f| f.is_some()), Ok(false));
    assert_eq!(text("4".into()), "4");

    assert_eq!(text(tagged("tag:example.com,2000:x", "a".into())), "5");
    let keys: Vec<Value> = m.vkeys().into_iter().map(Result::unwrap).collect();
    assert_eq!(keys.len(), 5);
    assert_eq!(keys[2], tagged("tag:yaml.org,2002:int", "b".into()));

    let n = root("a: 1\n!e!x b: 2\n");
    let err = n.as_mapping().unwrap().vget(&"a".into()).unwrap_err();
    assert!(matches!(err, KeyError::Undecodable(_)), "{err:?}");
}
