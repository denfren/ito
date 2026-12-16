use std::time::{Duration, Instant};

use crate::ast::{self, Duplicate, KeyError};
use crate::edit::{self, SortOrder};
use crate::{
    DecodeOptions, DuplicateKeys, EditError, ParseOptions, Seg, SegBuf, Value, parse, parse_with,
};

fn key(k: &str) -> SegBuf {
    SegBuf::Key(k.into())
}

fn texts(src: &str, d: &Duplicate) -> Vec<String> {
    d.ranges
        .iter()
        .map(|r| src[usize::from(r.start())..usize::from(r.end())].to_string())
        .collect()
}

#[test]
fn parse_is_lenient_and_round_trips() {
    let src = "{\n  \"a\": 1, // one\n  \"a\": 2,\n  \"\\u0061\": 3\n}\n";
    let tree = parse(src).unwrap();
    assert_eq!(tree.emit(), src);
    let v = Value::from_tree(&tree).unwrap();
    assert_eq!(v.pairs().len(), 3);

    let _ = ast::duplicates(&tree);
    assert_eq!(tree.emit(), src);
}

#[test]
fn nth_reads_by_position() {
    let v = Value::parse(r#"{"b": 1, "a": 2, "b": 3}"#).unwrap();
    let got: Vec<_> = (0..3)
        .map(|i| {
            let (k, x) = v.nth(i).unwrap();
            (k.to_string(), x.as_i64().unwrap())
        })
        .collect();
    assert_eq!(got, [("b".into(), 1), ("a".into(), 2), ("b".into(), 3)]);
    assert!(v.nth(3).is_none());
    assert!(Value::parse("[1, 2]").unwrap().nth(0).is_none());
    assert!(Value::parse("1").unwrap().nth(0).is_none());
    assert_eq!(v.get_index(0), None);
    let a = Value::parse("[7]").unwrap();
    assert_eq!(a.get_index(0).and_then(Value::as_i64), Some(7));
}

#[test]
fn duplicates_in_nested_objects_and_arrays() {
    let src = r#"{"a": 1, "o": {"x": 1, "x": 2}, "l": [{"k": 1, "k": 2}, {"k": 1}], "a": 3}"#;
    let tree = parse(src).unwrap();
    let d = ast::duplicates(&tree);
    assert_eq!(d.len(), 3);
    assert_eq!((d[0].path.clone(), d[0].key.as_str()), (vec![], "a"));
    assert_eq!(texts(src, &d[0]), [r#""a""#, r#""a""#]);
    assert_eq!(d[1].path, [key("o")]);
    assert_eq!(d[1].key, "x");
    assert_eq!(d[2].path, [key("l"), SegBuf::Index(0)]);
    assert_eq!(d[2].key, "k");

    assert!(d[0].ranges[0].start() < d[0].ranges[1].start());

    let segs = crate::path::segs(&d[2].path);
    assert!(matches!(
        ast::get(&tree, &[segs[0], segs[1], Seg::key("k")]),
        Err(KeyError::Ambiguous(_))
    ));
}

#[test]
fn duplicates_in_a_multi_document_stream() {
    let opts = ParseOptions::default().with_multiple_documents(true);
    let src = "{\"a\": 1}\n{\"b\": 1, \"b\": 2}\n[{\"c\": 1, \"c\": 2, \"c\": 3}]\n";
    let tree = parse_with(src, &opts).unwrap();
    let d = ast::duplicates(&tree);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].path, [SegBuf::Document(1)]);
    assert_eq!(d[0].key, "b");
    assert_eq!(d[1].path, [SegBuf::Document(2), SegBuf::Index(0)]);
    assert_eq!(d[1].ranges.len(), 3);
}

#[test]
fn escaped_equal_keys_are_one_key() {
    let src = r#"{"a": 1, "\u0061": 2, "\/": 3, "/": 4, "\ud800": 5, "\ud800": 6}"#;
    let tree = parse(src).unwrap();
    let d = ast::duplicates(&tree);

    assert_eq!(d.len(), 2);
    assert_eq!(d[0].key, "a");
    assert_eq!(texts(src, &d[0]), [r#""a""#, r#""\u0061""#]);
    assert_eq!(d[1].key, "/");
}

#[test]
fn same_key_in_different_objects_is_not_a_duplicate() {
    for src in [
        r#"{"a": {"a": {"a": 1}}, "b": {"a": 1}}"#,
        r#"[{"a": 1}, {"a": 2}]"#,
        r#"{"a": [{"a": 1}, {"a": 2}]}"#,
        "{}",
        "[]",
        "1",
    ] {
        assert!(ast::duplicates(&parse(src).unwrap()).is_empty(), "{src}");
    }
    let opts = ParseOptions::default().with_multiple_documents(true);
    let tree = parse_with("{\"a\": 1}\n{\"a\": 2}\n", &opts).unwrap();
    assert!(ast::duplicates(&tree).is_empty());
}

#[test]
fn recovered_trees_are_read_too() {
    let (tree, errors) = crate::parse_recover(r#"{"a": 1, "a": , "b": }"#);
    assert!(!errors.is_empty());
    let d = ast::duplicates(&tree);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].key, "a");
}

#[test]
fn every_keyed_accessor_refuses_an_ambiguous_key() {
    let src = "{\n  \"a\": 1,\n  \"a\": 2,\n  \"b\": {\"x\": [1, 2]}\n}\n";
    let tree = parse(src).unwrap();
    let a = [Seg::key("a")];

    assert!(matches!(ast::get(&tree, &a), Err(KeyError::Ambiguous(_))));
    assert!(matches!(
        ast::root(&tree).documents().next().unwrap().value(),
        Some(ast::Node::Object(o)) if o.get("a").is_err()
    ));
    for read in [
        ast::leading_comment,
        ast::key_comment,
        ast::trailing_comment,
    ] {
        assert!(matches!(
            read(&tree, &a),
            Err(crate::PathError::AmbiguousKey(_))
        ));
    }

    let v = Value::from_tree(&tree).unwrap();
    assert!(v.get("a").is_err());
    assert!(v.get_path(&a).is_err());
    assert!(v.get_path(&[Seg::key("a"), Seg::key("zz")]).is_err());
    assert_eq!(v.get_all("a").count(), 2);
    assert!(v.get("b").unwrap().is_some());

    let mut t = parse(src).unwrap();
    let through = [Seg::key("a"), Seg::key("x")];
    let results = [
        edit::set(&mut t, &a, "9", &Default::default()),
        edit::set(&mut t, &through, "9", &Default::default()),
        edit::set(&mut t, &a, &Value::parse("9").unwrap(), &Default::default()),
        edit::remove(&mut t, &a),
        edit::rename_key(&mut t, &a, "c"),
        edit::move_member(&mut t, &a, 0),
        edit::insert_member(&mut t, &a, "n", "1", None, &Default::default()),
        edit::insert_element(&mut t, &a, "1", None, &Default::default()),
        edit::move_element(&mut t, &[Seg::key("a"), Seg::Index(0)], 0),
        edit::set_leading_comment(&mut t, &a, "c"),
        edit::set_key_comment(&mut t, &a, "c"),
        edit::set_trailing_comment(&mut t, &a, "c"),
        edit::remove_leading_comment(&mut t, &a),
        edit::remove_key_comment(&mut t, &a),
        edit::remove_trailing_comment(&mut t, &a),
    ];
    for (i, r) in results.iter().enumerate() {
        assert!(
            matches!(r, Err(EditError::AmbiguousKey(e)) if e.key == crate::KeyBuf::from("a")),
            "edit #{i}: {r:?}"
        );
    }
    assert_eq!(t.emit(), src);

    edit::set(
        &mut t,
        &[Seg::key("b"), Seg::key("x"), Seg::Index(0)],
        "5",
        &Default::default(),
    )
    .unwrap();
    edit::sort_members(&mut t, &[], SortOrder::Descending).unwrap();
    assert_eq!(ast::duplicates(&t).len(), 1);
}

#[test]
fn decode_policy_decides() {
    let tree = parse(r#"{"a": 1, "a": 2}"#).unwrap();
    assert!(Value::from_tree(&tree).is_ok());
    let strict = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error);
    assert!(Value::from_tree_with(&tree, &strict).is_err());
    let last = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    let v = Value::from_tree_with(&tree, &last).unwrap();
    assert_eq!(v.get("a").unwrap().and_then(Value::as_i64), Some(2));
}

fn repeated(n: usize) -> String {
    let mut s = String::from("{");
    for i in 0..n {
        s.push_str(&format!("\"k{i}\": 1, \"k{i}\": 2, "));
    }
    s.push_str("\"z\": 0}");
    s
}

#[test]
fn duplicates_scale_linearly() {
    let time = |n: usize| {
        let tree = parse(&repeated(n)).unwrap();
        let mut best = Duration::MAX;
        for _ in 0..5 {
            let start = Instant::now();
            let d = ast::duplicates(&tree);
            best = best.min(start.elapsed());
            assert_eq!(d.len(), n);
        }
        best.as_secs_f64().max(1e-9)
    };
    for _ in 0..3 {
        if time(16_000) / time(4_000) <= 10.0 {
            return;
        }
    }
    panic!("ast::duplicates is not linear in the number of members");
}
