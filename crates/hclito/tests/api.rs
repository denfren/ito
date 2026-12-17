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

#[test]
fn public_modules_ast_diag_document_parser_and_errors_end_to_end() {
    use hclito::ast::{self, ExprTree, Pick};
    use hclito::{Children, Error, ParseErrorKind, diag, parse_recover, parse_recover_with};

    let src = "# top\na = 1\nsvc \"web\" {\n  port = 80\n}\n";
    let doc = Document::parse(src).unwrap();
    assert_eq!(doc.text(), src);
    assert_eq!(doc.tree().emit(), src);
    assert_eq!(
        doc.options().max_depth,
        hclito::ParseOptions::DEFAULT_MAX_DEPTH
    );
    assert_eq!(doc.root().body().items().count(), 2);
    assert_eq!(doc.body().attributes_named("a").count(), 1);
    assert_eq!(doc.body().blocks_of_type("svc").count(), 1);
    assert!(!doc.body().is_one_line());
    assert!(doc.structure_errors().is_empty());
    assert!(doc.diagnostics().is_empty());
    assert!(doc.get(&[Seg::key("a")]).unwrap().is_some());
    assert!(
        doc.get(&[Seg::key("svc"), Seg::key("web"), Seg::key("port")])
            .unwrap()
            .is_some()
    );

    let tree = doc.tree();
    let root = ast::root(tree);
    assert_eq!(root.body().items().count(), 2);
    assert!(ast::get(tree, &[Seg::key("a")]).unwrap().is_some());
    assert!(
        ast::get_with(tree, &[Seg::key("a")], Pick::Error)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        ast::children(tree, &[]).unwrap(),
        Children::Paths(vec![
            vec![hclito::SegBuf::from("a")],
            vec![hclito::SegBuf::from("svc"), hclito::SegBuf::from("web")]
        ])
    );
    assert!(ast::duplicates(tree).is_empty());
    assert!(
        ast::leading_comment(tree, &[Seg::key("a")])
            .unwrap()
            .is_some()
    );
    let _ = ast::key_comment(tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trailing_comment(tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_before(tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_after(tree, &[Seg::key("a")]).unwrap();
    let _ = ast::trivia_inside(tree, &[Seg::key("svc"), Seg::key("web")]).unwrap();

    assert!(diag::diagnostics(tree).is_empty());
    let et = ExprTree::parse("1 +");
    assert!(!diag::expr_diagnostics(&et).is_empty());
    assert!(ExprTree::parse_in_template("x").errors().is_empty());

    let (rec, errs) = parse_recover("a = 1\n???\n");
    assert_eq!(rec.emit(), "a = 1\n???\n");
    assert!(!errs.is_empty());
    let opts = hclito::ParseOptions::default().with_max_depth(4);
    let (rec2, errs2) = parse_recover_with("a = 1\n???\n", &opts);
    assert_eq!(rec2.emit(), rec.emit());
    assert_eq!(errs2, errs);
    let recovered = Document::parse_recover_with("a = 1\n???\n", &opts);
    assert!(!recovered.diagnostics().is_empty());
    let from_tree = Document::from_tree(parse("a = 1\n").unwrap());
    assert_eq!(from_tree.text(), "a = 1\n");

    let err = parse("a = 1\nb =\n").unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert_eq!(err.line_col("a = 1\nb =\n"), (2, 3));
    assert!(err.text_range("a = 1\nb =\n").start() == err.offset);
    assert!(err.to_string().contains("at byte"));
    let wrapped = Error::Parse(err);
    assert!(wrapped.to_string().contains("at byte"));
    let bad_value = Value::parse("a = 1 2\n").unwrap_err();
    assert!(matches!(bad_value, Error::Value(_)), "{bad_value:?}");

    assert!(!hclito::syntax::SyntaxKind::IDENT.is_trivia());
    assert!(!tree.is_too_large());
}

#[test]
fn public_modules_edit_layout_path_quoting_value_and_template_writers_end_to_end() {
    use hclito::layout::{LayoutOptions, Newline};
    use hclito::value::{DecodeOptions, DuplicateKeys};
    use hclito::{BuildError, Classify, ErrorClass, Number, Value, edit, parse, quoting};

    let layout = LayoutOptions::default()
        .with_indent(2)
        .with_newline(Newline::Lf)
        .with_align_equals(false);
    assert!(layout.check().is_ok());
    assert!(LayoutOptions::default().with_indent(999).check().is_err());

    let mut doc = Document::parse("b = 2\na = 1\n").unwrap();
    doc.set(&[Seg::key("a")], "3", &layout).unwrap();
    doc.insert_member(&[], "c", "4", None, &layout).unwrap();
    doc.rename_key(&[Seg::key("c")], "cc").unwrap();
    doc.move_member(&[Seg::key("cc")], 0, &layout).unwrap();
    doc.sort_members(&[], edit::SortOrder::Ascending, &layout)
        .unwrap();
    doc.sort_members_by(&[], |a, b| b.cmp(a), &layout).unwrap();
    doc.set_leading_comment(&[Seg::key("a")], "lead").ok();
    doc.set_trailing_comment(&[Seg::key("a")], "trail").ok();
    doc.remove_leading_comment(&[Seg::key("a")]).ok();
    doc.remove_trailing_comment(&[Seg::key("a")]).ok();
    doc.set_trivia_before(&[Seg::key("a")], &[]).ok();
    doc.set_trivia_after(&[Seg::key("a")], &[]).ok();
    doc.set_trivia_inside(&[], &[]).ok();
    let _ = doc.trivia_before(&[Seg::key("a")]).unwrap();
    let _ = doc.trivia_after(&[Seg::key("a")]).unwrap();
    let _ = doc.trivia_inside(&[]).unwrap();
    doc.remove(&[Seg::key("cc")]).unwrap();
    let text_before = doc.text().to_string();
    assert!(doc.remove(&[Seg::key("missing")]).is_err());
    assert_eq!(doc.text(), text_before);
    doc.apply(vec![]).unwrap();

    let mut tree = parse("b = 2\na = 1\n").unwrap();
    edit::apply(&mut tree, vec![]).unwrap();
    edit::set(&mut tree, &[Seg::key("a")], "5", &layout).unwrap();
    edit::insert_member(&mut tree, &[], "c", "6", None, &layout).unwrap();
    edit::insert_element(&mut tree, &[Seg::key("missing")], "1", None, &layout).ok();
    edit::rename_key(&mut tree, &[Seg::key("c")], "cc").unwrap();
    edit::move_member(&mut tree, &[Seg::key("cc")], 0, &layout).unwrap();
    edit::sort_members(&mut tree, &[], edit::SortOrder::Descending, &layout).unwrap();
    edit::set_trivia_before(&mut tree, &[Seg::key("a")], &[]).ok();
    edit::set_trivia_after(&mut tree, &[Seg::key("a")], &[]).ok();
    edit::set_trivia_inside(&mut tree, &[], &[]).ok();
    edit::remove(&mut tree, &[Seg::key("cc")]).unwrap();
    let _ = edit::apply(&mut tree, vec![edit::TextEdit::insert(0, "")]);

    assert_eq!(
        hclito::path::describe(&[Seg::key("a"), Seg::Index(0)]),
        "$.\"a\"[0]"
    );
    let owned = [hclito::SegBuf::from("a"), hclito::SegBuf::Index(0)];
    assert_eq!(hclito::path::segs(&owned), [Seg::key("a"), Seg::Index(0)]);
    assert_eq!(
        hclito::path::to_bufs(&[Seg::key("a")]),
        vec![hclito::SegBuf::from("a")]
    );
    assert_eq!(
        hclito::path::describe(&hclito::path::segs(&owned)),
        "$.\"a\"[0]"
    );
    let _ = hclito::path::Key::String("a");
    let _ = hclito::path::KeyKind::String;

    assert!(quoting::is_identifier("name"));
    assert_eq!(quoting::format_key("for"), "\"for\"");
    assert_eq!(quoting::quote_string("a\n"), "\"a\\n\"");
    assert_eq!(quoting::format_key_template("for"), "\"for\"");
    assert_eq!(quoting::quote_template_string("${x}"), "\"${x}\"");

    let doc = Document::parse("a = 1\na = 2\n").unwrap();
    let opts = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Keep);
    let v = doc.value_with(&opts).unwrap();
    assert_eq!(v.pairs().len(), 2);
    assert_eq!(v.get_all("a").count(), 2);
    assert_eq!(v.nth(0).map(|(k, _)| k), Some("a"));
    assert!(v.get_path(&[]).unwrap().is_some());
    let v1 = Value::parse_with("a = 1\n", &hclito::ParseOptions::default(), &opts).unwrap();
    assert_eq!(v1.get("a").unwrap().unwrap().as_i64(), Some(1));
    let _ = Number::from_spelling("1e2");
    let _ = Number::from_i64(1);
    let _ = Number::from_u64(1);
    let _ = Number::from_f64(1.0);
    assert!(Number::from_i64(0).is_zero());
    assert_eq!(Number::from_i64(7).as_u64(), Some(7));
    assert_eq!(Number::from_i64(7).as_f64(), Some(7.0));
    let arr = Value::Array(vec![Value::from(1), Value::String("x".into())]);
    assert_eq!(arr.items().len(), 2);
    assert_eq!(arr.get_index(1).and_then(Value::as_str), Some("x"));
    assert_eq!(arr.as_array().unwrap().len(), 2);
    assert_eq!(v.as_object().unwrap().len(), 2);
    assert_eq!(v.as_number(), None);
    assert_eq!(Value::try_from(1.5).unwrap().as_bool(), None);
    assert!(Value::Null.is_null());
    let _ = hclito::value::NotFinite(1.0);

    let body = Value::Object(vec![
        ("k".into(), Value::String("hello".into())),
        ("tpl".into(), Value::String("${name}".into())),
        ("n".into(), Value::from(2)),
    ]);
    let plain = body.to_hcl_string_with(&layout).unwrap();
    assert!(parse(&plain).is_ok());
    assert_eq!(body.build_with(&layout).unwrap().emit(), plain);
    assert_eq!(
        Value::String("hello".into()).to_expr_string(),
        Ok("\"hello\"".into())
    );
    assert!(arr.to_expr_string_with(&layout).is_ok());
    let template = body.to_hcl_template_string_with(&layout).unwrap();
    let template_tree = parse(&template).unwrap();
    assert!(hclito::diagnostics(&template_tree).is_empty());
    assert_eq!(
        Value::String("plain".into())
            .to_expr_template_string_with(&layout)
            .unwrap(),
        "\"plain\""
    );
    let invalid = Value::Object(vec![("k".into(), Value::String("%{ if x }y".into()))]);
    assert!(invalid.to_hcl_template_string_with(&layout).is_err());
    assert!(
        Value::String("${}".into())
            .to_expr_template_string_with(&layout)
            .is_err()
    );
    let double_marker = Value::String("$${literal}".into())
        .to_expr_template_string_with(&layout)
        .unwrap();
    assert!(parse(&format!("x = {double_marker}\n")).is_ok());

    let e = BuildError::NotAnObject;
    assert_eq!(e.class(), ErrorClass::InvalidInput);
    let bad_layout = LayoutOptions::default().with_indent(999);
    let e = BuildError::Layout(bad_layout.check().unwrap_err());
    assert_eq!(e.class(), ErrorClass::InvalidInput);
}
