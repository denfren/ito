use crate::edit::{self, EditError};
use crate::value::DuplicateKeys;
use crate::{DecodeOptions, Seg, SegBuf, Value, ast, parse};

fn dups(src: &str) -> Vec<ast::Duplicate> {
    ast::duplicates(&parse(src).unwrap())
}

fn texts(src: &str, d: &ast::Duplicate) -> Vec<String> {
    d.ranges
        .iter()
        .map(|r| src[usize::from(r.start())..usize::from(r.end())].to_string())
        .collect()
}

fn k(s: &str) -> SegBuf {
    SegBuf::Key(s.into())
}

#[test]
fn block_mapping() {
    let src = "a: 1\nb: 2\na: 3\na: 4\n";
    let d = dups(src);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].path, vec![]);
    assert_eq!(d[0].key, "a");
    assert_eq!(texts(src, &d[0]), ["a", "a", "a"]);
    assert!(d[0].ranges.windows(2).all(|w| w[0].end() <= w[1].start()));
}

#[test]
fn flow_mapping() {
    let src = "m: {x: 1, y: 2, x: 3}\n";
    let d = dups(src);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].path, vec![k("m")]);
    assert_eq!(texts(src, &d[0]), ["x", "x"]);
}

#[test]
fn nested_and_in_sequences() {
    let src = "a:\n  - x: 1\n    x: 2\n  - y: {z: 1, z: 2}\nb: 1\nb: 2\n";
    let d = dups(src);
    assert_eq!(d.len(), 3);

    assert_eq!(d[0].path, vec![k("a"), SegBuf::Index(0)]);
    assert_eq!(d[1].path, vec![k("a"), SegBuf::Index(1), k("y")]);
    assert_eq!(d[2].path, vec![]);
    assert_eq!(d[2].key, "b");

    let tree = parse(src).unwrap();
    for dup in &d {
        let segs: Vec<Seg<'_>> = dup.path.iter().map(SegBuf::as_seg).collect();
        assert!(ast::get(&tree, &segs).unwrap().is_some());
    }
}

#[test]
fn path_steps_through_a_repeated_key_by_position() {
    let src = "k:\n  a: 1\n  a: 2\nk:\n  b: 1\n  b: 2\n";
    let d = dups(src);
    let paths: Vec<_> = d.iter().map(|x| x.path.clone()).collect();
    assert!(paths.contains(&vec![SegBuf::Index(0)]));
    assert!(paths.contains(&vec![SegBuf::Index(1)]));
    assert!(paths.contains(&vec![]));
}

#[test]
fn multi_document() {
    let src = "a: 1\na: 2\n---\nb: 1\n---\nc: 1\nc: 2\n";
    let d = dups(src);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].path, vec![]);
    assert_eq!(d[1].path, vec![SegBuf::Document(2)]);
    let tree = parse(src).unwrap();
    assert!(
        ast::get(&tree, &[Seg::Document(2), Seg::Index(0)])
            .unwrap()
            .is_some()
    );
}

#[test]
fn quoted_and_plain_keys_are_equal() {
    let src = "a: 1\n'a': 2\n\"a\": 3\n!!str a: 4\n";
    let d = dups(src);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].ranges.len(), 4);
    assert_eq!(d[0].key, "a");

    assert!(Value::parse(src).unwrap().get("a").is_err());
}

#[test]
fn non_string_scalars_compare_by_value_not_by_text() {
    assert_eq!(dups("1: a\n0x1: b\n").len(), 1);
    assert!(dups("1: a\n'1': b\n").is_empty());
    assert_eq!(dups("~: a\nnull: b\n").len(), 1);
    assert_eq!(dups("true: a\nTrue: b\n").len(), 1);
    assert!(dups("true: a\n'true': b\n").is_empty());
    assert!(dups("1: a\n1.0: b\n").is_empty());
}

#[test]
fn what_is_not_covered() {
    assert!(dups("[a]: 1\n[a]: 2\n").is_empty());
    assert!(dups("&x a: 1\n*x : 2\n").is_empty());
    assert!(dups("!t a: 1\n!t a: 2\n").is_empty());
    assert!(dups("base: &b {x: 1}\nm:\n  <<: *b\n  x: 2\n").is_empty());

    assert_eq!(dups("&x a: 1\na: 2\n").len(), 1);
}

#[test]
fn no_false_report_across_mappings() {
    assert!(dups("a: {x: 1}\nb: {x: 2}\nc:\n  - x: 1\n  - x: 2\n").is_empty());
    assert!(dups("- a: 1\n- a: 2\n").is_empty());
    assert!(dups("a: 1\n---\na: 2\n").is_empty());
    assert!(dups("").is_empty());
    assert!(dups("just a scalar\n").is_empty());

    assert!(dups("a:\n  a:\n    a: 1\n").is_empty());
}

#[test]
fn works_without_decoding_and_agrees_with_decode() {
    let src = "x: *nope\nk: 1\nk: 2\n";
    let tree = parse(src).unwrap();
    assert!(Value::from_tree(&tree).is_err());
    assert_eq!(ast::duplicates(&tree).len(), 1);

    let src = "a: {b: 1, b: 2}\n";
    let tree = parse(src).unwrap();
    let opts = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error);
    assert!(Value::from_tree_with(&tree, &opts).is_err());
    assert_eq!(ast::duplicates(&tree).len(), 1);
}

#[test]
fn round_trip_and_loading_unaffected() {
    let src = "a: 1\n# c\na: 2\nb: {x: 1, x: 2}\n";
    let tree = parse(src).unwrap();
    let before = ast::duplicates(&tree);
    assert_eq!(before.len(), 2);
    assert_eq!(tree.emit(), src);

    let v = Value::from_tree(&tree).unwrap();
    assert_eq!(v.pairs().len(), 3);
    assert_eq!(v.nth(0).unwrap().1, &Value::Integer(1));
    assert_eq!(v.nth(1).unwrap().1, &Value::Integer(2));

    assert_eq!(ast::duplicates(&tree), before);
    assert_eq!(tree.emit(), src);
}

#[test]
fn value_accessors_refuse_a_repeated_key() {
    let v = Value::parse("k: 1\nk: 2\nm: {x: 1}\n").unwrap();
    assert!(v.get("k").is_err());
    assert!(v.get_key(&"k".into()).is_err());
    assert!(v.get_path(&[Seg::key("k")]).is_err());
    assert!(v.get_path(&[Seg::key("k"), Seg::key("z")]).is_err());
    assert_eq!(v.get_all(&"k".into()).count(), 2);
    assert_eq!(v.get_path(&[Seg::Index(1)]), Ok(Some(&Value::Integer(2))));
    assert_eq!(v.duplicate_key(), Some((0, 1)));
    assert!(v.get("m").is_ok());
}

#[test]
fn every_keyed_edit_refuses_a_repeated_key() {
    let src = "k: 1\nk: 2\n";
    let p = [Seg::key("k")];
    let ambiguous = |r: Result<(), EditError>, what: &str| {
        assert!(
            matches!(r, Err(EditError::AmbiguousKey(_))),
            "{what}: {r:?}"
        );
    };
    let t = || parse(src).unwrap();
    ambiguous(
        edit::set(&mut t(), &p, "3", &crate::LayoutOptions::default()),
        "set",
    );
    ambiguous(
        edit::set(
            &mut t(),
            &p,
            &Value::Integer(3),
            &crate::LayoutOptions::default(),
        ),
        "set_value",
    );
    ambiguous(edit::remove(&mut t(), &p), "remove");
    ambiguous(edit::move_member(&mut t(), &p, 0), "move_member");
    ambiguous(edit::rename_key(&mut t(), &p, "z"), "rename_key");
    ambiguous(edit::set_anchor(&mut t(), &p, "a"), "set_anchor");
    ambiguous(edit::remove_anchor(&mut t(), &p), "remove_anchor");
    ambiguous(
        edit::set_scalar_style(&mut t(), &p, ast::ScalarStyle::DoubleQuoted),
        "set_scalar_style",
    );
    ambiguous(
        edit::set_leading_comment(&mut t(), &p, "c"),
        "set_leading_comment",
    );
    ambiguous(
        edit::remove_leading_comment(&mut t(), &p),
        "clear_leading_comment",
    );
    ambiguous(edit::set_key_comment(&mut t(), &p, "c"), "set_key_comment");
    ambiguous(
        edit::set_trailing_comment(&mut t(), &p, "c"),
        "set_trailing_comment",
    );
    ambiguous(
        edit::remove_trailing_comment(&mut t(), &p),
        "clear_trailing_comment",
    );

    let deep = "k:\n  a: 1\nk:\n  a: 2\n";
    let r = edit::set(
        &mut parse(deep).unwrap(),
        &[Seg::key("k"), Seg::key("a")],
        "3",
        &crate::LayoutOptions::default(),
    );
    ambiguous(r, "set below");

    assert!(
        edit::insert_member(
            &mut t(),
            &[],
            "k",
            "3",
            None,
            &crate::LayoutOptions::default()
        )
        .is_err()
    );

    let mut tree = t();
    edit::set(
        &mut tree,
        &[Seg::Index(1)],
        "9",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "k: 1\nk: 9\n");
}
