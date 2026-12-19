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

#[test]
fn public_modules_ast_parser_syntax_path_and_error_end_to_end() {
    use tomlito::ast::{self, AstNode};
    use tomlito::{
        Children, Error, ParseErrorKind, ParseOptions, SyntaxKind, Value, parse_recover,
        parse_recover_with, parse_with,
    };

    let src = "# top\na = 1\nb = [1, 2]\n[t]\nc = \"x\"\n";
    let tree = parse(src).unwrap();
    assert_eq!(tree.emit(), src);
    assert_eq!(tree.options().max_depth, ParseOptions::DEFAULT_MAX_DEPTH);
    assert!(!tree.is_too_large());
    assert!(src.contains(&tree.root().text().to_string()));

    let doc = ast::root(&tree);
    assert_eq!(doc.entries().count(), 2);
    assert_eq!(doc.tables().count(), 1);
    let entry = doc.entries().next().unwrap();
    assert_eq!(entry.leading_comment().as_deref(), Some("top"));
    assert!(entry.trailing_comment().is_none());
    assert_eq!(tomlito::value::key_path(&entry.key().unwrap()), ["a"]);
    let Some(ast::Node::Scalar(scalar)) = entry.value() else {
        panic!("scalar");
    };
    assert_eq!(scalar.kind(), ast::ScalarKind::Integer);
    assert_eq!(scalar.text(), "1");

    let table = doc.tables().next().unwrap();
    assert_eq!(table.entries().count(), 1);
    assert!(!table.is_array_of_tables());
    assert_eq!(tomlito::value::key_path(&table.key().unwrap()), ["t"]);
    assert!(table.header().is_some());
    assert!(ast::get(&tree, &[Seg::key("a")]).unwrap().is_some());
    assert_eq!(
        ast::children(&tree, &[]).unwrap(),
        Children::Paths(vec![
            vec![tomlito::SegBuf::from("a")],
            vec![tomlito::SegBuf::from("b")],
            vec![tomlito::SegBuf::from("t")],
        ])
    );
    assert!(ast::duplicates(&tree).is_empty());
    assert_eq!(
        ast::leading_comment(&tree, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("top")
    );
    let _ = ast::key_comment(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trailing_comment(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_before(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_after(&tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_inside(&tree, &[Seg::key("b")]).unwrap();

    let opts = ParseOptions::default().with_max_depth(3);
    assert!(parse_with("a = [[[[1]]]]\n", &opts).is_err());
    let (rec, errs) = parse_recover("a = \nb = 1\n");
    assert_eq!(rec.emit(), "a = \nb = 1\n");
    assert!(!errs.is_empty());
    let (rec2, errs2) = parse_recover_with("a = \nb = 1\n", &opts);
    assert_eq!(rec2.emit(), rec.emit());
    assert_eq!(errs2, errs);

    let err = parse("a = ").unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert_eq!(err.line_col("a = "), (1, 4));
    assert_eq!(u32::from(err.offset), 4);
    assert!(err.to_string().ends_with("at byte 4"));
    let wrapped = Error::Parse(err);
    assert!(wrapped.to_string().contains("at byte"));
    let verr = Value::parse("a = 1\na = 2\n").unwrap_err();
    assert!(matches!(verr, Error::Value(_)), "{verr:?}");
    let owned_path = [tomlito::SegBuf::from("a"), tomlito::SegBuf::Index(0)];
    let path = tomlito::path::segs(&owned_path);
    assert_eq!(tomlito::path::describe(&path), "$.\"a\"[0]");
    assert_eq!(tomlito::path::SegBuf::from("a").as_seg(), Seg::key("a"));
    assert!(SyntaxKind::COMMENT.is_trivia());
    assert!(SyntaxKind::SCALAR.is_value());
    assert!(SyntaxKind::BARE_KEY.is_key_part());
    assert!(ast::Entry::cast(table.syntax().clone()).is_none());
}

#[test]
fn public_modules_edit_value_datetime_layout_and_error_end_to_end() {
    use tomlito::edit::{self, SortOrder, TableStyle};
    use tomlito::value::{Date, Datetime, DatetimeKind, Float, Integer, Offset, Table, Time};
    use tomlito::{
        BuildError, Classify, EditError, ErrorClass, LayoutError, LayoutOptions, Newline, Value,
        ValueErrorKind, parse,
    };

    let layout = LayoutOptions::default()
        .with_indent(2)
        .with_newline(Newline::CrLf)
        .with_blank_lines(false);
    assert!(layout.check().is_ok());
    let bad = LayoutOptions::default().with_indent(999);
    let e = bad.check().unwrap_err();
    assert_eq!(e.class(), ErrorClass::InvalidInput);
    assert!(matches!(e, LayoutError::TooWide(_)));

    let mut tree = parse("b = 2\na = 1\nl = [1, 2]\n[t]\nx = 1\n").unwrap();
    edit::set(&mut tree, &[Seg::key("a")], "10", &layout).unwrap();
    edit::insert_member(&mut tree, &[], "c", "3", None, &layout).unwrap();
    edit::insert_element(&mut tree, &[Seg::key("l")], "3", None, &layout).unwrap();
    edit::move_member(&mut tree, &[Seg::key("c")], 0).unwrap();
    edit::move_element(&mut tree, &[Seg::key("l"), Seg::Index(0)], 2).unwrap();
    edit::rename_key(&mut tree, &[Seg::key("c")], "cc").unwrap();
    edit::sort_members(&mut tree, &[], SortOrder::Descending).unwrap();
    edit::sort_members_by(&mut tree, &[], |a, b| b.cmp(a)).ok();
    edit::restyle(&mut tree, &[Seg::key("t")], TableStyle::Inline, &layout).unwrap();
    edit::set_leading_comment(&mut tree, &[Seg::key("cc")], "lead").ok();
    edit::set_trailing_comment(&mut tree, &[Seg::key("cc")], "trail").ok();
    edit::set_key_comment(&mut tree, &[Seg::key("cc")], "key").ok();
    edit::remove_leading_comment(&mut tree, &[Seg::key("cc")]).ok();
    edit::remove_trailing_comment(&mut tree, &[Seg::key("cc")]).ok();
    edit::remove_key_comment(&mut tree, &[Seg::key("cc")]).ok();
    edit::set_trivia_before(&mut tree, &[Seg::key("cc")], &[]).ok();
    edit::set_trivia_after(&mut tree, &[Seg::key("cc")], &[]).ok();
    edit::set_trivia_inside(&mut tree, &[], &[]).ok();
    edit::remove(&mut tree, &[Seg::key("cc")]).unwrap();
    let before = tree.emit();
    let e: EditError = edit::remove(&mut tree, &[Seg::key("missing")]).unwrap_err();
    assert_eq!(e.class(), ErrorClass::Address);
    assert!(e.to_string().contains("missing"), "{e}");
    assert_eq!(tree.emit(), before);
    assert!(Value::parse(&tree.emit()).is_ok());

    let int = Integer::from_spelling("0xFF").unwrap();
    assert_eq!((int.value(), int.spelling()), (255, "0xFF"));
    let int2: Integer = "7".parse().unwrap();
    assert_eq!(int2.value(), 7);
    assert_eq!(Integer::new(3).value(), 3);
    let float = Float::from_spelling("1e2").unwrap();
    assert_eq!(float.value(), 100.0);
    assert_eq!(Float::new(1.5).value(), 1.5);
    assert_eq!("1e2".parse::<Float>().unwrap().value(), 100.0);

    let date = Date::new(1979, 5, 27).unwrap();
    let time = Time::new(7, 32, 0, 123_456_789).unwrap();
    let dt = Datetime::new(Some(date), Some(time), Some(Offset::Z)).unwrap();
    assert_eq!(dt.kind(), DatetimeKind::OffsetDateTime);
    assert_eq!(time.nanosecond(), 123_456_789);
    assert_eq!(Offset::minutes(90).unwrap(), Offset::Minutes(90));
    assert!(Offset::minutes(24 * 60).is_err());
    assert_eq!(dt.to_string(), "1979-05-27T07:32:00.123456789Z");
    assert!("1979-13-01".parse::<Datetime>().is_err());

    let mut table = Table::new();
    table.insert("s", Value::from("x"));
    table.insert("n", Value::from(1i64));
    table.insert("f", Value::from(1.5f64));
    table.insert("b", Value::from(true));
    table.insert("d", Value::from(dt));
    table.insert(
        "a",
        Value::Array(vec![Value::from(1i32), Value::from(2i64)]),
    );
    assert_eq!(table.len(), 6);
    assert!(table.contains_key("s"));
    assert_eq!(table.get("n").and_then(Value::as_i64), Some(1));
    assert_eq!(table.get("n").and_then(Value::as_u64), Some(1));
    assert_eq!(table.get("f").and_then(Value::as_f64), Some(1.5));
    assert_eq!(table.get("b").and_then(Value::as_bool), Some(true));
    assert_eq!(
        table
            .get("d")
            .and_then(Value::as_datetime)
            .map(Datetime::kind),
        Some(DatetimeKind::OffsetDateTime)
    );
    assert_eq!(
        table.get("a").and_then(Value::as_array).map(<[_]>::len),
        Some(2)
    );
    assert_eq!(
        table
            .get("a")
            .and_then(|v| v.get_index(0))
            .and_then(Value::as_i64),
        Some(1)
    );
    assert!(table.get("s").unwrap().is_string());
    assert!(table.get("n").unwrap().is_integer());
    assert!(table.get("f").unwrap().is_float());
    assert!(table.get("b").unwrap().is_bool());
    assert!(table.get("d").unwrap().is_datetime());
    assert!(table.get("a").unwrap().is_array());
    assert!(!table.get("s").unwrap().is_table());
    assert_eq!(table.nth(0).map(|(k, _)| k), Some("s"));
    assert!(table.nth_mut(1).is_some());
    assert_eq!(table.keys().count(), 6);
    let mut table2 = Table::new();
    table2.insert("x", Value::from(1i64));
    *table2.get_mut("x").unwrap() = Value::from(2i64);
    assert_eq!(table2.remove("x").and_then(|v| v.as_i64()), Some(2));
    assert!(table2.is_empty());

    let mut value = Value::parse("a = 1\nt = { b = 2 }\n").unwrap();
    assert_eq!(value.nth(0).map(|(k, _)| k), Some("a"));
    assert_eq!(value.pairs().count(), 2);
    assert_eq!(
        value
            .get_path(&[Seg::key("t"), Seg::key("b")])
            .and_then(Value::as_i64),
        Some(2)
    );
    *value.get_path_mut(&[Seg::key("a")]).unwrap() = Value::from(3i64);
    assert_eq!(value.get("a").and_then(Value::as_i64), Some(3));
    assert_eq!(value.as_table().unwrap().len(), 2);
    assert_eq!(value.as_object().unwrap().len(), 2);
    assert_eq!(value.get_index(0), None);
    assert_eq!(value.get_mut("a").and_then(|v| v.as_i64()), Some(3));
    assert_eq!(value.get_index_mut(0), None);
    assert_eq!(Value::from(3u32).as_i64(), Some(3));

    let encoded = value
        .to_toml_string_with(&LayoutOptions::default())
        .unwrap();
    assert_eq!(Value::parse(&encoded).unwrap(), value);
    let built = value.build_with(&LayoutOptions::default()).unwrap();
    assert_eq!(built.emit(), encoded);

    let e = Value::Array(vec![]).to_toml_string().unwrap_err();
    assert!(matches!(e, BuildError::RootNotTable { .. }));
    assert_eq!(e.class(), ErrorClass::InvalidInput);

    let dup = parse("a = 1\na = 2\n").unwrap();
    let err = Value::from_tree(&dup).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::DuplicateKey);
    assert!(err.text_range().is_some());
    assert_eq!(err.line_col("a = 1\na = 2\n"), (2, 0));
}
