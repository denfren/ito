use yamlito::{LayoutOptions, Seg, Value, edit, parse};

#[test]
fn parses_round_trips_and_decodes_end_to_end() {
    let src = "# top\na: [1, 2]\nb:\n  c: x\n";
    let tree = parse(src).unwrap();
    assert_eq!(tree.emit(), src);

    let value = Value::from_tree(&tree).unwrap();
    assert_eq!(
        value.get_path(&[Seg::key("a"), Seg::Index(1)]),
        Ok(Some(&Value::Integer(2)))
    );
    assert_eq!(
        value.get_path(&[Seg::key("b"), Seg::key("c")]),
        Ok(Some(&Value::String("x".into())))
    );
}

#[test]
fn edits_preserve_comments_and_layout_end_to_end() {
    let src = "a:\n  port: 80   # http\n  name: web\n";
    let mut tree = parse(src).unwrap();
    edit::set(
        &mut tree,
        &[Seg::key("a"), Seg::key("port")],
        "443",
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "a:\n  port: 443   # http\n  name: web\n");
}

#[test]
fn parse_errors_carry_position_end_to_end() {
    let src = "a: [1,\nb: 2\n";
    let err = parse(src).unwrap_err();
    assert_eq!(err.line_col(src).0, 3);
}
