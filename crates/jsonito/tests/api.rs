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

#[test]
fn public_modules_ast_parser_path_quoting_syntax_and_debug_end_to_end() {
    use jsonito::ast;
    use jsonito::layout::Newline;
    use jsonito::{
        Children, ParseOptions, SyntaxKind, debug, parse_recover, parse_recover_with, parse_with,
    };

    let src = "// lead\n{\"a\": [1, 2], \"b\": {\"c\": true}}\n";
    let opts = ParseOptions::default()
        .with_max_depth(10)
        .with_multiple_documents(false)
        .with_allow_trailing_commas(true);
    let tree = parse_with(src, &opts).unwrap();
    assert_eq!(tree.emit(), src);
    assert_eq!(tree.parse_options().max_depth, 10);
    assert!(!tree.has_errors());
    assert!(SyntaxKind::LINE_COMMENT.is_comment());
    assert!(SyntaxKind::OBJECT.is_value());

    let stream = ast::root(&tree);
    assert_eq!(stream.len(), 1);
    assert!(!stream.is_empty());
    assert_eq!(ast::documents(&tree).count(), 1);
    let Some(ast::Node::Object(obj)) = stream.documents().next().unwrap().value() else {
        panic!("object root");
    };
    assert_eq!(obj.entries().count(), 2);
    assert_eq!(obj.get("a").unwrap().unwrap().key().as_deref(), Some("a"));
    assert_eq!(
        ast::children(&tree, &[Seg::key("a")]).unwrap(),
        Children::Paths(vec![
            vec![jsonito::SegBuf::Index(0)],
            vec![jsonito::SegBuf::Index(1)]
        ])
    );
    assert_eq!(
        ast::children(&tree, &[Seg::key("b")]).unwrap(),
        Children::Paths(vec![vec![jsonito::SegBuf::from("c")]])
    );
    assert!(matches!(
        ast::children(&tree, &[Seg::key("b"), Seg::key("c")]).unwrap(),
        Children::Leaf(_)
    ));
    assert!(ast::duplicates(&tree).is_empty());
    let _ = ast::leading_comment(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::key_comment(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trailing_comment(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_before(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_after(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_inside(&tree, &[Seg::key("b")]).unwrap();
    let _ = ast::trivia_comma(&tree, &[Seg::key("a"), Seg::Index(1)]).unwrap();
    assert!(
        ast::get(&tree, &[Seg::key("a"), Seg::Index(0)])
            .unwrap()
            .is_some()
    );

    assert!(debug::dump(&tree).contains("OBJECT"));
    assert_eq!(
        jsonito::quoting::decode_string("\"a\\n\"").as_deref(),
        Some("a\n")
    );
    assert_eq!(jsonito::quoting::quote_string("a\n"), "\"a\\n\"");
    assert_eq!(
        jsonito::path::describe(&[Seg::key("a"), Seg::Index(1)]),
        "$.\"a\"[1]"
    );
    let owned = [jsonito::SegBuf::from("a"), jsonito::SegBuf::Index(1)];
    assert_eq!(jsonito::path::segs(&owned), [Seg::key("a"), Seg::Index(1)]);
    assert_eq!(
        jsonito::path::to_bufs(&[Seg::key("a")]),
        vec![jsonito::SegBuf::from("a")]
    );
    assert_eq!(jsonito::path::describe_buf(&owned), "$.\"a\"[1]");
    assert_eq!(Seg::key("a").as_key(), Some(jsonito::Key::String("a")));
    assert_eq!(Seg::Index(2).to_buf(), jsonito::SegBuf::Index(2));

    let (rec, errs) = parse_recover("{\"a\": }");
    assert_eq!(rec.emit(), "{\"a\": }");
    assert!(!errs.is_empty());
    let (rec2, errs2) = parse_recover_with("{\"a\": }", &opts);
    assert_eq!(errs2, errs);
    assert!(rec2.has_errors());

    let _ = Newline::Lf.as_str();
    let _ = Newline::CrLf.as_str();
}

#[test]
fn public_modules_error_layout_value_and_edit_end_to_end() {
    use jsonito::layout::{LayoutOptions, Newline};
    use jsonito::value::{DecodeOptions, DuplicateKeys, Number};
    use jsonito::{BuildError, Classify, EditError, Error, ErrorClass, Value, edit, parse};

    let err = parse("{\"a\": ,}").unwrap_err();
    assert_eq!(err.line_col("{\"a\": ,}"), (1, 6));
    assert!(!err.text_range("{\"a\": ,}").is_empty());
    let e = Error::Parse(err);
    assert!(e.to_string().contains("at byte"));
    let _ = jsonito::BuildError::TooDeep { max_depth: 1 }.class();
    assert_eq!(
        BuildError::TooDeep { max_depth: 1 }.class(),
        ErrorClass::InvalidInput
    );

    let tree = parse("{\"a\": [1, 2], \"s\": \"x\"}").unwrap();
    let opts = DecodeOptions::default()
        .with_duplicate_keys(DuplicateKeys::Keep)
        .with_skip_errors(false);
    let value = Value::from_tree_with(&tree, &opts).unwrap();
    assert_eq!(
        value.get("a").unwrap().unwrap().items(),
        &[
            Value::Number(Number::from_i64(1)),
            Value::Number(Number::from_i64(2))
        ]
    );
    let v2 = Value::parse_with(
        "{\"a\": 1}",
        &jsonito::ParseOptions::default(),
        &DecodeOptions::default(),
    )
    .unwrap();
    assert_eq!(v2.get("a").unwrap().unwrap().as_i64(), Some(1));
    assert_eq!(Number::from_i64(7).spelling(), "7");
    assert_eq!(Number::from_u64(7).as_u64(), Some(7));
    assert!(Number::from_f64(1.5).is_some());
    assert_eq!(
        Number::from_spelling("1e2").and_then(|n| n.as_f64()),
        Some(100.0)
    );
    assert_eq!(Value::from_f64(1.0).unwrap().as_f64(), Some(1.0));
    assert_eq!(Value::number("1.5").unwrap().as_f64(), Some(1.5));
    assert_eq!(value.as_object().unwrap().len(), 2);
    assert_eq!(value.as_number_str(), None);
    assert_eq!(value.pairs().len(), 2);
    assert_eq!(value.nth(0).map(|(k, _)| k), Some("a"));
    assert_eq!(value.get_index(0), None);
    assert_eq!(
        value
            .get_path(&[Seg::key("a"), Seg::Index(1)])
            .unwrap()
            .unwrap()
            .as_i64(),
        Some(2)
    );
    assert_eq!(value.depth(), 2);
    assert_eq!(value.to_compact(), "{\"a\":[1,2],\"s\":\"x\"}");
    let layout = LayoutOptions::default()
        .with_indent(2)
        .with_newline(Newline::CrLf)
        .with_trailing_newline(true);
    assert!(layout.check().is_ok());
    assert!(LayoutOptions::default().with_indent(99).check().is_err());
    let pretty = value.to_json_string_with(&layout).unwrap();
    assert!(pretty.contains("\r\n"));
    assert_eq!(
        Value::from_tree(&value.build_with(&layout).unwrap()).unwrap(),
        value
    );
    assert!(
        Value::to_multi_string_with(&[value.clone(), value.clone()], &layout)
            .unwrap()
            .matches("\r\n")
            .count()
            > 1
    );

    let mut t = parse("{\"b\": 2, \"a\": 1, \"l\": [1, 2], \"o\": {}}").unwrap();
    edit::set(&mut t, &[Seg::key("b")], "3", &LayoutOptions::default()).unwrap();
    edit::insert_member(&mut t, &[], "c", "4", None, &LayoutOptions::default()).unwrap();
    edit::insert_element(
        &mut t,
        &[Seg::key("l")],
        "3",
        None,
        &LayoutOptions::default(),
    )
    .unwrap();
    edit::move_member(&mut t, &[Seg::key("c")], 0).unwrap();
    edit::move_element(&mut t, &[Seg::key("l"), Seg::Index(0)], 2).unwrap();
    edit::rename_key(&mut t, &[Seg::key("a")], "aa").unwrap();
    edit::sort_members(&mut t, &[], edit::SortOrder::Ascending).unwrap();
    edit::sort_members_by(&mut t, &[], |a, b| b.cmp(a)).unwrap();
    edit::set_leading_comment(&mut t, &[Seg::key("b")], "lead").ok();
    edit::set_key_comment(&mut t, &[Seg::key("b")], "key").ok();
    edit::set_trailing_comment(&mut t, &[Seg::key("b")], "trail").ok();
    edit::set_trivia_before_with(
        &mut t,
        &[Seg::key("b")],
        &[" ".into()],
        &edit::TriviaOptions::default().with_comments(true),
    )
    .ok();
    edit::set_trivia_after_with(
        &mut t,
        &[Seg::key("b")],
        &[],
        &edit::TriviaOptions::default(),
    )
    .ok();
    edit::set_trivia_inside(&mut t, &[Seg::key("o")], &[]).ok();
    edit::set_trivia_comma_with(
        &mut t,
        &[Seg::key("l"), Seg::Index(0)],
        &[],
        &edit::TriviaOptions::default(),
    )
    .ok();
    edit::remove_leading_comment(&mut t, &[Seg::key("b")]).ok();
    edit::remove_key_comment(&mut t, &[Seg::key("b")]).ok();
    edit::remove_trailing_comment(&mut t, &[Seg::key("b")]).ok();
    edit::remove(&mut t, &[Seg::key("l"), Seg::Index(0)]).unwrap();
    edit::remove_with(&mut t, &[Seg::key("c")], &jsonito::RemoveOptions::default()).ok();
    let before = t.emit();
    let e: EditError = edit::remove(&mut t, &[Seg::key("missing")]).unwrap_err();
    assert!(e.to_string().contains("missing"), "{e}");
    assert_eq!(t.emit(), before);
    let _ = ErrorClass::Address;
    let _ = matches!(e, EditError::NotFound(_));
    assert!(Value::parse(&t.emit()).is_ok());
}
