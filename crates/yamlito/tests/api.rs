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

#[test]
fn public_modules_parse_options_and_value_writing_end_to_end() {
    use yamlito::ast::{self, AstNode};
    use yamlito::value::{DecodeOptions, UnknownTags};
    use yamlito::{BigNumbers, ParseOptions, Value, debug, parse_with, quoting};

    let shallow = ParseOptions::default().with_max_depth(2);
    assert!(parse_with("a: [[[1]]]\n", &shallow).is_err());
    let src = "a: &x 1\nb: *x\nc: [yes, 0755, 1:30]\nd: !custom v\n";
    let tree = parse_with(src, &ParseOptions::default()).unwrap();
    assert_eq!(tree.emit(), src);

    let opts = DecodeOptions::default()
        .with_duplicate_keys(yamlito::DuplicateKeys::Error)
        .with_big_numbers(BigNumbers::Str)
        .with_expand_aliases(true)
        .with_max_alias_depth(4)
        .with_max_expanded_nodes(100)
        .with_merge_keys(yamlito::MergeKeys::Refuse)
        .with_unknown_tags(UnknownTags::Keep)
        .with_tag_mismatch(yamlito::TagMismatch::Keep);
    let value = Value::from_tree_with(&tree, &opts).unwrap();
    assert_eq!(value.get("b").unwrap().unwrap().as_i64(), Some(1));
    let value2 = Value::parse_with(src, &ParseOptions::default(), &opts).unwrap();
    assert_eq!(value2.get("a").unwrap().unwrap().as_i64(), Some(1));

    assert_eq!(
        yamlito::ast::children(&tree, &[]).unwrap(),
        yamlito::Children::Paths(vec![
            vec![yamlito::SegBuf::from("a")],
            vec![yamlito::SegBuf::from("b")],
            vec![yamlito::SegBuf::from("c")],
            vec![yamlito::SegBuf::from("d")]
        ])
    );
    assert!(
        ast::get(&tree, &[yamlito::Seg::key("a")])
            .unwrap()
            .is_some()
    );
    assert!(ast::duplicates(&tree).is_empty());
    let _ = ast::trivia_before(&tree, &[yamlito::Seg::key("a")]).unwrap();
    assert!(
        ast::leading_comment(&tree, &[yamlito::Seg::key("a")])
            .unwrap()
            .is_none()
    );
    let root_node = yamlito::ast::root(&tree);
    assert!(!root_node.syntax().text().is_empty());

    let dumped = debug::cst_string(&tree);
    assert!(dumped.contains("STREAM"));
    let ast_dump = debug::ast_string(&tree);
    assert!(ast_dump.contains("Stream"));

    let rendered = value.to_yaml_string().unwrap();
    assert_eq!(
        Value::parse(&rendered)
            .unwrap()
            .get("a")
            .unwrap()
            .unwrap()
            .as_i64(),
        Some(1)
    );
    let built = value.build().unwrap();
    assert_eq!(built.emit(), rendered);

    assert_eq!(quoting::as_double_quoted("a\nb"), "\"a\\nb\"");
    assert_eq!(quoting::as_single_quoted("x").as_deref(), Some("'x'"));
    assert!(quoting::is_plain_safe("plain"));
    assert!(quoting::is_yaml_1_1_hazard("yes"));
    assert_eq!(quoting::as_yaml_1_1_bool("yes"), Some(true));
    assert!(quoting::is_yaml_1_1_octal("0755"));
    assert!(quoting::is_yaml_1_1_sexagesimal("1:30"));
    assert_eq!(quoting::as_plain_scalar("plain"), Some("plain"));
    assert!(quoting::single_quotable("x"));
    assert!(quoting::as_block_literal("a\nb\n", 2, true).is_some());
    let _ = quoting::quote_scalar_block("a\nb");
    let _ = quoting::quote_scalar_flow("plain");
    let scalar = ast::get(&tree, &[yamlito::Seg::key("a")]).unwrap().unwrap();
    let scalar = match scalar {
        ast::Node::Scalar(s) => s,
        other => panic!("{other:?}"),
    };
    assert_eq!(quoting::decoded_text(&scalar).unwrap(), "1");

    let _: &yamlito::syntax::SyntaxTree = &tree;
    assert!(yamlito::syntax::SyntaxKind::COMMENT.is_comment());
    let seg = yamlito::path::Seg::key("a");
    let buf = yamlito::path::SegBuf::from("a");
    assert_eq!(yamlito::path::segs(std::slice::from_ref(&buf)), [seg]);
    assert_eq!(yamlito::path::to_bufs(&[seg]), vec![buf.clone()]);
    assert_eq!(yamlito::path::describe(&[seg]), "$.\"a\"");
    assert_eq!(yamlito::path::describe_buf(&[buf]), "$.\"a\"");
    let _ = yamlito::path::Key::String("a");
    let _ = yamlito::path::KeyBuf::String("a".into());
    let _ = yamlito::path::KeyKind::String;
    let _ = yamlito::Newline::Lf;
    let _ = yamlito::Newline::CrLf;
}

#[test]
fn edit_module_touches_every_family_from_outside() {
    use yamlito::ast::{self, AstNode};
    use yamlito::edit::{self, CollectionStyle, SortOrder, ValuePlacement};
    use yamlito::{LayoutOptions, Seg, Value, parse};

    let layout = LayoutOptions::default();
    let mut tree = parse("a: 1\nc: 3\nl:\n  - x\n  - y\n").unwrap();
    edit::set(&mut tree, &[Seg::key("a")], "10", &layout).unwrap();
    edit::insert_member(&mut tree, &[], "b", "hello", Some(1), &layout).unwrap();
    edit::insert_element(&mut tree, &[Seg::key("l")], "z", None, &layout).unwrap();
    edit::move_member(&mut tree, &[Seg::key("c")], 0).unwrap();
    edit::move_element(&mut tree, &[Seg::key("l"), Seg::Index(0)], 1).unwrap();
    edit::sort_members(&mut tree, &[], SortOrder::Descending).unwrap();
    edit::sort_members_by(&mut tree, &[], |a, b| {
        a.value.to_string().cmp(&b.value.to_string())
    })
    .unwrap();
    edit::reorder_entries(&mut tree, &[], &[0, 1, 2, 3]).unwrap();
    edit::rename_key(&mut tree, &[Seg::key("a")], "aa").unwrap();
    edit::set_anchor(&mut tree, &[Seg::key("aa")], "one").unwrap();
    edit::set_scalar_style(&mut tree, &[Seg::key("b")], ast::ScalarStyle::DoubleQuoted).unwrap();
    edit::set_collection_style(&mut tree, &[Seg::key("l")], CollectionStyle::Block, &layout)
        .unwrap();
    edit::set_leading_comment(&mut tree, &[Seg::key("aa")], "lead").unwrap();
    edit::set_trailing_comment(&mut tree, &[Seg::key("aa")], "trail").unwrap();
    edit::set_value_placement(
        &mut tree,
        &[Seg::key("aa")],
        ValuePlacement::SameLine,
        &layout,
    )
    .unwrap();
    assert_eq!(
        edit::value_placement(&tree, &[Seg::key("aa")]).unwrap(),
        Some(ValuePlacement::SameLine)
    );
    edit::remove_anchor(&mut tree, &[Seg::key("aa")]).unwrap();
    edit::remove_leading_comment(&mut tree, &[Seg::key("aa")]).unwrap();
    edit::remove_trailing_comment(&mut tree, &[Seg::key("aa")]).unwrap();
    let mut kc = parse("b:\n  c: 2\n").unwrap();
    edit::set_key_comment(&mut kc, &[Seg::key("b")], "key").unwrap();
    assert!(kc.emit().contains("# key") || kc.emit().contains("b: # key"));
    edit::remove_key_comment(&mut kc, &[Seg::key("b")]).unwrap();
    let lines = vec!["# gap".to_string()];
    edit::set_trivia_before(&mut tree, &[Seg::key("b")], &lines).unwrap();
    edit::set_trivia_after(&mut tree, &[Seg::key("b")], &[]).unwrap();
    edit::set_trivia_inside(&mut tree, &[Seg::key("l")], &[]).ok();
    edit::remove(&mut tree, &[Seg::key("l"), Seg::Index(0)]).unwrap();
    assert!(Value::parse(&tree.emit()).is_ok());

    // edit::node collects the typed-node family.
    let mut t2 = parse("a: 1\nl:\n  - x\n").unwrap();
    let mapping_node = |tree: &yamlito::SyntaxTree| match ast::get(tree, &[]).unwrap().unwrap() {
        ast::Node::BlockMapping(m) => m.syntax().clone(),
        other => panic!("{other:?}"),
    };
    let map = mapping_node(&t2);
    edit::node::push_member(&mut t2, &map, "b", "2", &layout).unwrap();
    let seq = match ast::get(&t2, &[Seg::key("l")]).unwrap().unwrap() {
        ast::Node::BlockSequence(s) => s.syntax().clone(),
        other => panic!("{other:?}"),
    };
    edit::node::push_element(&mut t2, &seq, "y", &layout).unwrap();
    let map2 = mapping_node(&t2);
    edit::node::remove_member(&mut t2, &map2, 2).unwrap();
    assert_eq!(t2.emit(), "a: 1\nl:\n  - x\n  - y\n");

    // edit document functions on a stream.
    let mut docs = parse("a: 1\n").unwrap();
    edit::push_document(&mut docs, "b: 2", &layout).unwrap();
    edit::insert_document(&mut docs, 0, "z: 0", &layout).unwrap();
    edit::move_document(&mut docs, 0, 2).unwrap();
    edit::reorder_documents(&mut docs, &[2, 1, 0]).unwrap();
    edit::set_document_root(&mut docs, 0, "root: 1", &layout).unwrap();
    edit::remove_document(&mut docs, 1).unwrap();
    assert_eq!(docs.emit(), "---\nroot: 1\n---\na: 1\n");
}

#[test]
fn fixers_public_module_touches_every_fixer() {
    use yamlito::fixers;
    use yamlito::parse;

    type Fixer = fn(&mut yamlito::SyntaxTree) -> fixers::FixReport;
    let cases: &[(&str, Fixer)] = &[
        ("a: yes\n", fixers::yaml11_bool_to_yaml12),
        ("a: 0755\n", fixers::yaml11_octal_to_quoted),
        ("a: 1:30\n", fixers::yaml11_sexagesimal_to_quoted),
        ("a: yes\n", fixers::yaml11_bool_to_quoted),
        ("a: yes\n", fixers::yaml11_hazards_to_quoted),
        ("a: 1  \n", fixers::trim_trailing_whitespace),
        ("a:\n  b: 1\n", fixers::reindent),
        ("a: 'x'\n", fixers::unquote_scalars),
        ("a: \"x\"\n", fixers::prefer_single_quotes),
    ];
    let mut changed = 0;
    for &(src, fixer) in cases {
        let mut tree = parse(src).unwrap();
        let report = fixer(&mut tree);
        changed += report.changed;
        let _ = report.skipped.len();
        let _ = tree.emit();
    }
    assert!(changed >= 5, "expected most fixers to change their sample");
}

#[test]
fn serde_public_module_round_trips_values() {
    use yamlito::value::{ValueDeserializer, from_value};
    use yamlito::{Seg, Value, parse};

    let tree = parse("a: 1\nb: [x, true]\n").unwrap();
    let value = Value::from_tree(&tree).unwrap();
    let json = serde_json::to_value(&value).unwrap();
    assert_eq!(json["a"], 1);
    let back: Value = serde_json::from_value(json).unwrap();
    assert_eq!(back.get("a").unwrap().unwrap().as_i64(), Some(1));
    let one: i64 = from_value(value.get("a").unwrap().unwrap()).unwrap();
    assert_eq!(one, 1);
    let _deserializer = ValueDeserializer(&value);
    let item = value
        .get_path(&[Seg::key("b"), Seg::Index(0)])
        .unwrap()
        .unwrap();
    let s: String = from_value(item).unwrap();
    assert_eq!(s, "x");
}
