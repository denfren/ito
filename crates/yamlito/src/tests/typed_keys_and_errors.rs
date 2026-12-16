use crate::ast::PathError;
use crate::ast::{self, AstNode, BlockMappingEntry};
use crate::edit::{self, EditError};
use crate::{Classify, ErrorClass, Key, KeyBuf, LayoutOptions, Seg, SegBuf, Value, parse};

fn layout() -> LayoutOptions {
    LayoutOptions::default()
}

#[test]
fn display_of_a_value_without_yaml_text_does_not_panic() {
    let odd = [
        Value::Alias("a,b".into()),
        Value::Alias(String::new()),
        Value::Anchored("a b".into(), Box::new(Value::Null)),
        Value::Tagged(String::new(), Box::new(Value::Null)),
        Value::Tagged("!t".into(), Box::new(Value::Alias("x".into()))),
        Value::Array(vec![Value::Alias("{".into())]),
    ];
    for value in odd {
        assert!(value.to_yaml_string().is_err(), "{value:?}");

        let text = value.to_string();
        assert!(!text.is_empty());
        assert_eq!(format!("{value}"), text);
    }
    assert_eq!(Value::from("a b").to_string(), "a b");
}

const OPENAPI: &str = "responses:\n  200: ok\n  '404': missing\n";

#[test]
fn a_string_step_does_not_match_an_integer_key_on_read() {
    let tree = parse(OPENAPI).unwrap();
    let path = [Seg::key("responses"), Seg::key("200")];
    let err = ast::get(&tree, &path).unwrap_err();
    let PathError::KeyTypeMismatch(e) = &err else {
        panic!("{err:?}")
    };
    assert_eq!(e.wanted, KeyBuf::from("200"));
    assert_eq!(e.found, KeyBuf::Integer(200));
    assert_eq!(e.path, vec![SegBuf::from("responses")]);
    assert_eq!(
        err.to_string(),
        "no string key \"200\" at $.\"responses\", but entry 0 has the integer key 200; \
         address it with an integer key or by position"
    );
    assert_eq!(err.class(), ErrorClass::Address);

    let value = Value::from_tree(&tree).unwrap();
    assert!(matches!(
        value.get_path(&path),
        Err(crate::value::PathError::KeyTypeMismatch(_))
    ));

    let typed = [Seg::key("responses"), Seg::Key(Key::Integer(200))];
    let node = ast::get(&tree, &typed).unwrap().unwrap();
    assert_eq!(node.syntax().text(), "ok");
    assert_eq!(value.get_path(&typed), Ok(Some(&Value::from("ok"))));

    let err = ast::get(&tree, &[Seg::key("responses"), Seg::Key(Key::Integer(404))]);
    assert!(matches!(err, Err(PathError::KeyTypeMismatch(_))), "{err:?}");

    assert!(
        ast::get(&tree, &[Seg::key("responses"), Seg::key("500")])
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_upsert_never_adds_a_key_beside_one_of_another_type() {
    let mut tree = parse(OPENAPI).unwrap();
    let path = [Seg::key("responses"), Seg::key("200")];
    let err = edit::set(&mut tree, &path, "z", &layout()).unwrap_err();
    assert!(matches!(err, EditError::KeyTypeMismatch(_)), "{err:?}");
    assert_eq!(err.class(), ErrorClass::Address);
    assert_eq!(tree.emit(), OPENAPI, "nothing is appended");
    let err = edit::set(&mut tree, &path, &Value::from("z"), &layout()).unwrap_err();
    assert!(matches!(err, EditError::KeyTypeMismatch(_)), "{err:?}");
    let err = edit::remove(&mut tree, &path).unwrap_err();
    assert!(matches!(err, EditError::KeyTypeMismatch(_)), "{err:?}");
    assert_eq!(tree.emit(), OPENAPI);

    let typed = [Seg::key("responses"), Seg::Key(Key::Integer(200))];
    edit::set(&mut tree, &typed, "fine", &layout()).unwrap();
    let new = [Seg::key("responses"), Seg::Key(Key::Integer(500))];
    edit::set(&mut tree, &new, "boom", &layout()).unwrap();
    edit::rename_key(&mut tree, &typed, Key::Integer(201)).unwrap();
    assert_eq!(
        tree.emit(),
        "responses:\n  201: fine\n  '404': missing\n  500: boom\n"
    );

    edit::insert_member(
        &mut tree,
        &[Seg::key("responses")],
        "200",
        "s",
        None,
        &layout(),
    )
    .unwrap();
    assert!(tree.emit().ends_with("  '200': s\n"), "{}", tree.emit());
}

#[test]
fn spelling_alike_follows_the_core_schema() {
    let tree = parse("0x10: hex\n~: nothing\nTrue: yes\n1.50: f\n").unwrap();
    for (step, found) in [
        ("0x10", KeyBuf::Integer(16)),
        ("16", KeyBuf::Integer(16)),
        ("~", KeyBuf::Null),
        ("null", KeyBuf::Null),
        ("true", KeyBuf::Bool(true)),
        ("1.5", KeyBuf::Float(1.5)),
    ] {
        match ast::get(&tree, &[Seg::key(step)]) {
            Err(PathError::KeyTypeMismatch(e)) => assert_eq!(e.found, found, "{step}"),
            other => panic!("{step}: {other:?}"),
        }
    }
    assert_eq!(
        ast::get(&tree, &[Seg::Key(Key::Null)])
            .unwrap()
            .unwrap()
            .syntax()
            .text(),
        "nothing"
    );
}

#[test]
fn caller_input_and_layout_refusals_are_not_internal_errors() {
    let mut tree = parse("a: 1\nb: [x]\n").unwrap();
    for name in ["", "a b", "a,b"] {
        let err = edit::set_anchor(&mut tree, &[Seg::key("a")], name).unwrap_err();
        assert_eq!(err.class(), ErrorClass::InvalidInput, "{err}");
        assert!(err.to_string().contains("must not"), "{err}");
    }
    let err = edit::set(&mut tree, &[Seg::key("a")], "[1,", &layout()).unwrap_err();
    assert_eq!(err.class(), ErrorClass::InvalidInput, "{err}");
    let err = edit::set(
        &mut tree,
        &[Seg::key("a")],
        &Value::Alias("x y".into()),
        &layout(),
    )
    .unwrap_err();
    assert_eq!(err.class(), ErrorClass::InvalidInput, "{err}");
    let err = edit::set(
        &mut tree,
        &[Seg::key("b"), Seg::Index(0)],
        "|\n  text\n",
        &layout(),
    )
    .unwrap_err();
    assert_eq!(err.class(), ErrorClass::Unrepresentable, "{err}");
    assert!(err.to_string().contains("flow collection"), "{err}");
    let err = edit::reorder_entries(&mut tree, &[], &[0, 0]).unwrap_err();
    assert_eq!(err.class(), ErrorClass::InvalidInput, "{err}");
    let err = edit::insert_member(&mut tree, &[], "a", "2", None, &layout()).unwrap_err();
    assert_eq!(err.class(), ErrorClass::Conflict, "{err}");
    assert_eq!(err.to_string(), "key \"a\" already exists at $");
    assert_eq!(tree.emit(), "a: 1\nb: [x]\n");
}

#[test]
fn a_missing_path_says_why() {
    let mut tree = parse("a: 1\nb: &x [1]\nc: *x\nd: [1]\n").unwrap();
    let cases: [(&[Seg], &str); 5] = [
        (
            &[Seg::key("a"), Seg::key("x")],
            "$.\"a\": expected a mapping, found a scalar",
        ),
        (
            &[Seg::key("c"), Seg::Index(0)],
            "$.\"c\": expected a mapping or a sequence, found an alias",
        ),
        (
            &[Seg::key("d"), Seg::key("x")],
            "$.\"d\": expected a mapping, found a sequence",
        ),
        (
            &[Seg::key("d"), Seg::Index(5), Seg::key("x")],
            "index 5 is out of range for 1 items at $.\"d\"",
        ),
        (&[Seg::key("z"), Seg::key("x")], "nothing at $.\"z\""),
    ];
    for (path, message) in cases {
        let err = edit::set(&mut tree, path, "1", &layout()).unwrap_err();
        assert_eq!(err.to_string(), message);
        assert_eq!(err.class(), ErrorClass::Address);
    }
    let err = edit::set(
        &mut tree,
        &[Seg::key("a"), Seg::Document(1)],
        "1",
        &layout(),
    )
    .unwrap_err();
    assert_eq!(err.class(), ErrorClass::InvalidInput, "{err}");
}

#[test]
fn a_repeated_key_names_the_positional_way() {
    let mut tree = parse("k: 1\nk: 2\n").unwrap();
    let err = edit::set(&mut tree, &[Seg::key("k")], "3", &layout()).unwrap_err();
    assert_eq!(err.class(), ErrorClass::Ambiguous);
    assert!(err.to_string().contains("address one by position"), "{err}");
    edit::rename_key(&mut tree, &[Seg::Index(1)], "j").unwrap();
    assert_eq!(tree.emit(), "k: 1\nj: 2\n");
}

#[test]
fn parse_errors_use_words_not_token_names() {
    for src in ["\u{feff}\u{feff}a\n", "a: [1, 2\n", "? a\n- b\n"] {
        if let Err(e) = parse(src) {
            let m = e.to_string();
            assert!(
                !m.contains("BLOCK_") && !m.contains("FLOW_") && !m.contains("token"),
                "{src:?}: {m}"
            );
        }
    }
}

#[test]
fn comment_readers_tell_a_bare_marker_from_none() {
    let mut tree = parse("a: 1\nb: 2 #\n").unwrap();
    assert_eq!(
        ast::trailing_comment(&tree, &[Seg::key("a")]).unwrap(),
        None
    );
    assert_eq!(
        ast::trailing_comment(&tree, &[Seg::key("b")])
            .unwrap()
            .as_deref(),
        Some("")
    );
    edit::set_trailing_comment(&mut tree, &[Seg::key("a")], "").unwrap();
    assert_eq!(tree.emit(), "a: 1 #\nb: 2 #\n");
    edit::remove_trailing_comment(&mut tree, &[Seg::key("a")]).unwrap();
    edit::remove_trailing_comment(&mut tree, &[Seg::key("a")]).unwrap();
    assert_eq!(tree.emit(), "a: 1\nb: 2 #\n");
    let entry = tree
        .root()
        .descendants()
        .find_map(BlockMappingEntry::cast)
        .unwrap();
    entry.set_leading_comment(&mut tree, "one\ntwo").unwrap();
    assert_eq!(tree.emit(), "# one\n# two\na: 1\nb: 2 #\n");
    let entry = tree
        .root()
        .descendants()
        .find_map(BlockMappingEntry::cast)
        .unwrap();
    assert_eq!(entry.leading_comment().as_deref(), Some("one\ntwo"));
    entry.remove_leading_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "a: 1\nb: 2 #\n");
    assert!(entry.syntax().parent().is_some());
}

#[test]
fn every_edit_takes_text_or_a_value() {
    let mut tree = parse("a: 1\nl: [x]\n").unwrap();
    edit::set(&mut tree, &[Seg::key("a")], "0x10", &layout()).unwrap();
    edit::set(&mut tree, &[Seg::key("b")], &Value::Integer(2), &layout()).unwrap();
    edit::insert_element(&mut tree, &[Seg::key("l")], "'y'", None, &layout()).unwrap();
    edit::insert_element(
        &mut tree,
        &[Seg::key("l")],
        &Value::from("z"),
        None,
        &layout(),
    )
    .unwrap();
    assert_eq!(tree.emit(), "a: 0x10\nl: [x, 'y', z]\nb: 2\n");

    let map = tree.root().descendants().nth(2).unwrap();
    edit::node::push_member(&mut tree, &map, "c", "!!str 3", &layout()).unwrap();
    edit::push_document(&mut tree, "[1, 2]", &layout()).unwrap();
    assert_eq!(
        tree.emit(),
        "a: 0x10\nl: [x, 'y', z]\nb: 2\nc: !!str 3\n--- [1, 2]\n"
    );
}

#[test]
fn a_text_edit_keeps_its_relative_indentation() {
    let mut tree = parse("a:\n  b: 1\n").unwrap();
    let wide = LayoutOptions::default().with_indent(4);
    edit::set(&mut tree, &[Seg::key("c")], "x:\n  y: 1\n", &wide).unwrap();
    assert_eq!(tree.emit(), "a:\n  b: 1\nc:\n    x:\n      y: 1\n");
}

#[test]
fn a_document_with_nan_is_edited_by_text() {
    let mut tree = parse("a: .nan\nb: 1\n").unwrap();
    edit::set(&mut tree, &[Seg::key("b")], "[2,\n 3]", &layout()).unwrap();
    assert_eq!(tree.emit(), "a: .nan\nb:\n  [2,\n   3]\n");
}

#[derive(serde::Deserialize, Debug, PartialEq)]
enum Shape {
    Point,
    Circle { r: f64 },
    Label(String),
}

#[derive(serde::Deserialize, Debug, PartialEq)]
struct Drawing {
    name: String,
    shapes: Vec<Shape>,
    #[serde(default)]
    scale: Option<u8>,
}

#[test]
fn a_value_deserializes_into_a_type() {
    let value = Value::parse(
        "name: d\nshapes:\n  - Point\n  - Circle: {r: 2}\n  - !Label hi\n  - !Circle {r: 1.5}\n",
    )
    .unwrap();
    let drawing: Drawing = crate::value::from_value(&value).unwrap();
    assert_eq!(
        drawing,
        Drawing {
            name: "d".into(),
            shapes: vec![
                Shape::Point,
                Shape::Circle { r: 2.0 },
                Shape::Label("hi".into()),
                Shape::Circle { r: 1.5 }
            ],
            scale: None,
        }
    );
}

#[test]
fn typed_deserialization_is_strict_and_says_where() {
    let from = |src: &str| {
        let value = Value::parse(src).unwrap();
        crate::value::from_value::<Drawing>(&value)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        from("name: d\nshapes: [Point]\nscale: 300\n"),
        "invalid value: integer `300`, expected u8 at $.\"scale\""
    );
    assert!(from("name: d\nname: e\nshapes: []\n").contains("occurs more than once"));
    assert!(from("1: d\nshapes: []\n").contains("not a string"));
    let tagged = from("name: !t d\nshapes: []\n");
    assert!(
        tagged.contains("tag !t") && tagged.ends_with("at $.\"name\""),
        "{tagged}"
    );
    assert!(from("name: d\nshapes: [Square]\n").contains("unknown variant"));
    let options = crate::DecodeOptions {
        expand_aliases: false,
        ..crate::DecodeOptions::default()
    };
    let tree = parse("name: &n d\nshapes: []\n").unwrap();
    let value = Value::from_tree_with(&tree, &options).unwrap();
    let err = crate::value::from_value::<Drawing>(&value).unwrap_err();
    assert!(err.to_string().contains("anchor &n"), "{err}");
}
