use tomlito::{DecodeOptions, DuplicateKeys, EditError, LayoutOptions, Seg, Value, edit, parse};

#[test]
fn parses_round_trips_and_decodes_end_to_end() {
    let src = "# top\na = [1, 2]\n\n[t]\nb = \"x\"\n";
    let tree = parse(src).unwrap();
    assert_eq!(tree.emit(), src);

    let value = Value::from_tree(&tree).unwrap();
    assert_eq!(
        value.get("a").and_then(Value::as_array).map(<[_]>::len),
        Some(2)
    );
    assert_eq!(
        value
            .get("t")
            .and_then(|v| v.get("b"))
            .and_then(Value::as_str),
        Some("x")
    );
}

#[test]
fn edits_preserve_comments_and_layout_end_to_end() {
    let mut tree = parse("# top\na = 1 # keep\n\n[t]\nb = 2\n").unwrap();
    edit::set(&mut tree, &[Seg::key("a")], "10", &LayoutOptions::default()).unwrap();
    edit::set(
        &mut tree,
        &[Seg::key("t"), Seg::key("b")],
        "20",
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "# top\na = 10 # keep\n\n[t]\nb = 20\n");

    let err = edit::remove(&mut tree, &[Seg::key("missing")]).unwrap_err();
    assert!(matches!(err, EditError::NotFound(_)), "{err}");
}

#[test]
fn parse_and_decode_options_end_to_end() {
    let src = "a = 1\nb = \n";
    let err = parse(src).unwrap_err();
    assert_eq!(err.line_col(src).0, 2);

    let tree = parse("a = 1\na = 2\n").unwrap();
    assert!(Value::from_tree(&tree).is_err());
    let opts = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    assert_eq!(
        Value::from_tree_with(&tree, &opts)
            .unwrap()
            .get("a")
            .and_then(Value::as_i64),
        Some(2)
    );
}
