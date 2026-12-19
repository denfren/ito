use crate::ast::{self, CommentSlot, ScalarStyle};
use crate::edit::{self, CollectionStyle, EditError, SortOrder, ValuePlacement};
use crate::value::{self, LookupError};
use crate::{
    DecodeOptions, Error, Key, LayoutOptions, Newline, ParseErrorKind, ParseOptions, Seg, SegBuf,
    SyntaxKind, SyntaxTree, Value, describe, describe_buf,
};

fn tree(text: &str) -> SyntaxTree {
    crate::parse(text).unwrap()
}

fn s(text: &str) -> Value {
    Value::String(text.into())
}

#[test]
fn seg_converts_from_str_and_usize_and_displays() {
    assert_eq!(Seg::from("a"), Seg::key("a"));
    assert_eq!(Seg::from(&"a".to_string()), Seg::key("a"));
    assert_eq!(Seg::from(3usize), Seg::Index(3));
    assert_eq!(Seg::key("a b").to_string(), ".\"a b\"");
    assert_eq!(Seg::Index(2).to_string(), "[2]");
    assert_eq!(Seg::Document(1).to_string(), "#1");
    assert_eq!(Seg::Key(Key::Integer(200)).to_string(), ".200");
}

#[test]
fn a_path_has_one_text_form() {
    let path = [
        Seg::Document(1),
        Seg::key("a"),
        Seg::Index(1),
        Seg::Key(Key::Bool(true)),
    ];
    assert_eq!(describe(&path), "$#1.\"a\"[1].true");
    assert_eq!(describe(&[]), "$");
}

#[test]
fn ast_get_follows_keys_indices_and_documents() {
    let t = tree("a:\n  - x: 1\n  - x: 2\n---\nb: 3\n");
    let at = |path: &[Seg]| {
        ast::get(&t, path)
            .unwrap()
            .map(|n| n.syntax().text().to_string())
    };
    assert_eq!(
        at(&[Seg::key("a"), Seg::Index(1), Seg::key("x")]),
        Some("2".into())
    );
    assert_eq!(at(&[Seg::Document(1), Seg::key("b")]), Some("3".into()));
    assert_eq!(at(&[Seg::Document(2), Seg::key("b")]), None);
    assert_eq!(at(&[Seg::key("a"), Seg::Index(2)]), None);
    assert_eq!(at(&[Seg::key("a"), Seg::key("x")]), None);

    assert!(at(&[]).unwrap().starts_with("a:"));

    let t = tree("1: one\n'1.0': two\n");
    let err = ast::get(&t, &[Seg::key("1")]).unwrap_err();
    assert!(matches!(err, ast::PathError::KeyTypeMismatch(_)), "{err}");
    let node = ast::get(&t, &[Seg::Key(Key::Integer(1))]).unwrap().unwrap();
    assert_eq!(node.syntax().text(), "one");
    let node = ast::get(&t, &[Seg::key("1.0")]).unwrap().unwrap();
    assert_eq!(node.syntax().text(), "two");
    let node = ast::get(&t, &[Seg::Index(0)]).unwrap().unwrap();
    assert_eq!(node.syntax().text(), "one");
    let node = ast::get(&t, &[Seg::Index(1)]).unwrap().unwrap();
    assert_eq!(node.syntax().text(), "two");
}

#[test]
fn ast_get_refuses_a_repeated_key_and_reads_through_properties() {
    let t = tree("k: 1\nk: 2\n");
    let err = ast::get(&t, &[Seg::key("k")]).unwrap_err();
    assert!(err.to_string().contains("occurs more than once"), "{err}");
    let t = tree("a: &x !t\n  b: 1\n");
    let node = ast::get(&t, &[Seg::key("a"), Seg::key("b")])
        .unwrap()
        .unwrap();
    assert_eq!(node.syntax().text(), "1");

    let t = tree("a: &x {b: 1}\nc: *x\n");
    assert!(
        ast::get(&t, &[Seg::key("c"), Seg::key("b")])
            .unwrap()
            .is_none()
    );
}

#[test]
fn mapping_pairs_and_paths_name_keys_by_text_and_by_meaning() {
    use crate::ast::{AstNode, Node, Stream};
    let t = tree("a: 1\n? [x]\n: 2\n'b c': 3\n");
    let root = Stream::cast(t.root().clone())
        .unwrap()
        .documents()
        .next()
        .unwrap()
        .root_node()
        .unwrap();
    let map = root.as_mapping().unwrap();
    let keys: Vec<Option<String>> = map
        .pairs()
        .map(|(k, _)| match k {
            Some(Node::Scalar(s)) => crate::quoting::decoded_text(&s).ok(),
            _ => None,
        })
        .collect();
    assert_eq!(keys, [Some("a".into()), None, Some("b c".into())]);

    let found = crate::ast::get(&t, &[crate::Seg::key("b c")])
        .unwrap()
        .unwrap();
    assert_eq!(found.syntax().text(), "3");
    assert!(
        crate::ast::get(&t, &[crate::Seg::key("zzz")])
            .unwrap()
            .is_none()
    );
}

#[test]
fn value_keyed_lookup_lives_in_the_value_module() {
    use crate::ast::{AstNode, Stream};
    let t = tree("1: a\n'1': b\n1: c\n");
    let root = Stream::cast(t.root().clone())
        .unwrap()
        .documents()
        .next()
        .unwrap()
        .root_node()
        .unwrap();
    let map = root.as_mapping().unwrap();
    assert!(matches!(
        value::get_entry(map, &Value::Integer(1)),
        Err(LookupError::Ambiguous { .. })
    ));
    let (_, v) = value::get_entry(map, &s("1")).unwrap().unwrap();
    assert_eq!(v.unwrap().syntax().text(), "b");
    let keys = value::entry_keys(map);
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[1].as_ref().unwrap(), &s("1"));
}

#[test]
fn value_parse_reports_the_stage_that_failed() {
    let value = Value::parse("a: 1\nb: [x, y]\n").unwrap();
    assert_eq!(value.get("a").unwrap().unwrap().as_i64(), Some(1));
    match Value::parse("a: [").unwrap_err() {
        Error::Parse(e) => assert_eq!(e.kind, ParseErrorKind::Syntax),
        other => panic!("{other:?}"),
    }
    match Value::parse("a: *nope\n").unwrap_err() {
        Error::Value(e) => assert_eq!(e.kind, crate::ValueErrorKind::UndefinedAlias),
        other => panic!("{other:?}"),
    }
    let err = Value::parse("a: [").unwrap_err();
    assert!(err.to_string().contains("at byte"), "{err}");
}

#[test]
fn value_parse_with_takes_both_option_structs() {
    let deep = "[".repeat(10) + &"]".repeat(10);
    let shallow = ParseOptions::default().with_max_depth(5);
    assert!(matches!(
        Value::parse_with(&deep, &shallow, &DecodeOptions::default()),
        Err(Error::Parse(e)) if matches!(e.kind, ParseErrorKind::DepthLimit { max_depth: 5 })
    ));
    let big = "n: 99999999999999999999\n";
    assert!(matches!(
        Value::parse_with(big, &ParseOptions::default(), &DecodeOptions::default()),
        Err(Error::Value(_))
    ));
    let lenient = DecodeOptions {
        big_numbers: crate::BigNumbers::Str,
        ..DecodeOptions::default()
    };
    let v = Value::parse_with(big, &ParseOptions::default(), &lenient).unwrap();
    assert_eq!(
        v.get("n").unwrap().unwrap().as_str(),
        Some("99999999999999999999")
    );
}

#[test]
fn typed_accessors_read_through_anchors_only() {
    let v =
        Value::parse("a: &x 1\nb: 1.5\nc: yes\nd: true\ne: ~\nf: s\ng: [1]\nh: {k: v}\n").unwrap();

    assert_eq!(v.get("a").unwrap().unwrap().as_i64(), Some(1));
    assert_eq!(v.get("a").unwrap().unwrap().as_u64(), Some(1));
    assert_eq!(v.get("a").unwrap().unwrap().as_f64(), None);
    assert_eq!(v.get("b").unwrap().unwrap().as_f64(), Some(1.5));
    assert_eq!(v.get("c").unwrap().unwrap().as_str(), Some("yes"));
    assert_eq!(v.get("d").unwrap().unwrap().as_bool(), Some(true));
    assert!(v.get("e").unwrap().unwrap().is_null());
    assert_eq!(v.get("f").unwrap().unwrap().as_str(), Some("s"));
    assert_eq!(v.get("g").unwrap().unwrap().as_array().unwrap().len(), 1);
    assert_eq!(v.get("h").unwrap().unwrap().as_object().unwrap().len(), 1);
    assert_eq!(v.get("g").unwrap().unwrap().as_object(), None);
    assert_eq!(v.get("f").unwrap().unwrap().as_array(), None);
    let anchored = Value::Anchored("x".into(), Box::new(Value::Integer(7)));
    assert_eq!(anchored.as_i64(), Some(7));
    assert_eq!(anchored.as_u64(), Some(7));
    let tagged = Value::Tagged("!t".into(), Box::new(Value::Integer(7)));
    assert_eq!(tagged.as_i64(), None);
    assert!(!tagged.is_null());
}

#[test]
fn as_u64_rejects_negative_integers() {
    let v = Value::parse("n: -1\n").unwrap();
    assert_eq!(v.get("n").unwrap().unwrap().as_i64(), Some(-1));
    assert_eq!(v.get("n").unwrap().unwrap().as_u64(), None);
}

#[test]
fn get_get_key_get_index_and_get_path() {
    let v = Value::Object(vec![
        ("a".into(), Value::Array(vec![10.into(), 20.into()])),
        (Value::Integer(1), "int key".into()),
        ("dup".into(), 1.into()),
        ("dup".into(), 2.into()),
    ]);
    assert_eq!(
        v.get("a").unwrap().unwrap().get_index(1),
        Some(&Value::Integer(20))
    );
    assert_eq!(v.get("a").unwrap().unwrap().get_index(2), None);

    assert!(matches!(
        v.get("1"),
        Err(crate::PathError::KeyTypeMismatch(_))
    ));
    assert_eq!(v.get_key(&Value::Integer(1)).unwrap(), Some(&s("int key")));
    assert_eq!(v.get("nope").unwrap(), None);
    let Err(crate::PathError::AmbiguousKey(err)) = v.get("dup") else {
        panic!("ambiguous")
    };
    assert_eq!((err.first.index, err.second.index), (Some(2), Some(3)));

    assert_eq!(v.get_path(&[]), Ok(Some(&v)));
    assert_eq!(
        v.get_path(&[Seg::key("a"), Seg::Index(0)]),
        Ok(Some(&Value::Integer(10)))
    );

    assert_eq!(v.get_path(&[Seg::Index(3)]), Ok(Some(&Value::Integer(2))));
    assert_eq!(v.get_path(&[Seg::Index(1)]), Ok(Some(&s("int key"))));
    assert_eq!(v.get_path(&[Seg::key("a"), Seg::key("x")]), Ok(None));
    assert!(
        v.get_path(&[Seg::Document(0), Seg::key("a")])
            .unwrap()
            .is_some()
    );

    assert!(matches!(
        v.get_path(&[Seg::Document(1)]),
        Err(crate::PathError::InvalidInput(_))
    ));

    let nested = Value::Object(vec![("o".into(), v.clone())]);
    let err = nested
        .get_path(&[Seg::key("o"), Seg::key("dup")])
        .unwrap_err();
    let crate::PathError::AmbiguousKey(err) = err else {
        panic!("ambiguous")
    };
    assert_eq!(describe_buf(&err.path), "$.\"o\"");

    let tagged = Value::Tagged("!t".into(), Box::new(v));
    assert!(tagged.get_path(&[Seg::key("a")]).unwrap().is_some());
}

#[test]
fn value_displays_in_flow_style() {
    let v = Value::parse("a: 1\nb: [x, 'y z']\n").unwrap();
    assert_eq!(v.to_string(), "{a: 1, b: [x, y z]}");
    assert_eq!(Value::Null.to_string(), "null");
}

#[test]
fn value_error_has_the_shared_shape() {
    let text = "a: 1\nb: *x\n";
    let err = Value::from_tree(&tree(text)).unwrap_err();
    assert_eq!(u32::from(err.offset), 8);
    assert_eq!(err.text_range().map(|r| u32::from(r.end())), Some(10));
    assert_eq!(err.line_col(text), (2, 3));
    assert_eq!(err.to_string(), format!("{} at byte 8", err.message));
}

#[test]
fn parse_error_text_range_is_the_word_at_the_offset() {
    let text = "a: 1\n- b\n";
    let err = crate::parse(text).unwrap_err();
    let range = err.text_range(text);
    assert_eq!(range.start(), err.offset);
    assert!(range.end() > range.start());
    assert!(usize::from(range.end()) <= text.len());

    let err = crate::parse("a: [").unwrap_err();
    let range = err.text_range("a: [");
    assert!(usize::from(range.start()) <= 4);
}

#[test]
fn syntax_kind_helpers() {
    assert!(SyntaxKind::COMMENT.is_comment());
    assert!(!SyntaxKind::WHITESPACE.is_comment());
    for kind in [
        SyntaxKind::SCALAR,
        SyntaxKind::NULL_SCALAR,
        SyntaxKind::ALIAS_NODE,
        SyntaxKind::BLOCK_MAPPING,
        SyntaxKind::FLOW_MAPPING,
        SyntaxKind::BLOCK_SEQUENCE,
        SyntaxKind::FLOW_SEQUENCE,
    ] {
        assert!(kind.is_value(), "{kind:?}");
    }
    for kind in [
        SyntaxKind::DOCUMENT,
        SyntaxKind::STREAM,
        SyntaxKind::BLOCK_MAPPING_ENTRY,
        SyntaxKind::COMMENT,
    ] {
        assert!(!kind.is_value(), "{kind:?}");
    }
}

#[test]
fn shapes_and_value_order_live_in_the_value_module() {
    let t = tree("a: &x 1\nb: *x\nc: *gone\n");
    let shapes = value::document_shapes(&t).unwrap();
    assert_eq!(
        shapes[0].get("c").unwrap(),
        Some(&Value::Alias("gone".into()))
    );
    assert!(Value::from_tree(&t).is_err());
    use std::cmp::Ordering;
    assert_eq!(value::compare_values(&1.into(), &2.into()), Ordering::Less);
    assert_eq!(
        value::compare_values(&"b".into(), &"a".into()),
        Ordering::Greater
    );
}

#[test]
fn set_replaces_keeps_comments_and_spelling() {
    let mut t = tree("a:\n  port: 80   # http\n  name: web\n");
    edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("port")],
        "0x1F90",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("name")],
        "\"web 2\"",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a:\n  port: 0x1F90   # http\n  name: \"web 2\"\n");
    let v = Value::from_tree(&t).unwrap();
    assert_eq!(
        v.get_path(&[Seg::key("a"), Seg::key("port")]),
        Ok(Some(&Value::Integer(0x1F90)))
    );
}

#[test]
fn set_upserts_a_key_and_appends_at_the_length() {
    let mut t = tree("a: 1\nl: [x]\nb:\n  - p\n");
    edit::set(
        &mut t,
        &[Seg::key("z")],
        "9",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(
        &mut t,
        &[Seg::key("l"), Seg::Index(1)],
        "y",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(
        &mut t,
        &[Seg::key("b"), Seg::Index(1)],
        "q",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 1\nl: [x, y]\nb:\n  - p\n  - q\nz: 9\n");

    let err = edit::set(
        &mut t,
        &[Seg::key("l"), Seg::Index(5)],
        "w",
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, EditError::IndexOutOfRange(_)), "{err}");
    let err = edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("deeper"), Seg::key("x")],
        "w",
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();

    assert!(matches!(err, EditError::WrongKind(_)), "{err}");
    assert_eq!(
        err.to_string(),
        "$.\"a\": expected a mapping, found a scalar"
    );
    assert_eq!(t.emit(), "a: 1\nl: [x, y]\nb:\n  - p\n  - q\nz: 9\n");
}

#[test]
fn set_the_root_and_a_document_of_a_stream() {
    let mut t = tree("a: 1\n---\nb: 2\n");
    edit::set(
        &mut t,
        &[Seg::Document(1), Seg::key("b")],
        "20",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(&mut t, &[], "{a: 10}", &crate::LayoutOptions::default()).unwrap();
    assert_eq!(t.emit(), "{a: 10}\n---\nb: 20\n");
    let mut t = tree("# only a comment\n");
    edit::set(
        &mut t,
        &[Seg::Document(0)],
        "x: 1",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        Value::from_tree(&t).unwrap().get("x").unwrap(),
        Some(&Value::Integer(1))
    );
}

#[test]
fn set_with_multi_line_text_is_indented_to_fit() {
    let mut t = tree("a:\n  b: 1\n  c: 2\n");
    edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("b")],
        "x: 1\ny:\n  - 2\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a:\n  b:\n    x: 1\n    y:\n      - 2\n  c: 2\n");
    let mut t = tree("a:\n  b: 1\n");
    edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("b")],
        "|\n  line one\n  line two\n",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    let v = Value::from_tree(&t).unwrap();
    assert_eq!(
        v.get_path(&[Seg::key("a"), Seg::key("b")])
            .unwrap()
            .unwrap()
            .as_str(),
        Some("line one\nline two\n")
    );
    let mut t = tree("- a\n- b\n");
    edit::set(
        &mut t,
        &[Seg::Index(0)],
        "k: 1\nm: 2",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "- k: 1\n  m: 2\n- b\n");
}

#[test]
fn set_keeps_flow_text_and_anchors_it_brings() {
    let mut t = tree("a: 1\nb: 2\n");
    edit::set(
        &mut t,
        &[Seg::key("a")],
        "&x [1,2]",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(
        &mut t,
        &[Seg::key("b")],
        "*x",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: &x [1,2]\nb: *x\n");
    assert_eq!(
        Value::from_tree(&t).unwrap().get("b").unwrap(),
        Some(&Value::Array(vec![1.into(), 2.into()]))
    );
}

#[test]
fn set_refuses_text_that_is_not_one_node() {
    let mut t = tree("a: 1\n");
    for bad in [
        "",
        "   \n",
        "a: [",
        "x\n---\ny\n",
        "# c\nx",
        "x # c",
        "%YAML 1.2\n---\nx",
    ] {
        let err = edit::set(
            &mut t,
            &[Seg::key("a")],
            bad,
            &crate::LayoutOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{bad:?}: {err}");
        assert_eq!(t.emit(), "a: 1\n", "{bad:?}");
    }
}

#[test]
fn set_value_lays_out_like_the_document() {
    let mut t = tree("a:\n    port: 80   # http\n");
    edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("port")],
        &Value::Integer(8080),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("tags")],
        &Value::Array(vec!["x".into()]),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        t.emit(),
        "a:\n    port: 8080   # http\n    tags:\n        - x\n"
    );
}

#[test]
fn set_with_and_set_value_with_take_layout_options() {
    let wide = LayoutOptions::default().with_indent(4);
    let mut t = tree("a: 1\n");
    edit::set(
        &mut t,
        &[Seg::key("b")],
        &Value::Object(vec![("c".into(), 1.into())]),
        &wide,
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 1\nb:\n    c: 1\n");
    edit::set(&mut t, &[Seg::key("d")], "{e: 1}", &wide).unwrap();
    assert_eq!(t.emit(), "a: 1\nb:\n    c: 1\nd: {e: 1}\n");
    let zero = LayoutOptions::default().with_indent(0);
    assert!(matches!(
        edit::set(&mut t, &[Seg::key("a")], "2", &zero),
        Err(EditError::Layout(_))
    ));
    assert!(matches!(
        edit::set(&mut t, &[Seg::key("a")], &Value::Null, &zero),
        Err(EditError::Layout(_))
    ));
}

#[test]
fn a_repeated_key_on_the_path_is_ambiguous_and_an_index_reaches_it() {
    let mut t = tree("k: 1\nk: 2\n");
    let err = edit::set(
        &mut t,
        &[Seg::key("k")],
        "9",
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, EditError::AmbiguousKey(_)));
    edit::set(
        &mut t,
        &[Seg::Index(1)],
        "9",
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "k: 1\nk: 9\n");
}

#[test]
fn insert_member_text_and_value_at_a_position() {
    let mut t = tree("a: 1\nc: 3\n");
    edit::insert_member(
        &mut t,
        &[],
        "b",
        "0b10",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::insert_member(
        &mut t,
        &[],
        "z",
        "'z'",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::insert_member(
        &mut t,
        &[],
        Value::Integer(7),
        &Value::from("seven"),
        Some(0),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "7: seven\na: 1\nb: 0b10\nc: 3\nz: 'z'\n");
    let err = edit::insert_member(
        &mut t,
        &[],
        "a",
        "1",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, EditError::KeyExists(_)));
    let err = edit::insert_member(
        &mut t,
        &[],
        Value::Integer(7),
        &Value::Null,
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, EditError::KeyExists(_)), "{err}");
    let err = edit::insert_member(
        &mut t,
        &[],
        "q",
        "1",
        Some(99),
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            EditError::IndexOutOfRange(crate::IndexOutOfRange { .. })
        ),
        "{err}"
    );
    let err = edit::insert_member(
        &mut t,
        &[Seg::key("a")],
        "q",
        "1",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, EditError::WrongKind(crate::WrongKind { .. })),
        "{err}"
    );
}

#[test]
fn insert_member_into_nested_flow_and_with_layout() {
    let mut t = tree("a: {x: 1}\nb:\n  y: 2\n");
    edit::insert_member(
        &mut t,
        &[Seg::key("a")],
        "w",
        "[1, 2]",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::insert_member(
        &mut t,
        &[Seg::key("b")],
        "z",
        "{k: v}",
        None,
        &LayoutOptions::default().with_indent(4),
    )
    .unwrap();
    edit::insert_member(
        &mut t,
        &[Seg::key("b")],
        "n",
        &Value::Object(vec![("m".into(), 1.into())]),
        None,
        &LayoutOptions::default().with_indent(4),
    )
    .unwrap();
    assert_eq!(
        t.emit(),
        "a: {x: 1, w: [1, 2]}\nb:\n  y: 2\n  z: {k: v}\n  'n':\n      m: 1\n"
    );
}

#[test]
fn insert_element_text_and_value() {
    let mut t = tree("l:\n  - a\n  - c\n");
    edit::insert_element(
        &mut t,
        &[Seg::key("l")],
        "'b'",
        Some(1),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::insert_element(
        &mut t,
        &[Seg::key("l")],
        &Value::Integer(4),
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::insert_element(
        &mut t,
        &[Seg::key("l")],
        "k: 1\nm: 2",
        Some(0),
        &LayoutOptions::default(),
    )
    .unwrap();
    edit::insert_element(
        &mut t,
        &[Seg::key("l")],
        &Value::Null,
        Some(0),
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        t.emit(),
        "l:\n  - null\n  - k: 1\n    m: 2\n  - a\n  - 'b'\n  - c\n  - 4\n"
    );
    let err =
        edit::insert_element(&mut t, &[], "x", None, &crate::LayoutOptions::default()).unwrap_err();
    assert!(
        matches!(err, EditError::WrongKind(crate::WrongKind { .. })),
        "{err}"
    );
    let err = edit::insert_element(
        &mut t,
        &[Seg::key("l")],
        "x",
        Some(99),
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            EditError::IndexOutOfRange(crate::IndexOutOfRange { .. })
        ),
        "{err}"
    );
}

#[test]
fn remove_members_elements_and_the_root_is_refused() {
    let mut t = tree("a: 1\nb: 2\nc: [x, y]\nd:\n  - p\n");
    edit::remove(&mut t, &[Seg::key("b")]).unwrap();
    edit::remove(&mut t, &[Seg::key("c"), Seg::Index(0)]).unwrap();
    edit::remove(&mut t, &[Seg::key("d"), Seg::Index(0)]).unwrap();
    assert_eq!(t.emit(), "a: 1\nc: [y]\nd: []\n");
    assert_eq!(edit::remove(&mut t, &[]), Err(EditError::RemoveRoot));
    assert_eq!(
        edit::remove(&mut t, &[Seg::Document(0)]),
        Err(EditError::RemoveRoot)
    );
    let err = edit::remove(&mut t, &[Seg::key("nope")]).unwrap_err();
    assert!(matches!(err, EditError::NotFound(_)), "{err}");
    assert!(err.to_string().contains("nope"), "{err}");
}

#[test]
fn move_member_element_and_between_collections() {
    let mut t = tree("a: 1 # one\nb: 2\nc: 3\n");
    edit::move_member(&mut t, &[Seg::key("c")], 0).unwrap();
    assert_eq!(t.emit(), "c: 3\na: 1 # one\nb: 2\n");
    let mut t = tree("- a\n- b\n- c\n");
    edit::move_element(&mut t, &[Seg::Index(0)], 2).unwrap();
    assert_eq!(t.emit(), "- b\n- c\n- a\n");
    let err = edit::move_member(&mut t, &[Seg::Index(0)], 1).unwrap_err();
    assert!(
        matches!(err, EditError::WrongKind(crate::WrongKind { .. })),
        "{err}"
    );
    let mut t = tree("a:\n  x: 1\n  y: 2\nb:\n  z: 3\n");
    edit::move_entry_to(
        &mut t,
        &[Seg::key("a"), Seg::key("y")],
        &[Seg::key("b")],
        0,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a:\n  x: 1\nb:\n  y: 2\n  z: 3\n");
    edit::move_entry_to(
        &mut t,
        &[Seg::key("b"), Seg::key("z")],
        &[Seg::key("a")],
        1,
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a:\n  x: 1\n  z: 3\nb:\n  y: 2\n");
    let err = edit::move_entry_to(
        &mut t,
        &[Seg::key("a"), Seg::key("x")],
        &[Seg::key("nope")],
        0,
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, EditError::NotFound(_)), "{err}");
}

#[test]
fn reorder_and_sort_members() {
    let mut t = tree("c: 3\na: 1\nb: 2\n");
    edit::reorder_entries(&mut t, &[], &[1, 2, 0]).unwrap();
    assert_eq!(t.emit(), "a: 1\nb: 2\nc: 3\n");
    edit::sort_members(&mut t, &[], SortOrder::Descending).unwrap();
    assert_eq!(t.emit(), "c: 3\nb: 2\na: 1\n");
    edit::sort_members_by(&mut t, &[], |x, y| {
        value::compare_values(&x.value, &y.value)
    })
    .unwrap();
    assert_eq!(t.emit(), "a: 1\nb: 2\nc: 3\n");
}

#[test]
fn rename_key_by_path() {
    let mut t = tree("old: 1 # kept\nother: 2\n");
    edit::rename_key(&mut t, &[Seg::key("old")], "new").unwrap();
    assert_eq!(t.emit(), "new: 1 # kept\nother: 2\n");
    let err = edit::rename_key(&mut t, &[Seg::key("new")], "other").unwrap_err();
    assert!(matches!(err, EditError::KeyExists(_)), "{err}");
    edit::rename_key(&mut t, &[Seg::key("other")], Value::Integer(5)).unwrap();
    assert_eq!(t.emit(), "new: 1 # kept\n5: 2\n");
    let err = edit::rename_key(&mut t, &[], "x").unwrap_err();
    assert!(
        matches!(err, EditError::WrongKind(crate::WrongKind { .. })),
        "{err}"
    );
}

#[test]
fn anchors_and_styles_by_path() {
    let mut t = tree("a: 1\nb: hello\nc: {x: 1, y: [2, 3]}\n");
    edit::set_anchor(&mut t, &[Seg::key("a")], "one").unwrap();
    edit::set_scalar_style(&mut t, &[Seg::key("b")], ScalarStyle::DoubleQuoted).unwrap();
    edit::set_collection_style(
        &mut t,
        &[Seg::key("c")],
        CollectionStyle::Block,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        t.emit(),
        "a: &one 1\nb: \"hello\"\nc:\n  x: 1\n  y: [2, 3]\n"
    );
    edit::remove_anchor(&mut t, &[Seg::key("a")]).unwrap();
    edit::set_collection_style(
        &mut t,
        &[Seg::key("c")],
        CollectionStyle::Flow,
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 1\nb: \"hello\"\nc: {x: 1, y: [2, 3]}\n");
    let err = edit::set_anchor(&mut t, &[Seg::key("nope")], "x").unwrap_err();
    assert!(matches!(err, EditError::NotFound(_)), "{err}");
}

#[test]
fn value_placement_by_path() {
    let mut t = tree("a: v # c\n");
    assert_eq!(
        edit::value_placement(&t, &[Seg::key("a")]).unwrap(),
        Some(ValuePlacement::SameLine)
    );
    edit::set_value_placement(
        &mut t,
        &[Seg::key("a")],
        ValuePlacement::NextLine,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a:\n  v # c\n");
    edit::set_value_placement(
        &mut t,
        &[Seg::key("a")],
        ValuePlacement::SameLine,
        &LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: v # c\n");
}

#[test]
fn comments_by_path() {
    let mut t = tree("a: 1\nb:\n  c: 2\nl:\n  - x\n");
    edit::set_leading_comment(&mut t, &[Seg::key("b")], "about b").unwrap();
    edit::set_trailing_comment(&mut t, &[Seg::key("a")], "the first").unwrap();
    edit::set_key_comment(&mut t, &[Seg::key("b")], "key side").unwrap();
    edit::set_trailing_comment(&mut t, &[Seg::key("l"), Seg::Index(0)], "item").unwrap();
    assert_eq!(
        t.emit(),
        "a: 1 # the first\n# about b\nb: # key side\n  c: 2\nl:\n  - x # item\n"
    );

    let err = edit::set_trailing_comment(&mut t, &[Seg::key("b")], "no").unwrap_err();
    match err {
        EditError::Comment(e) => assert_eq!(
            e.kind,
            crate::ast::CommentErrorKind::NoSlot {
                instead: Some(CommentSlot::Key)
            }
        ),
        other => panic!("{other:?}"),
    }
    edit::remove_leading_comment(&mut t, &[Seg::key("b")]).unwrap();
    edit::remove_key_comment(&mut t, &[Seg::key("b")]).unwrap();
    edit::remove_trailing_comment(&mut t, &[Seg::key("a")]).unwrap();
    edit::remove_trailing_comment(&mut t, &[Seg::key("l"), Seg::Index(0)]).unwrap();
    assert_eq!(t.emit(), "a: 1\nb:\n  c: 2\nl:\n  - x\n");

    let err = edit::set_leading_comment(&mut t, &[], "root").unwrap_err();
    assert!(matches!(err, EditError::Comment(_)), "{err}");
    edit::remove_leading_comment(&mut t, &[]).unwrap();
    assert_eq!(t.emit(), "a: 1\nb:\n  c: 2\nl:\n  - x\n");

    let mut s = crate::parse("hello\n").unwrap();
    edit::set_leading_comment(&mut s, &[], "root").unwrap();
    assert_eq!(
        ast::leading_comment(&s, &[]).unwrap().as_deref(),
        Some("root")
    );
    assert_eq!(s.emit(), "# root\nhello\n");
    edit::remove_leading_comment(&mut s, &[]).unwrap();
    assert_eq!(s.emit(), "hello\n");

    let err = edit::set_trailing_comment(&mut t, &[], "x").unwrap_err();
    assert!(matches!(err, EditError::Comment(_)), "{err}");
    edit::remove_trailing_comment(&mut t, &[]).unwrap();
}

#[test]
fn newline_option_in_the_builder() {
    let v = Value::parse("a: [1, 2]\nb: {c: d}\n").unwrap();
    let crlf = LayoutOptions::default().with_newline(Newline::CrLf);
    assert_eq!(
        v.to_yaml_string_with(&crlf).unwrap(),
        "a:\r\n  - 1\r\n  - 2\r\nb:\r\n  c: d\r\n"
    );
    assert_eq!(
        v.build_with(&crlf).unwrap().emit(),
        v.to_yaml_string_with(&crlf).unwrap()
    );
    let lf = LayoutOptions::default().with_newline(Newline::Lf);
    assert_eq!(
        v.to_yaml_string_with(&lf).unwrap(),
        v.to_yaml_string().unwrap()
    );
    let multi = Value::to_multi_string_with(&[1.into(), 2.into()], &crlf).unwrap();
    assert_eq!(multi, "1\r\n---\r\n2\r\n");
    assert_eq!(Newline::CrLf.as_str(), "\r\n");
    assert_eq!(Newline::Lf.as_str(), "\n");
}

#[test]
fn newline_option_in_edits_overrides_the_document() {
    let mut t = tree("a: 1\nb:\n  c: 2\n");
    let crlf = LayoutOptions::default().with_newline(Newline::CrLf);
    edit::set(
        &mut t,
        &[Seg::key("d")],
        &Value::Object(vec![("e".into(), 1.into())]),
        &crlf,
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 1\nb:\n  c: 2\nd:\r\n  e: 1\r\n");

    let mut t = tree("a: 1\r\n");
    edit::set(
        &mut t,
        &[Seg::key("d")],
        &Value::Object(vec![("e".into(), 1.into())]),
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "a: 1\r\nd:\r\n  e: 1\r\n");
}

#[test]
fn the_shared_names_are_exported_at_the_root() {
    let _: Option<crate::EditError> = None;
    let _: Option<crate::Seg> = None;
    let _: Option<crate::ParseOptions> = None;
    let _: Option<crate::LayoutOptions> = None;
    let _: Option<crate::DecodeOptions> = None;
    let _: Option<crate::Value> = None;
    let _: Option<crate::Error> = None;
}

#[test]
fn tree_and_value_key_rules_agree() {
    let keys = [
        "a",
        "1",
        "1.5",
        "0x1",
        "true",
        "null",
        "~",
        "",
        "x y",
        "'1'",
        "\"1\"",
        "'a'",
        "\"a\\tb\"",
        "!!str 1",
        "!!str",
        "!!str true",
        "!!int 1",
        "!!int '1'",
        "!!float 1",
        "! 1",
        "! a",
        "!custom a",
        "!!map a",
        "!<tag:yaml.org,2002:str> 1",
        "&k 1",
        "&k a",
        "&k !!str",
        "|\n  1\n",
        ">\n  a\n  b\n",
        "99999999999999999999",
        "!!str 99999999999999999999",
        "!undefined!x a",
    ];
    let probes = [
        "a", "1", "1.5", "0x1", "true", "null", "~", "", "x y", "a\tb", "a b\n", "1\n",
    ];
    let mut checked = 0;
    for key in keys {
        for src in [
            format!("? {}\n: v\nz: w\n", key.replace('\n', "\n  ")),
            format!(
                "%TAG !e! tag:e,2000:\n--- {{ ? {}: v, z: w }}\n",
                key.replace('\n', " ")
            ),
            format!("{key} : v\nz: w\n"),
            "a: &k kk\nz: &n 1\n*k : v\n? *n\n: w\n".to_string(),
            "&p !!str : v\n? *p\n: w\n".to_string(),
        ] {
            let Ok(tree) = crate::parse(&src) else {
                continue;
            };
            let value = Value::from_tree(&tree);
            for probe in probes {
                let by_tree = crate::ast::get(&tree, &[Seg::key(probe)]);
                let by_value = value.as_ref().map(|v| v.get_path(&[Seg::key(probe)]));
                match (&by_tree, &by_value) {
                    (Ok(t), Ok(Ok(v))) => {
                        assert_eq!(t.is_some(), v.is_some(), "{src:?} probed with {probe:?}")
                    }
                    (Err(_), Ok(Err(_))) => {}

                    (_, Err(_)) => {}
                    other => panic!("{src:?} probed with {probe:?}: {other:?}"),
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 500);
}

#[test]
fn edit_errors_name_the_path_the_edit_was_asked_for() {
    let mut tree = tree("a:\n  b: 1\n  c: [1]\n");
    let err = edit::insert_member(
        &mut tree,
        &[Seg::key("a")],
        "k",
        "1",
        Some(9),
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    match &err {
        EditError::IndexOutOfRange(crate::IndexOutOfRange {
            path, index, len, ..
        }) => {
            assert_eq!(
                (path, *index, *len),
                (&vec![SegBuf::from("a")], 9, 2),
                "{err}"
            );
        }
        other => panic!("{other:?}"),
    }
    let err = edit::insert_member(
        &mut tree,
        &[Seg::key("a"), Seg::key("c")],
        "k",
        "1",
        None,
        &crate::LayoutOptions::default(),
    )
    .unwrap_err();
    match &err {
        EditError::WrongKind(crate::WrongKind { path, expected, .. }) => {
            assert_eq!(
                (path, *expected),
                (
                    &vec![SegBuf::from("a"), SegBuf::from("c")],
                    &[crate::NodeKind::Mapping][..]
                ),
                "{err}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn comment_readers_mirror_the_writers() {
    let mut t = tree("a: 1\nb:\n  c: 2\n");
    edit::set_leading_comment(&mut t, &[Seg::key("a")], "about a").unwrap();
    edit::set_trailing_comment(&mut t, &[Seg::key("a")], "one").unwrap();
    edit::set_value_placement(
        &mut t,
        &[Seg::key("b")],
        ValuePlacement::NextLine,
        &crate::LayoutOptions::default(),
    )
    .unwrap();
    edit::set_key_comment(&mut t, &[Seg::key("b")], "about b").unwrap();
    assert_eq!(
        ast::leading_comment(&t, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("about a")
    );
    assert_eq!(
        ast::trailing_comment(&t, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("one")
    );
    assert_eq!(
        ast::key_comment(&t, &[Seg::key("b")]).unwrap().as_deref(),
        Some("about b")
    );
    assert_eq!(ast::key_comment(&t, &[Seg::key("a")]).unwrap(), None);
    assert!(
        ast::leading_comment(&t, &[Seg::key("zz")])
            .unwrap_err()
            .is_not_found()
    );
    edit::remove_leading_comment(&mut t, &[Seg::key("a")]).unwrap();
    assert_eq!(ast::leading_comment(&t, &[Seg::key("a")]).unwrap(), None);

    let _: crate::CommentSlot = crate::CommentSlot::Leading;
    let refused: Result<(), EditError> =
        edit::set_trailing_comment(&mut t, &[Seg::key("b"), Seg::key("c")], "x\ny");
    assert!(matches!(
        refused,
        Err(EditError::Comment(crate::CommentError { .. }))
    ));
}

#[test]
fn root_accessor_decode_builders_and_line_col() {
    let t = tree("a: 1\n---\nb: 2\n");
    assert_eq!(ast::root(&t).len(), 2);
    assert_eq!(ast::stream(&t).len(), 2);
    let options = crate::DecodeOptions::default()
        .with_duplicate_keys(crate::DuplicateKeys::Error)
        .with_big_numbers(crate::BigNumbers::Str)
        .with_expand_aliases(false)
        .with_max_alias_depth(2)
        .with_max_expanded_nodes(10)
        .with_merge_keys(crate::MergeKeys::default())
        .with_unknown_tags(crate::UnknownTags::Ignore)
        .with_tag_mismatch(crate::TagMismatch::Keep);
    assert_eq!(options.duplicate_keys, crate::DuplicateKeys::Error);
    assert!(!options.expand_aliases);
    assert_eq!(
        (options.max_alias_depth, options.max_expanded_nodes),
        (2, 10)
    );
    assert_eq!(crate::line_col(5u32.into(), "ab\ncd\nef"), (2, 2));
}

#[test]
fn the_comment_above_the_first_entry_has_one_owner() {
    let text = "# c1\nb1: 1\n---\n# c2\nb: 2\n";
    let t = crate::parse(text).unwrap();
    assert_eq!(
        ast::leading_comment(&t, &[Seg::key("b1")])
            .unwrap()
            .as_deref(),
        Some("c1")
    );
    assert_eq!(ast::leading_comment(&t, &[]).unwrap().as_deref(), None);

    let t = crate::parse("# c\n- a\n").unwrap();
    assert_eq!(
        ast::leading_comment(&t, &[Seg::Index(0)])
            .unwrap()
            .as_deref(),
        Some("c")
    );
    assert_eq!(ast::leading_comment(&t, &[]).unwrap().as_deref(), None);

    let t = crate::parse("# c\n{a: 1}\n").unwrap();
    assert_eq!(ast::leading_comment(&t, &[]).unwrap().as_deref(), Some("c"));

    let t = crate::parse("---\n# c\na: 1\n").unwrap();
    assert_eq!(
        ast::leading_comment(&t, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("c")
    );
    assert_eq!(ast::leading_comment(&t, &[]).unwrap().as_deref(), None);
}

#[test]
fn comment_readers_fail_for_an_item_that_does_not_resolve() {
    let t = crate::parse("a: 1\nb: [1]\nk: 1\nk: 2\n").unwrap();
    let readers = [
        ast::leading_comment,
        ast::trailing_comment,
        ast::key_comment,
    ];
    for read in readers {
        let e = read(&t, &[Seg::key("zz")]).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");

        assert!(
            read(&t, &[Seg::key("a"), Seg::key("x")])
                .unwrap_err()
                .is_not_found()
        );

        assert!(
            read(&t, &[Seg::key("b"), Seg::Index(9)])
                .unwrap_err()
                .is_not_found()
        );

        assert!(!read(&t, &[Seg::key("k")]).unwrap_err().is_not_found());

        assert_eq!(read(&t, &[Seg::key("a")]).unwrap(), None);
    }
}
