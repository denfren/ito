use crate::Seg;
use crate::{
    BuildError, DecodeOptions, DuplicateKeys, EditError, Error, KeyBuf, LayoutError, LayoutOptions,
    Newline, NodeKind, ParseOptions, Table, TextRange, TextSize, Value, ValueErrorKind, ast, edit,
    line_col, parse, parse_recover,
};

#[test]
fn newline_has_as_str_and_options_have_a_check() {
    assert_eq!(Newline::Lf.as_str(), "\n");
    assert_eq!(Newline::CrLf.as_str(), "\r\n");
    assert_eq!(LayoutOptions::default().check(), Ok(()));
    assert_eq!(LayoutOptions::default().with_indent(0).check(), Ok(()));
    let wide = LayoutOptions::default().with_indent(LayoutOptions::MAX_WIDTH + 1);
    let Err(LayoutError::TooWide(w)) = wide.check() else {
        panic!("not too wide")
    };
    assert_eq!(
        (w.option, w.width, w.max),
        (
            "indent",
            LayoutOptions::MAX_WIDTH + 1,
            LayoutOptions::MAX_WIDTH
        )
    );
}

#[test]
fn a_bad_layout_is_refused_before_anything_is_written() {
    let wide = LayoutOptions::default().with_indent(1000);
    let Err(expected) = wide.check() else {
        panic!("not too wide")
    };
    let v = Value::parse("a = 1\n").unwrap();
    assert_eq!(
        v.to_toml_string_with(&wide),
        Err(BuildError::Layout(expected.clone()))
    );
    assert_eq!(
        v.build_with(&wide).err(),
        Some(BuildError::Layout(expected.clone()))
    );
    let mut tree = parse("a = 1\n").unwrap();
    let before = tree.emit();
    let layout_err = Err(EditError::Layout(expected.clone()));
    assert_eq!(
        edit::set(&mut tree, &[Seg::key("b")], "1", &wide),
        layout_err
    );
    assert_eq!(
        edit::insert_member(&mut tree, &[], "b", "1", None, &wide),
        layout_err
    );
    assert_eq!(
        edit::insert_element(&mut tree, &[Seg::key("a")], &Value::from(1), None, &wide),
        layout_err
    );
    assert_eq!(
        edit::restyle(&mut tree, &[Seg::key("a")], edit::TableStyle::Inline, &wide),
        layout_err
    );
    assert_eq!(tree.emit(), before);
}

#[test]
fn build_refuses_a_value_that_would_not_parse_back() {
    let mut v = Value::from(1);
    for _ in 0..=ParseOptions::DEFAULT_MAX_DEPTH {
        v = Value::Array(vec![v]);
    }
    let mut t = crate::Table::new();
    t.insert("a", v);
    let doc = Value::Table(t);
    assert_eq!(
        doc.build().err(),
        Some(BuildError::TooDeep {
            max_depth: ParseOptions::DEFAULT_MAX_DEPTH
        })
    );

    assert!(doc.to_toml_string().is_ok());
    let mut ok = Value::from(1);
    for _ in 0..ParseOptions::DEFAULT_MAX_DEPTH - 1 {
        ok = Value::Array(vec![ok]);
    }
    let mut t = crate::Table::new();
    t.insert("a", ok);
    assert!(Value::Table(t).build().is_ok());
}

#[test]
fn edit_error_shapes() {
    let mut t = parse("a = 1\nb = [1]\nc = 1\nc = 2\n[t]\nx = 1\n").unwrap();
    match edit::insert_member(&mut t, &[], "a", "2", None, &Default::default()) {
        Err(EditError::KeyExists(e)) => assert_eq!(e.key, KeyBuf::from("a")),
        other => panic!("{other:?}"),
    }
    match edit::rename_key(&mut t, &[Seg::key("b")], "a") {
        Err(EditError::KeyExists(e)) => assert_eq!(e.key, KeyBuf::from("a")),
        other => panic!("{other:?}"),
    }
    match edit::set(&mut t, &[Seg::key("c")], "3", &Default::default()) {
        Err(EditError::AmbiguousKey(e)) => {
            assert_eq!(e.key, KeyBuf::from("c"));
            assert!(e.path.is_empty());
            assert_eq!(
                (
                    e.first.offset().map(u32::from),
                    e.second.offset().map(u32::from)
                ),
                (Some(14), Some(20))
            );
        }
        other => panic!("{other:?}"),
    }
    let kind = |r: Result<(), EditError>| match r {
        Err(EditError::WrongKind(e)) => e.found,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        kind(edit::insert_member(
            &mut t,
            &[Seg::key("b")],
            "k",
            "1",
            None,
            &Default::default()
        )),
        NodeKind::Sequence
    );
    assert_eq!(
        kind(edit::insert_element(
            &mut t,
            &[Seg::key("t")],
            "1",
            None,
            &Default::default()
        )),
        NodeKind::Mapping
    );
    assert_eq!(
        kind(edit::insert_element(
            &mut t,
            &[Seg::key("a")],
            "1",
            None,
            &Default::default()
        )),
        NodeKind::Scalar
    );
    assert_eq!(
        kind(edit::set(&mut t, &[], "1", &Default::default())),
        NodeKind::Document
    );
    assert!(matches!(
        edit::set(&mut t, &[Seg::key("zz")], "= =", &Default::default()),
        Err(EditError::InvalidInput(_))
    ));
}

#[test]
fn ast_key_error_names_the_key() {
    let t = parse("a = 1\na = 2\n").unwrap();
    match ast::get(&t, &[Seg::key("a")]) {
        Err(ast::KeyError::Ambiguous(e)) => assert_eq!(e.key, KeyBuf::from("a")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn value_error_position_api() {
    let src = "a = 1\nbb = 2\nbb = 3\n";
    let e = Value::from_tree(&parse(src).unwrap()).unwrap_err();
    assert_eq!(&src[e.text_range().unwrap()], "bb");
    assert_eq!(e.line_col(src), (3, 0));
    assert_eq!(u32::from(e.offset), 13);
    let (tree, errs) = parse_recover("a = \nb = 1\n");
    assert!(!errs.is_empty());
    assert_eq!(
        Value::from_tree(&tree).unwrap_err().kind,
        ValueErrorKind::Recovered
    );
}

#[test]
fn parse_with_takes_both_option_structs() {
    let decode = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    let v = Value::parse_with("a = 1\na = 2\n", &ParseOptions::default(), &decode).unwrap();
    assert_eq!(v.get("a").and_then(Value::as_i64), Some(2));
    assert!(matches!(
        Value::parse_with(
            "a = 1\na = 2\n",
            &ParseOptions::default(),
            &DecodeOptions::default()
        ),
        Err(Error::Value(_))
    ));
    let shallow = ParseOptions::default().with_max_depth(1);
    assert!(matches!(
        Value::parse_with("a = [[1]]\n", &shallow, &decode),
        Err(Error::Parse(_))
    ));
    assert!(matches!(Value::parse("a = "), Err(Error::Parse(_))));
}

#[test]
fn sort_members_by_uses_the_comparison() {
    let mut t = parse("bb = 1\na = 2\nccc = 3\n").unwrap();
    edit::sort_members_by(&mut t, &[], |a, b| b.len().cmp(&a.len())).unwrap();
    assert_eq!(t.emit(), "ccc = 3\nbb = 1\na = 2\n");
    let mut t = parse("[b]\nx = 1\n[a]\ny = 2\n").unwrap();
    edit::sort_members_by(&mut t, &[], |a, b| a.cmp(b)).unwrap();
    assert_eq!(t.emit(), "[a]\ny = 2\n[b]\nx = 1\n");
}

#[test]
fn root_accessor_and_aliases() {
    let t = parse("a = 1\n[t]\n").unwrap();
    let doc = ast::root(&t);
    assert_eq!(doc.entries().count(), 1);
    let v = Value::from_tree(&t).unwrap();
    assert_eq!(v.as_object(), v.as_table());
    assert!(v.as_object().is_some());
}

#[test]
fn seg_impls() {
    let key = String::from("k");
    assert_eq!(Seg::from(&key), Seg::key("k"));

    assert_eq!(Seg::key("a b").to_string(), ".\"a b\"");
    assert_eq!(Seg::Index(3).to_string(), "[3]");
}

#[test]
fn root_reexports() {
    let range: TextRange = TextRange::at(TextSize::new(2), TextSize::new(1));
    assert_eq!(u32::from(range.end()), 3);
    assert_eq!(line_col(TextSize::new(7), "a = 1\nb = 2\n"), (2, 1));
}

#[test]
fn nth_and_pairs_follow_definition_order() {
    let mut v = Value::parse("b = 1\na = 2\n[t]\nx = 1\n").unwrap();
    let keys: Vec<&str> = v.pairs().map(|(k, _)| k).collect();
    assert_eq!(keys, ["b", "a", "t"]);
    assert_eq!(v.nth(0).map(|(k, _)| k), Some("b"));
    assert_eq!(v.nth(2).map(|(k, _)| k), Some("t"));
    assert!(v.nth(3).is_none());

    let Value::Table(t) = &mut v else { panic!() };
    t.insert("c", Value::from(3));
    t.insert("b", Value::from(9));
    assert_eq!(t.nth(0), Some(("b", &Value::from(9))));
    assert_eq!(t.nth(3).map(|(k, _)| k), Some("c"));
    t.remove("b");
    assert_eq!(t.nth(0).map(|(k, _)| k), Some("a"));
    assert_eq!(t.nth(2).map(|(k, _)| k), Some("c"));
    assert!(t.nth(3).is_none());
    assert_eq!(v.pairs().count(), 3);

    assert!(Value::from(1).nth(0).is_none());
    let arr = Value::from(vec![Value::from(1)]);
    assert!(arr.nth(0).is_none());
    assert_eq!(arr.pairs().count(), 0);
    assert!(Table::new().nth(0).is_none());
}

#[test]
fn tree_layer_never_picks_a_duplicate_silently() {
    for src in ["a = 1\na = 2\n", "[t]\nx = 1\n[t]\ny = 2\n"] {
        let tree = parse(src).unwrap();
        assert!(!ast::duplicates(&tree).is_empty());
        let key = if src.starts_with('a') { "a" } else { "t" };
        assert!(matches!(
            ast::get(&tree, &[Seg::key(key)]),
            Err(ast::KeyError::Ambiguous { .. })
        ));
        let mut tree = tree;
        assert!(matches!(
            edit::set(&mut tree, &[Seg::key(key)], "3", &Default::default()),
            Err(EditError::AmbiguousKey(_))
        ));
        assert_eq!(tree.emit(), src);
    }
}
