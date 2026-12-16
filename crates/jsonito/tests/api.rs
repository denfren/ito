use jsonito::{DecodeOptions, DuplicateKeys, LayoutOptions, Seg, Value, ast, edit, parse};

#[test]
fn parses_round_trips_and_decodes_end_to_end() {
    let src = "// lead\n{\"a\": [1, 2.5, null], \"b\": {\"c\": true}}\n";
    let tree = parse(src).unwrap();
    assert_eq!(tree.emit(), src);

    let value = Value::from_tree(&tree).unwrap();
    assert_eq!(value.to_compact(), r#"{"a":[1,2.5,null],"b":{"c":true}}"#);
}

#[test]
fn edits_preserve_comments_and_layout_end_to_end() {
    let src = "{\n  // lead\n  \"a\": 1, // keep\n  \"b\": 2\n}\n";
    let mut tree = parse(src).unwrap();
    assert_eq!(
        ast::leading_comment(&tree, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("lead")
    );
    edit::set(&mut tree, &[Seg::key("a")], "10", &LayoutOptions::default()).unwrap();
    edit::set_leading_comment(&mut tree, &[Seg::key("a")], "updated").unwrap();
    edit::insert_member(&mut tree, &[], "c", "[3]", None, &LayoutOptions::default()).unwrap();
    assert_eq!(
        tree.emit(),
        "{\n  // updated\n  \"a\": 10, // keep\n  \"b\": 2,\n  \"c\": [3]\n}\n"
    );
}

#[test]
fn parse_errors_and_decode_options_end_to_end() {
    let src = "{\n  \"a\": ,\n}";
    let err = parse(src).unwrap_err();
    assert_eq!(err.line_col(src), (2, 7));

    let tree = parse("{\"a\": 1, \"a\": 2}").unwrap();
    let strict = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error);
    assert!(Value::from_tree_with(&tree, &strict).is_err());
    let last = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    let v = Value::from_tree_with(&tree, &last).unwrap();
    assert_eq!(v.get("a").unwrap().and_then(Value::as_i64), Some(2));
}
