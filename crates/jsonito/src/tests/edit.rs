use crate::edit::{insert_element, insert_member, move_element, move_member, remove, set};
use crate::{Classify, EditError, ParseOptions, Seg, Seg::Document, Seg::Index, parse, parse_with};
use pretty_assertions::assert_eq;

#[allow(non_snake_case)]
fn Key(k: &str) -> Seg<'_> {
    Seg::key(k)
}

fn run(src: &str, f: impl FnOnce(&mut crate::SyntaxTree) -> Result<(), EditError>) -> String {
    let mut t = parse(src).unwrap();
    f(&mut t).unwrap_or_else(|e| panic!("{e}"));
    let out = t.emit();
    parse(&out).unwrap_or_else(|e| panic!("edit produced invalid JSON {out:?}: {e}"));
    out
}

fn set_(src: &str, path: &[Seg], v: &str) -> String {
    run(src, |t| set(t, path, v, &Default::default()))
}
fn rm(src: &str, path: &[Seg]) -> String {
    run(src, |t| remove(t, path))
}
fn add(src: &str, path: &[Seg], k: &str, v: &str, at: Option<usize>) -> String {
    run(src, |t| {
        insert_member(t, path, k, v, at, &Default::default())
    })
}
fn push(src: &str, path: &[Seg], v: &str, at: Option<usize>) -> String {
    run(src, |t| insert_element(t, path, v, at, &Default::default()))
}

#[test]
fn set_replaces_value_only() {
    assert_eq!(
        set_(
            "{ \"a\" /*k*/ : /*v*/ 1 /*after*/, \"b\": 2 }",
            &[Key("a")],
            "[true]"
        ),
        "{ \"a\" /*k*/ : /*v*/ [true] /*after*/, \"b\": 2 }"
    );
    assert_eq!(set_("[1, 2, 3]", &[Index(1)], "\"x\""), "[1, \"x\", 3]");
    assert_eq!(set_("// c\n1 // d\n", &[], "{}"), "// c\n{} // d\n");
}

#[test]
fn set_upserts_keys_and_appends_at_len() {
    assert_eq!(set_("{\"a\": 1}", &[Key("b")], "2"), "{\"a\": 1, \"b\": 2}");
    assert_eq!(set_("[1]", &[Index(1)], "2"), "[1, 2]");
    assert_eq!(
        set_("{\"a\": {\"x\": 1}}", &[Key("a"), Key("y")], "2"),
        "{\"a\": {\"x\": 1, \"y\": 2}}"
    );
}

#[test]
fn set_value_edge_whitespace_dropped_inner_kept() {
    assert_eq!(set_("[1]", &[Index(0)], "  [ 1,\n 2 ]\n"), "[[ 1,\n 2 ]]");
}

#[test]
fn set_errors_leave_tree_unchanged() {
    let mut t = parse("{\"a\": [1]}").unwrap();
    let before = t.emit();
    for (path, v) in [
        (vec![Key("a"), Index(5)], "1"),
        (vec![Key("a"), Key("x")], "1"),
        (vec![Key("a"), Index(0), Key("x")], "1"),
        (vec![Key("a")], "[1,]"),
        (vec![Key("a")], ""),
        (vec![Key("a")], "1 2"),
        (vec![Key("a")], "// c\n1"),
        (vec![Key("a")], "\u{feff}1"),
    ] {
        assert!(
            set(&mut t, &path, v, &Default::default()).is_err(),
            "{path:?} {v:?}"
        );
        assert_eq!(t.emit(), before);
    }
}

#[test]
fn duplicate_keys_are_refused_but_the_rest_stays_editable() {
    let src = "{\"a\":1,\"a\":2,\"b\":3}";
    let mut t = parse(src).unwrap();
    let want = EditError::AmbiguousKey(crate::AmbiguousKey::new(
        vec![],
        "a",
        crate::Occurrence::new(0, crate::TextRange::new(1.into(), 4.into())),
        crate::Occurrence::new(1, crate::TextRange::new(7.into(), 10.into())),
    ));
    assert_eq!(
        crate::edit::set(&mut t, &[Key("a")], "9", &Default::default()),
        Err(want.clone())
    );
    assert_eq!(crate::edit::remove(&mut t, &[Key("a")]), Err(want));
    assert_eq!(t.emit(), src);
    assert_eq!(set_(src, &[Key("b")], "9"), "{\"a\":1,\"a\":2,\"b\":9}");
    assert_eq!(rm(src, &[Key("b")]), "{\"a\":1,\"a\":2}");

    assert_eq!(set_(src, &[Index(1)], "9"), "{\"a\":1,\"a\":9,\"b\":3}");
    assert_eq!(rm(src, &[Index(0)]), "{\"a\":2,\"b\":3}");
    assert_eq!(
        run(src, |t| crate::edit::rename_key(t, &[Index(1)], "c")),
        "{\"a\":1,\"c\":2,\"b\":3}"
    );
    assert_eq!(
        run(src, |t| crate::edit::move_member(t, &[Index(1)], 2)),
        "{\"a\":1,\"b\":3,\"a\":2}"
    );

    assert_eq!(
        run(src, |t| crate::edit::rename_key(t, &[Index(1)], "a")),
        src
    );

    let mut t = parse(src).unwrap();
    assert!(matches!(
        set(&mut t, &[Index(3)], "1", &Default::default()),
        Err(EditError::IndexOutOfRange(_))
    ));
}

#[test]
fn escaped_keys_are_matched_decoded() {
    assert_eq!(set_(r#"{"a": 1}"#, &[Key("a")], "2"), r#"{"a": 2}"#);
    assert_eq!(set_("{}", &[Key("q\"")], "1"), r#"{"q\"": 1}"#);
}

#[test]
fn insert_into_empty_compact() {
    assert_eq!(add("{}", &[], "a", "1", None), "{\"a\": 1}");
    assert_eq!(add("{ }", &[], "a", "1", None), "{ \"a\": 1 }");
    assert_eq!(push("[]", &[], "1", None), "[1]");
    assert_eq!(push("[ ]", &[], "1", None), "[ 1 ]");
}

#[test]
fn insert_into_empty_follows_document_style() {
    let src = "{\n  \"a\": {},\n  \"b\": 1\n}\n";
    assert_eq!(
        add(src, &[Key("a")], "x", "1", None),
        "{\n  \"a\": {\n    \"x\": 1\n  },\n  \"b\": 1\n}\n"
    );
    assert_eq!(
        push("{\"k\":\n[]\n,\n\"j\":\n1}", &[Key("k")], "1", None).contains("\n"),
        true
    );

    let src = "{\r\n\t\"a\": [],\r\n\t\"b\": 1\r\n}";
    assert_eq!(
        push(src, &[Key("a")], "1", None),
        "{\r\n\t\"a\": [\r\n\t\t1\r\n\t],\r\n\t\"b\": 1\r\n}"
    );
}

#[test]
fn insert_into_empty_with_interior_newline_or_comment() {
    assert_eq!(add("{\n}", &[], "a", "1", None), "{\n  \"a\": 1\n}");
    assert_eq!(
        add("{\n  // todo\n}", &[], "a", "1", None),
        "{\n  // todo\n  \"a\": 1\n}"
    );
}

#[test]
fn append_multiline_keeps_trailing_comment_with_previous() {
    let src = "{\n  \"a\": 1, // one\n  \"b\": 2 // two\n}\n";
    assert_eq!(
        add(src, &[], "c", "3", None),
        "{\n  \"a\": 1, // one\n  \"b\": 2, // two\n  \"c\": 3\n}\n"
    );
}

#[test]
fn append_inline_copies_separator() {
    assert_eq!(push("[1, 2]", &[], "3", None), "[1, 2, 3]");
    assert_eq!(push("[1,2]", &[], "3", None), "[1,2,3]");
    assert_eq!(push("[ 1, 2 ]", &[], "3", None), "[ 1, 2, 3 ]");
    assert_eq!(push("[1]", &[], "2", None), "[1, 2]");
}

#[test]
fn member_colon_spacing_is_copied() {
    assert_eq!(add("{\"a\":1}", &[], "b", "2", None), "{\"a\":1,\"b\":2}");
    assert_eq!(
        add("{\"a\": 1}", &[], "b", "2", None),
        "{\"a\": 1, \"b\": 2}"
    );
    assert_eq!(
        add("{\n  \"a\":1\n}", &[], "b", "2", None),
        "{\n  \"a\":1,\n  \"b\":2\n}"
    );
}

#[test]
fn insert_before_goes_above_attached_comments() {
    let src = "{\n  \"a\": 1,\n  // about b\n  /* more */\n  \"b\": 2\n}";
    assert_eq!(
        add(src, &[], "x", "0", Some(1)),
        "{\n  \"a\": 1,\n  \"x\": 0,\n  // about b\n  /* more */\n  \"b\": 2\n}"
    );
}

#[test]
fn blank_line_detaches_comments() {
    let src = "[\n  1,\n  // header\n\n  2\n]";
    assert_eq!(
        push(src, &[], "9", Some(1)),
        "[\n  1,\n  // header\n\n  9,\n  2\n]"
    );
}

#[test]
fn trailing_comment_of_previous_line_is_not_attached_to_next() {
    let src = "[\n  1, // one\n  2\n]";
    assert_eq!(push(src, &[], "9", Some(1)), "[\n  1, // one\n  9,\n  2\n]");
}

#[test]
fn insert_first_and_middle_inline() {
    assert_eq!(push("[1, 2]", &[], "0", Some(0)), "[0, 1, 2]");
    assert_eq!(push("[1, 2]", &[], "9", Some(1)), "[1, 9, 2]");
    assert_eq!(push("[1,2]", &[], "9", Some(1)), "[1,9,2]");
}

#[test]
fn insert_errors() {
    let mut t = parse("{\"a\": [1], \"s\": 1}").unwrap();
    assert!(matches!(
        insert_member(&mut t, &[], "a", "1", None, &Default::default()),
        Err(EditError::KeyExists(_))
    ));
    assert!(matches!(
        insert_member(&mut t, &[Key("a")], "x", "1", None, &Default::default()),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        insert_element(&mut t, &[], "1", None, &Default::default()),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        insert_element(&mut t, &[Key("s")], "1", None, &Default::default()),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        insert_element(&mut t, &[Key("a")], "1", Some(9), &Default::default()),
        Err(EditError::IndexOutOfRange(e)) if e.index == 9 && e.len == 1
    ));
    assert!(matches!(
        insert_element(&mut t, &[Key("a")], "{", None, &Default::default()),
        Err(EditError::InvalidInput(_))
    ));
    assert_eq!(t.emit(), "{\"a\": [1], \"s\": 1}");
}

#[test]
fn remove_inline() {
    assert_eq!(rm("[1, 2, 3]", &[Index(0)]), "[2, 3]");
    assert_eq!(rm("[1, 2, 3]", &[Index(1)]), "[1, 3]");
    assert_eq!(rm("[1, 2, 3]", &[Index(2)]), "[1, 2]");
    assert_eq!(rm("[ 1, 2 ]", &[Index(1)]), "[ 1 ]");
    assert_eq!(rm("[ 1, 2 ]", &[Index(0)]), "[ 2 ]");
    assert_eq!(rm("{\"a\":1,\"b\":2}", &[Key("a")]), "{\"b\":2}");
    assert_eq!(rm("{\"a\":1,\"b\":2}", &[Key("b")]), "{\"a\":1}");
}

#[test]
fn remove_only_item_collapses() {
    assert_eq!(rm("[1]", &[Index(0)]), "[]");
    assert_eq!(rm("[ 1 ]", &[Index(0)]), "[]");
    assert_eq!(rm("{\"a\": 1}", &[Key("a")]), "{}");
    assert_eq!(rm("{\n  \"a\": 1\n}\n", &[Key("a")]), "{}\n");

    assert_eq!(rm("[\n  // about 1\n  1\n]", &[Index(0)]), "[]");

    assert_eq!(rm("[\n  // keep\n\n  1\n]", &[Index(0)]), "[\n  // keep\n]");
}

#[test]
fn remove_multiline_takes_the_whole_line() {
    let src = "{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}\n";
    assert_eq!(rm(src, &[Key("a")]), "{\n  \"b\": 2,\n  \"c\": 3\n}\n");
    assert_eq!(rm(src, &[Key("b")]), "{\n  \"a\": 1,\n  \"c\": 3\n}\n");
    assert_eq!(rm(src, &[Key("c")]), "{\n  \"a\": 1,\n  \"b\": 2\n}\n");
}

#[test]
fn remove_last_keeps_previous_trailing_comment() {
    let src = "{\n  \"a\": 1, // one\n  \"b\": 2 // two\n}";
    assert_eq!(rm(src, &[Key("b")]), "{\n  \"a\": 1 // one\n}");
}

#[test]
fn remove_takes_attached_comments_and_trailing_comment() {
    let src = "[\n  1,\n  // about two\n  2, // two\n  3\n]";
    assert_eq!(rm(src, &[Index(1)]), "[\n  1,\n  3\n]");
}

#[test]
fn remove_keeps_detached_and_unrelated_comments() {
    let src = "[\n  // section\n\n  1,\n  2\n]";
    assert_eq!(rm(src, &[Index(0)]), "[\n  // section\n\n  2\n]");
    let src = "[ // opener\n  1,\n  2\n]";
    assert_eq!(rm(src, &[Index(0)]), "[ // opener\n  2\n]");
}

#[test]
fn remove_nested_and_crlf() {
    let src = "{\r\n  \"a\": {\r\n    \"x\": 1,\r\n    \"y\": 2\r\n  }\r\n}";
    assert_eq!(
        rm(src, &[Key("a"), Key("x")]),
        "{\r\n  \"a\": {\r\n    \"y\": 2\r\n  }\r\n}"
    );
}

#[test]
fn remove_item_sharing_a_line() {
    assert_eq!(rm("[\n  1, 2,\n  3\n]", &[Index(0)]), "[\n  2,\n  3\n]");
    assert_eq!(rm("{\n  \"a\": 1 }", &[Key("a")]), "{}");
    assert_eq!(
        rm("{\n  \"a\": 1,\n  \"b\": 2 }", &[Key("b")]),
        "{\n  \"a\": 1\n}"
    );
}

#[test]
fn remove_root_is_invalid_input_like_the_other_formats() {
    let mut t = parse("{\"a\": 1}").unwrap();
    let err = remove(&mut t, &[]).unwrap_err();
    assert_eq!(err.class(), crate::ErrorClass::InvalidInput);
}

#[test]
fn remove_errors() {
    let mut t = parse("{\"a\": 1}").unwrap();
    assert_eq!(remove(&mut t, &[]), Err(EditError::RemoveRoot));
    assert!(matches!(
        remove(&mut t, &[Key("zz")]),
        Err(EditError::NotFound(_))
    ));
    assert_eq!(t.emit(), "{\"a\": 1}");
}

#[test]
fn bom_and_leading_comments_survive_edits() {
    assert_eq!(
        set_("\u{feff}// head\n{\"a\": 1}\n// tail\n", &[Key("a")], "2"),
        "\u{feff}// head\n{\"a\": 2}\n// tail\n"
    );
}

#[test]
fn edit_one_document_of_many() {
    let src = "{\"a\": 1}\n{\"a\": 2}\n[3]";
    let opts = ParseOptions::default().with_multiple_documents(true);
    let mut t = parse_with(src, &opts).unwrap();

    set(&mut t, &[Document(1), Key("a")], "20", &Default::default()).unwrap();
    insert_element(&mut t, &[Document(2)], "4", None, &Default::default()).unwrap();
    insert_member(
        &mut t,
        &[Document(0)],
        "b",
        "true",
        None,
        &Default::default(),
    )
    .unwrap();

    set(&mut t, &[Key("a")], "10", &Default::default()).unwrap();
    assert_eq!(t.emit(), "{\"a\": 10, \"b\": true}\n{\"a\": 20}\n[3, 4]");

    set(&mut t, &[Document(2)], "null", &Default::default()).unwrap();
    assert_eq!(t.emit(), "{\"a\": 10, \"b\": true}\n{\"a\": 20}\nnull");

    assert!(matches!(
        set(&mut t, &[Index(5)], "1", &Default::default()),
        Err(EditError::IndexOutOfRange(_))
    ));
    assert!(matches!(
        set(&mut t, &[Key("a"), Document(0)], "1", &Default::default()),
        Err(EditError::InvalidInput(_))
    ));
    assert!(matches!(
        set(&mut t, &[Document(3)], "1", &Default::default()),
        Err(EditError::IndexOutOfRange(e)) if e.index == 3 && e.len == 3
    ));
    assert_eq!(remove(&mut t, &[Document(1)]), Err(EditError::RemoveRoot));
    remove(&mut t, &[Document(0), Key("b")]).unwrap();
    assert_eq!(t.emit(), "{\"a\": 10}\n{\"a\": 20}\nnull");
}

#[test]
fn json_values_follow_the_surroundings() {
    use crate::Value;
    let v = Value::Object(vec![(
        "k".into(),
        Value::Array(vec![Value::from(1i64), Value::Null]),
    )]);
    let go =
        |src: &str, f: &dyn Fn(&mut crate::SyntaxTree) -> Result<(), EditError>| run(src, |t| f(t));

    assert_eq!(
        go("{\n\t\"a\": {\n\t\t\"x\": 1\n\t}\n}", &|t| {
            insert_member(t, &[Key("a")], "y", &v, None, &Default::default())
        }),
        "{\n\t\"a\": {\n\t\t\"x\": 1,\n\t\t\"y\": {\n\t\t\t\"k\": [\n\t\t\t\t1,\n\t\t\t\tnull\n\t\t\t]\n\t\t}\n\t}\n}"
    );

    assert_eq!(
        go("{\n    \"a\": 1\n}", &|t| set(
            t,
            &[Key("a")],
            &v,
            &Default::default()
        )),
        "{\n    \"a\": {\n        \"k\": [\n            1,\n            null\n        ]\n    }\n}"
    );

    assert_eq!(
        go("[1, 2]", &|t| insert_element(
            t,
            &[],
            &v,
            None,
            &Default::default()
        )),
        "[1, 2, {\"k\":[1,null]}]"
    );

    assert_eq!(
        go("{\r\n  \"a\": [],\r\n  \"b\": 1\r\n}", &|t| {
            insert_element(t, &[Key("a")], &v, None, &Default::default())
        }),
        "{\r\n  \"a\": [\r\n    {\r\n      \"k\": [\r\n        1,\r\n        null\r\n      ]\r\n    }\r\n  ],\r\n  \"b\": 1\r\n}"
    );

    assert_eq!(
        go("{\"a\":[]}", &|t| insert_element(
            t,
            &[Key("a")],
            &v,
            None,
            &Default::default()
        )),
        "{\"a\":[{\"k\":[1,null]}]}"
    );
    assert_eq!(
        go("1", &|t| set(t, &[], &v, &Default::default())),
        "{\"k\":[1,null]}"
    );
}

#[test]
fn rename_key_keeps_everything_else() {
    use crate::edit::rename_key;
    let go = |src: &str, path: &[Seg], new: &str| run(src, |t| rename_key(t, path, new));
    assert_eq!(
        go(
            "{\n  // about a\n  \"a\": 1, // one\n  \"b\": 2\n}",
            &[Key("a")],
            "x\"y"
        ),
        "{\n  // about a\n  \"x\\\"y\": 1, // one\n  \"b\": 2\n}"
    );
    assert_eq!(
        go(r#"{"a" /*k*/ : 1}"#, &[Key("a")], "b"),
        r#"{"b" /*k*/ : 1}"#
    );
    assert_eq!(
        go(r#"{"a": {"x": 1}}"#, &[Key("a"), Key("x")], "y"),
        r#"{"a": {"y": 1}}"#
    );

    assert_eq!(go(r#"{"a":  1}"#, &[Key("a")], "a"), r#"{"a":  1}"#);
}

#[test]
fn rename_key_errors() {
    use crate::edit::rename_key;
    let mut t = parse(r#"{"a": [1], "b": 2}"#).unwrap();
    assert!(matches!(
        rename_key(&mut t, &[Key("a")], "b"),
        Err(EditError::KeyExists(_))
    ));
    assert!(matches!(
        rename_key(&mut t, &[Key("a"), Index(0)], "x"),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        rename_key(&mut t, &[], "x"),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        rename_key(&mut t, &[Key("zz")], "x"),
        Err(EditError::NotFound(_))
    ));
    assert_eq!(t.emit(), r#"{"a": [1], "b": 2}"#);
}

#[test]
fn move_inline() {
    let el = |src: &str, from, to| run(src, |t| move_element(t, &[Seg::Index(from)], to));
    assert_eq!(el("[1, 2, 3]", 0, 2), "[2, 3, 1]");
    assert_eq!(el("[1, 2, 3]", 2, 0), "[3, 1, 2]");
    assert_eq!(el("[1, 2, 3]", 1, 1), "[1, 2, 3]");
    assert_eq!(el("[1,2 ,  3]", 0, 2), "[2,3 ,  1]");
    let mem = |src: &str, from, to| run(src, |t| move_member(t, &[Seg::Index(from)], to));
    assert_eq!(
        mem(r#"{"a": 1, "b": 2, "c": 3}"#, 0, 1),
        r#"{"b": 2, "a": 1, "c": 3}"#
    );
}

#[test]
fn move_multiline_takes_comments_along() {
    let src =
        "{\n  // about a\n  \"a\": 1, // one\n  \"b\": 2,\n  // about c\n  \"c\": 3 // three\n}\n";

    assert_eq!(
        run(src, |t| move_member(t, &[Seg::Index(2)], 0)),
        "{\n  // about c\n  \"c\": 3, // three\n  // about a\n  \"a\": 1, // one\n  \"b\": 2\n}\n"
    );

    assert_eq!(
        run(src, |t| move_member(t, &[Seg::Index(0)], 2)),
        "{\n  \"b\": 2,\n  // about c\n  \"c\": 3, // three\n  // about a\n  \"a\": 1 // one\n}\n"
    );
}

#[test]
fn move_keeps_detached_comments_in_place() {
    let src = "[\n  1,\n  // section\n\n  2,\n  3\n]";
    assert_eq!(
        run(src, |t| move_element(t, &[Seg::Index(0)], 2)),
        "[\n  2,\n  // section\n\n  3,\n  1\n]"
    );
}

#[test]
fn move_errors() {
    let mut t = parse(r#"{"a": [1, 2]}"#).unwrap();
    assert!(matches!(
        move_element(&mut t, &[Key("a"), Index(0)], 2),
        Err(EditError::IndexOutOfRange(e)) if e.index == 2 && e.len == 2
    ));
    assert!(matches!(
        move_element(&mut t, &[Key("a"), Index(5)], 0),
        Err(EditError::IndexOutOfRange(e)) if e.index == 5 && e.len == 2
    ));
    assert!(matches!(
        move_element(&mut t, &[Seg::Index(0)], 0),
        Err(EditError::WrongKind(_))
    ));
    assert_eq!(t.emit(), r#"{"a": [1, 2]}"#);

    use crate::edit::{move_element, move_member};
    assert_eq!(move_member(&mut t, &[], 0), Err(EditError::MoveRoot));
    assert_eq!(move_element(&mut t, &[], 0), Err(EditError::MoveRoot));
    assert!(matches!(
        move_member(&mut t, &[Key("a"), Index(0)], 0),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        move_element(&mut t, &[Key("a")], 0),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        move_member(&mut t, &[Key("zz")], 0),
        Err(EditError::NotFound(_))
    ));
    assert_eq!(t.emit(), r#"{"a": [1, 2]}"#);
}

#[test]
fn move_by_path() {
    use crate::edit::{move_element, move_member};
    let mut t = parse(r#"{"a": 1, "b": [1, 2, 3], "c": 3}"#).unwrap();
    move_element(&mut t, &[Key("b"), Index(2)], 0).unwrap();
    move_member(&mut t, &[Key("c")], 0).unwrap();
    assert_eq!(t.emit(), r#"{"c": 3, "a": 1, "b": [3, 1, 2]}"#);

    let mut t = parse(r#"{"a": 1, "b": 2, "a": 3}"#).unwrap();
    assert!(matches!(
        move_member(&mut t, &[Key("a")], 0),
        Err(EditError::AmbiguousKey(e)) if e.first.index == Some(0) && e.second.index == Some(2)
    ));
    move_member(&mut t, &[Key("b")], 2).unwrap();
    assert_eq!(t.emit(), r#"{"a": 1, "a": 3, "b": 2}"#);
}

#[test]
fn sort_members() {
    use crate::edit::{sort_members, sort_members_by};
    assert_eq!(
        run(r#"{"b": 1, "c": 2, "a": 3}"#, |t| sort_members(
            t,
            &[],
            crate::edit::SortOrder::Ascending
        )),
        r#"{"a": 3, "b": 1, "c": 2}"#
    );
    assert_eq!(
        run(
            "{\n  \"b\": 1, // one\n  \"a\": {\n    \"z\": 0,\n    \"y\": 1\n  }\n}",
            |t| {
                sort_members(t, &[Key("a")], crate::edit::SortOrder::Ascending)?;
                sort_members(t, &[], crate::edit::SortOrder::Ascending)
            }
        ),
        "{\n  \"a\": {\n    \"y\": 1,\n    \"z\": 0\n  },\n  \"b\": 1 // one\n}"
    );

    assert_eq!(
        run(r#"{"a": 1, "b": 2, "a": 3}"#, |t| sort_members(
            t,
            &[],
            crate::edit::SortOrder::Ascending
        )),
        r#"{"a": 1, "a": 3, "b": 2}"#
    );
    assert_eq!(
        run(r#"{"a": 1, "c": 2, "b": 3}"#, |t| sort_members_by(
            t,
            &[],
            |x, y| y.cmp(x)
        )),
        r#"{"c": 2, "b": 3, "a": 1}"#
    );
    assert_eq!(
        run(r#"{"a": 1, "c": 2, "b": 3, "a": 4}"#, |t| sort_members(
            t,
            &[],
            crate::edit::SortOrder::Descending
        )),
        r#"{"c": 2, "b": 3, "a": 1, "a": 4}"#
    );
    let mut t = parse("[2, 1]").unwrap();
    assert!(matches!(
        sort_members(&mut t, &[], crate::edit::SortOrder::Ascending),
        Err(EditError::WrongKind(_))
    ));
}

#[test]
fn value_layout_options_override_indent_and_newline() {
    use crate::{LayoutOptions, Newline, Value};
    let v = Value::parse(r#"{"k": [1]}"#).unwrap();
    let four = LayoutOptions::default().with_indent(4);
    assert_eq!(
        run("{\n  \"a\": 1\n}", |t| insert_member(
            t,
            &[],
            "b",
            &v,
            None,
            &four
        )),
        "{\n  \"a\": 1,\n  \"b\": {\n      \"k\": [\n          1\n      ]\n  }\n}"
    );
    let crlf = LayoutOptions::default().with_newline(Newline::CrLf);
    assert_eq!(
        run("[\n  1\n]", |t| insert_element(t, &[], &v, None, &crlf)),
        "[\n  1,\n  {\r\n    \"k\": [\r\n      1\r\n    ]\r\n  }\n]"
    );

    assert_eq!(
        run("[1, 2]", |t| set(t, &[Index(0)], &v, &four)),
        "[{\"k\":[1]}, 2]"
    );
    let bad = LayoutOptions::default().with_indent(40);
    let mut t = parse("[1]").unwrap();
    assert!(matches!(
        set(&mut t, &[Index(0)], &v, &bad),
        Err(EditError::Layout(_))
    ));
}

#[test]
fn text_edits_take_layout_options_too() {
    use crate::{LayoutOptions, Newline};
    let plain = LayoutOptions::default();
    let crlf = LayoutOptions::default().with_newline(Newline::CrLf);

    assert_eq!(
        run("[1, 2]", |t| set(t, &[Index(0)], "[true]", &plain)),
        "[[true], 2]"
    );
    assert_eq!(
        run("{\"a\": 1}", |t| insert_member(
            t,
            &[],
            "b",
            "2",
            None,
            &plain
        )),
        "{\"a\": 1, \"b\": 2}"
    );
    assert_eq!(
        run("[1]", |t| insert_element(t, &[], "2", Some(0), &plain)),
        "[2, 1]"
    );

    assert_eq!(
        run("[1]", |t| set(t, &[Index(0)], "[\n1]", &crlf)),
        "[[\r\n1]]"
    );

    assert_eq!(
        run("[1]", |t| set(t, &[Index(0)], "[/* a\nb */ 1]", &crlf)),
        "[[/* a\nb */ 1]]"
    );

    let bad = LayoutOptions::default().with_indent(40);
    let mut t = parse("[1]").unwrap();
    assert!(matches!(
        set(&mut t, &[Index(0)], "2", &bad),
        Err(EditError::Layout(_))
    ));
    assert!(matches!(
        insert_member(&mut t, &[], "k", "2", None, &plain),
        Err(EditError::WrongKind(_))
    ));
    assert!(matches!(
        insert_element(&mut t, &[], "[,", None, &plain),
        Err(EditError::InvalidInput(_))
    ));
    assert_eq!(t.emit(), "[1]");
}

#[test]
fn edits_work_on_a_recovered_tree_where_its_text_is_sound() {
    use crate::edit::{insert_member, remove, set};
    use crate::parse_recover;
    let src = "{\"a\": 1, \"b\": @, \"c\": 3}";

    let err = parse(src).unwrap_err();
    assert_eq!(err.to_string(), "unexpected character '@' at byte 14");
    let (mut t, errors) = parse_recover(src);
    assert_eq!(errors.len(), 1);
    assert!(t.has_errors());

    set(&mut t, &[Key("c")], "30", &Default::default()).unwrap();
    insert_member(&mut t, &[], "d", "4", None, &Default::default()).unwrap();
    assert_eq!(t.emit(), "{\"a\": 1, \"b\": @, \"c\": 30, \"d\": 4}");
    assert_eq!(parse_recover(&t.emit()).1.len(), 1);

    let before = t.emit();
    assert!(matches!(
        remove(&mut t, &[Key("b")]),
        Err(EditError::NotFound(_))
    ));
    assert!(matches!(
        remove(&mut t, &[Index(1)]),
        Err(EditError::NotFound(_))
    ));
    assert_eq!(t.emit(), before);

    let (mut t, errors) = parse_recover("[1, 2");
    assert_eq!(errors.len(), 1);
    insert_element(&mut t, &[], "3", None, &Default::default()).unwrap();
    assert_eq!(t.emit(), "[1, 2, 3");
}

#[test]
fn compact_documents_stay_compact_on_insert() {
    assert_eq!(add(r#"{"a":1}"#, &[], "b", "2", None), r#"{"a":1,"b":2}"#);
    assert_eq!(
        add(r#"{"a":1}"#, &[], "b", "2", Some(0)),
        r#"{"b":2,"a":1}"#
    );
    assert_eq!(
        add(r#"{"a":1,"c":3}"#, &[], "b", "2", Some(1)),
        r#"{"a":1,"b":2,"c":3}"#
    );
    assert_eq!(
        add(r#"{"a":1,"c":3}"#, &[], "b", "2", Some(0)),
        r#"{"b":2,"a":1,"c":3}"#
    );
    assert_eq!(push("[1,2]", &[], "3", None), "[1,2,3]");
    assert_eq!(push("[1,2]", &[], "0", Some(0)), "[0,1,2]");
    assert_eq!(push("[1,3]", &[], "2", Some(1)), "[1,2,3]");

    assert_eq!(
        push("[[1],[2,3]]", &[Key("x")][..0], "[4]", None),
        "[[1],[2,3],[4]]"
    );
    assert_eq!(push("[[1],[2,3]]", &[Index(0)], "9", None), "[[1,9],[2,3]]");
    assert_eq!(
        push("[[1,2],[3]]", &[Index(1)], "9", Some(0)),
        "[[1,2],[9,3]]"
    );
}

#[test]
fn spaced_documents_stay_spaced_on_insert() {
    assert_eq!(
        add(r#"{"a": 1, "b": 2}"#, &[], "c", "3", None),
        r#"{"a": 1, "b": 2, "c": 3}"#
    );
    assert_eq!(
        add(r#"{"a": 1}"#, &[], "b", "2", None),
        r#"{"a": 1, "b": 2}"#
    );
    assert_eq!(push("[1, 2]", &[], "3", None), "[1, 2, 3]");
    assert_eq!(push("[1]", &[], "2", None), "[1, 2]");

    assert_eq!(
        add(r#"{"a": 1,"b": 2}"#, &[], "c", "3", None),
        r#"{"a": 1,"b": 2,"c": 3}"#
    );
}

#[test]
fn nested_layouts_follow_their_own_container() {
    let pretty = "{\n  \"a\": {\"x\":1},\n  \"b\": [1,2]\n}";
    assert_eq!(
        add(pretty, &[Key("a")], "y", "2", None),
        "{\n  \"a\": {\"x\":1,\"y\":2},\n  \"b\": [1,2]\n}"
    );
    assert_eq!(
        push(pretty, &[Key("b")], "3", None),
        "{\n  \"a\": {\"x\":1},\n  \"b\": [1,2,3]\n}"
    );

    let mixed = "{\"a\":[\n  1,\n  2\n]}";
    assert_eq!(
        push(mixed, &[Key("a")], "3", None),
        "{\"a\":[\n  1,\n  2,\n  3\n]}"
    );

    assert_eq!(
        add("{\n  \"a\": {\"x\":1}\n}", &[Key("a")], "y", "2", None),
        "{\n  \"a\": {\"x\":1,\"y\":2}\n}"
    );
}
