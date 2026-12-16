use hclito::{Document, LayoutOptions, ParseOptions, Seg, Value, ast, parse};

#[test]
fn parses_round_trips_and_decodes_end_to_end() {
    let src = "# top\na = 1\nsvc \"web\" {\n  port = 80\n}\n";
    let tree = parse(src).unwrap();
    assert_eq!(tree.emit(), src);

    let value = Value::from_tree(&tree).unwrap();
    assert_eq!(value.get("a").unwrap().unwrap().as_i64(), Some(1));
    assert!(ast::duplicates(&tree).is_empty());
}

#[test]
fn edits_preserve_comments_and_layout_end_to_end() {
    let src = "# top\na = 1 # keep\n\nsvc \"web\" {\n  port = 80\n}\n";
    let mut doc = Document::parse(src).unwrap();
    doc.set(&[Seg::key("a")], "2", &LayoutOptions::default())
        .unwrap();
    doc.set(
        &[Seg::key("svc"), Seg::key("web"), Seg::key("port")],
        "443",
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        doc.text(),
        "# top\na = 2 # keep\n\nsvc \"web\" {\n  port = 443\n}\n"
    );
}

#[test]
fn parse_errors_carry_position_and_options() {
    let src = "a = 1\nb = \n";
    let err = parse(src).unwrap_err();
    assert_eq!(err.line_col(src).0, 2);

    let opts = ParseOptions::default().with_max_depth(2);
    assert!(hclito::parse_with("a = [[[1]]]\n", &opts).is_err());
}
