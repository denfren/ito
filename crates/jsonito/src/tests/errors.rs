use crate::ParseErrorKind::*;
use crate::{
    BuildError, CommentErrorKind, CommentSlot, EditError, Error, LayoutOptions, ParseOptions, Seg,
    Value, ValueErrorKind, edit, parse, parse_recover, parse_with,
};

#[test]
fn syntax_errors() {
    let cases: &[(&str, usize, (u32, u32), &str)] = &[
        ("", 0, (1, 0), "expected a value, found end of input"),
        ("[1,", 3, (1, 3), "expected a value, found end of input"),
        ("[1 2]", 3, (1, 3), "expected ',' or ']', found '2'"),
        ("{\"a\" 1}", 5, (1, 5), "expected ':', found '1'"),
        ("{\"a\":1,}", 7, (1, 7), "trailing comma is not allowed"),
        ("[1,]", 3, (1, 3), "trailing comma is not allowed"),
        ("{1:2}", 1, (1, 1), "expected a string key, found '1'"),
        ("tru", 0, (1, 0), "invalid literal \"tru\""),
        ("\"abc", 0, (1, 0), "unterminated string"),
        ("\"a\\x\"", 2, (1, 2), "invalid escape sequence"),
        ("/* x", 0, (1, 0), "unterminated block comment"),
        ("01", 0, (1, 0), "invalid number"),
        ("-", 0, (1, 0), "invalid number"),
        ("1.", 0, (1, 0), "invalid number"),
        ("\u{a0}1", 0, (1, 0), "unexpected character '\\u{a0}'"),
        (
            "[1] 2",
            4,
            (1, 4),
            "unexpected trailing content: the source holds more than one document",
        ),
        (
            "{\n  \"a\": 1,\n  \"b\" 2\n}",
            18,
            (3, 6),
            "expected ':', found '2'",
        ),
    ];
    for &(src, offset, lc, message) in cases {
        let err = parse(src).unwrap_err();
        assert_eq!(err.kind, Syntax, "{src:?}");
        assert_eq!(usize::from(err.offset), offset, "{src:?}");
        assert_eq!(err.line_col(src), lc, "{src:?}");
        assert_eq!(err.message, message, "{src:?}");
        assert_eq!(err.to_string(), format!("{message} at byte {offset}"));
    }
}

#[test]
fn depth_limit() {
    let max = ParseOptions::DEFAULT_MAX_DEPTH;
    let src = "[".repeat(max + 1);
    let err = parse(&src).unwrap_err();
    assert_eq!(err.kind, DepthLimit { max_depth: max });
    assert_eq!(usize::from(err.offset), max);
    assert_eq!(err.message, "nesting deeper than 128 levels");
    let opts = ParseOptions::default().with_max_depth(3);
    let err = parse_with("[[[[]]]]", &opts).unwrap_err();
    assert_eq!(err.kind, DepthLimit { max_depth: 3 });
    assert_eq!(usize::from(err.offset), 3);
    assert_eq!(err.to_string(), "nesting deeper than 3 levels at byte 3");
}

#[test]
fn recovered_errors_in_source_order_with_messages() {
    let src = "{\n  \"a\": @,\n  \"b\" 2,\n  \"c\": [1 2],\n}";
    let (tree, errors) = parse_recover(src);
    assert_eq!(tree.emit(), src);
    let got: Vec<_> = errors
        .iter()
        .map(|e| (e.line_col(src), e.message.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ((2, 7), "unexpected character '@'"),
            ((3, 6), "expected ':', found '2'"),
            ((4, 10), "expected ',' or ']', found '2'"),
            ((5, 0), "trailing comma is not allowed"),
        ]
    );
    assert!(errors.iter().all(|e| e.kind == Syntax));
}

#[test]
fn too_many_errors_ends_the_list() {
    let src = "[".to_string() + &"@,".repeat(500) + "]";
    let (tree, errors) = parse_recover(&src);
    assert_eq!(tree.emit(), src);
    assert_eq!(errors.len(), ParseOptions::MAX_ERRORS + 1);
    let last = errors.last().unwrap();
    assert_eq!(last.kind, TooManyErrors);
    assert!(last.message.starts_with("too many errors"));
    assert!(
        errors[..ParseOptions::MAX_ERRORS]
            .iter()
            .all(|e| e.kind == Syntax)
    );
}

#[test]
fn value_errors() {
    let src = "[\n  \"\\ud800\"]";
    let err = Value::from_tree(&parse(src).unwrap()).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::LoneSurrogate);
    assert_eq!(u32::from(err.offset), 4);
    assert_eq!(err.line_col(src), (2, 2));
    assert_eq!(&src[err.text_range().unwrap()], "\"\\ud800\"");
    assert_eq!(err.message, "string holds a lone surrogate escape");
    assert_eq!(
        err.to_string(),
        "string holds a lone surrogate escape at byte 4"
    );

    let Error::Parse(err) = Value::parse("[1,").unwrap_err() else {
        panic!("a parse error")
    };
    assert_eq!(err.kind, Syntax);
    assert_eq!(err.message, "expected a value, found end of input");
    assert_eq!(err.line_col("[1,"), (1, 3));
    let err = Value::parse("\"\\ud800\"").unwrap_err();
    assert!(matches!(&err, Error::Value(e) if e.kind == ValueErrorKind::LoneSurrogate));
    assert_eq!(
        err.to_string(),
        "string holds a lone surrogate escape at byte 0"
    );

    let tree = crate::parse_with(
        "1 2",
        &ParseOptions::default().with_multiple_documents(true),
    )
    .unwrap();
    let err = Value::from_tree(&tree).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::MultipleDocuments);
    assert_eq!(u32::from(err.offset), 2);
    assert!(err.text_range().unwrap().is_empty());
    assert_eq!(err.line_col("1 2"), (1, 2));

    let (tree, _) = parse_recover("{\"a\":}");
    let err = Value::from_tree(&tree).unwrap_err();
    assert_eq!(err.kind, ValueErrorKind::NoValue);
    assert_eq!(err.message, "member has no value");
}

#[test]
fn edit_errors() {
    let mut t = parse("{\"a\": [1, 2], \"s\": \"x\"}").unwrap();
    let go = |t: &mut crate::SyntaxTree, r: Result<(), EditError>| {
        let e = r.unwrap_err();
        (e.to_string(), t.emit())
    };
    let before = t.emit();
    let r = edit::remove(&mut t, &[Seg::key("zz")]);
    assert_eq!(
        go(&mut t, r),
        ("nothing at $.\"zz\"".to_string(), before.clone())
    );
    let r = edit::set(
        &mut t,
        &[Seg::key("a"), Seg::Index(9)],
        "1",
        &Default::default(),
    );
    assert_eq!(
        go(&mut t, r),
        (
            "index 9 is out of range for 2 items at $.\"a\"".to_string(),
            before.clone()
        )
    );
    let r = edit::set(
        &mut t,
        &[Seg::key("a"), Seg::key("k")],
        "1",
        &Default::default(),
    );
    assert_eq!(
        go(&mut t, r),
        (
            "$.\"a\": expected a mapping, found a sequence".to_string(),
            before.clone()
        )
    );
    let r = edit::insert_member(
        &mut t,
        &[Seg::key("a")],
        "k",
        "1",
        None,
        &Default::default(),
    );
    assert!(matches!(
        r,
        Err(EditError::WrongKind(e)) if e.expected == [crate::NodeKind::Mapping]
    ));
    let r = edit::insert_member(&mut t, &[], "s", "1", None, &Default::default());
    assert_eq!(
        go(&mut t, r),
        ("key \"s\" already exists at $".to_string(), before.clone())
    );
    let r = edit::set(&mut t, &[Seg::key("a")], "[1,]", &Default::default());
    let (msg, text) = go(&mut t, r);
    assert_eq!(
        msg,
        "invalid value: trailing comma is not allowed (at byte 3 of the input)"
    );
    assert_eq!(text, before);
    let r = edit::remove(&mut t, &[]);
    assert_eq!(
        go(&mut t, r),
        (
            "cannot remove the document's value: it is not an item of a container".to_string(),
            before.clone()
        )
    );
    let r = edit::insert_element(&mut t, &[Seg::key("a")], "9", Some(5), &Default::default());
    assert_eq!(
        go(&mut t, r),
        (
            "index 5 is out of range for 2 items at $.\"a\"".to_string(),
            before.clone()
        )
    );
    let r = edit::rename_key(&mut t, &[Seg::key("a")], "s");
    assert_eq!(
        go(&mut t, r),
        ("key \"s\" already exists at $".to_string(), before.clone())
    );
    let r = edit::set(
        &mut t,
        &[Seg::key("a")],
        &Value::Null,
        &LayoutOptions::default().with_indent(99),
    );
    assert_eq!(go(&mut t, r).0, "indent 99 is too wide: the limit is 16");
    let mut deep = Value::Null;
    for _ in 0..200 {
        deep = Value::Array(vec![deep]);
    }
    let r = edit::set(&mut t, &[Seg::key("a")], &deep, &Default::default());
    assert_eq!(
        go(&mut t, r),
        (
            "invalid value: the value nests deeper than the document's limit of 128 levels"
                .to_string(),
            before
        )
    );
}

#[test]
fn comment_errors() {
    let mut t = parse("[1, 2]").unwrap();
    let no_position = CommentErrorKind::NoSlot { instead: None };
    for (path, pos) in [
        (vec![Seg::Index(0)], CommentSlot::Trailing),
        (vec![Seg::Index(1)], CommentSlot::Leading),
        (vec![Seg::Index(0)], CommentSlot::Key),
    ] {
        let EditError::Comment(e) =
            crate::tests::common::set_comment(&mut t, &path, pos, "x").unwrap_err()
        else {
            panic!("a comment error")
        };
        assert_eq!(e.kind, no_position);
        assert_eq!(e.slot, pos);
    }

    let e = crate::tests::common::set_comment(&mut t, &[Seg::Index(7)], CommentSlot::Leading, "x")
        .unwrap_err();
    assert_eq!(
        e,
        EditError::IndexOutOfRange(crate::IndexOutOfRange::new(vec![], 7, 2))
    );

    let mut t = parse("{\"a\":\n  1, \"b\": 2}").unwrap();
    let EditError::Comment(e) =
        edit::set_trailing_comment(&mut t, &[Seg::key("a")], "x").unwrap_err()
    else {
        panic!("a comment error")
    };
    assert_eq!(e.slot, CommentSlot::Trailing);
    assert_eq!(
        e.kind,
        CommentErrorKind::NoSlot {
            instead: Some(CommentSlot::Key)
        }
    );
    edit::set_key_comment(&mut t, &[Seg::key("a")], "x").unwrap();
    assert_eq!(t.emit(), "{\"a\": // x\n  1, \"b\": 2}");
    let mut t = parse("[\n  1\n]").unwrap();
    let EditError::Comment(e) =
        crate::tests::common::set_comment(&mut t, &[Seg::Index(0)], CommentSlot::Trailing, "a\nb")
            .unwrap_err()
    else {
        panic!("a comment error")
    };
    assert_eq!(e.kind, CommentErrorKind::LineBreak);
    assert_eq!(
        e.to_string(),
        "cannot set a trailing comment: a trailing comment is one line"
    );
    assert_eq!(t.emit(), "[\n  1\n]");
}

#[test]
fn build_errors() {
    let wide = LayoutOptions::default().with_indent(17);
    let err = Value::Null.to_json_string_with(&wide).unwrap_err();
    assert_eq!(err.to_string(), "indent 17 is too wide: the limit is 16");
    assert!(matches!(err, BuildError::Layout(_)));
    let mut deep = Value::Null;
    for _ in 0..129 {
        deep = Value::Array(vec![deep]);
    }
    let err = deep.build().unwrap_err();
    assert_eq!(err, BuildError::TooDeep { max_depth: 128 });
    assert_eq!(err.to_string(), "value nests deeper than 128 levels");
}

#[test]
fn line_col_clamps_past_the_end() {
    let err = parse("[1,").unwrap_err();
    assert_eq!(err.line_col("[1,"), (1, 3));
    assert_eq!(err.line_col(""), (1, 0));
}

#[test]
fn ambiguous_keys_are_reported_not_guessed() {
    let src = r#"{"a": 1, "k": 2, "o": {"k": 1}, "k": 3}"#;
    let mut t = parse(src).unwrap();
    let want = EditError::AmbiguousKey(crate::AmbiguousKey::new(
        vec![],
        "k",
        crate::Occurrence::new(1, crate::TextRange::new(9.into(), 12.into())),
        crate::Occurrence::new(3, crate::TextRange::new(32.into(), 35.into())),
    ));
    let k = [Seg::key("k")];
    assert_eq!(
        edit::set(&mut t, &k, "9", &Default::default()).unwrap_err(),
        want
    );
    assert_eq!(edit::remove(&mut t, &k).unwrap_err(), want);
    assert_eq!(edit::rename_key(&mut t, &k, "z").unwrap_err(), want);
    assert_eq!(edit::move_member(&mut t, &k, 0).unwrap_err(), want);
    assert_eq!(
        edit::set_leading_comment(&mut t, &k, "c").unwrap_err(),
        want
    );
    assert_eq!(
        edit::set(
            &mut t,
            &[Seg::key("k"), Seg::Index(0)],
            "9",
            &Default::default()
        )
        .unwrap_err(),
        want
    );
    assert_eq!(
        want.to_string(),
        "key \"k\" occurs more than once at $ (entry 1 (byte 9) and entry 3 (byte 32)); \
         address one by position"
    );
    assert_eq!(crate::Classify::class(&want), crate::ErrorClass::Ambiguous);

    assert_eq!(
        edit::insert_member(&mut t, &[], "k", "1", None, &Default::default()).unwrap_err(),
        EditError::KeyExists(crate::KeyExists::new(vec![], "k"))
    );
    assert_eq!(
        edit::rename_key(&mut t, &[Seg::key("a")], "k").unwrap_err(),
        EditError::KeyExists(crate::KeyExists::new(vec![], "k"))
    );

    assert_eq!(t.emit(), src);
    edit::set(&mut t, &[Seg::key("a")], "0", &Default::default()).unwrap();
    edit::set(
        &mut t,
        &[Seg::key("o"), Seg::key("k")],
        "7",
        &Default::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), r#"{"a": 0, "k": 2, "o": {"k": 7}, "k": 3}"#);

    assert!(matches!(
        crate::ast::get(&t, &k),
        Err(crate::ast::KeyError::Ambiguous(_))
    ));
    assert!(matches!(
        crate::ast::leading_comment(&t, &k),
        Err(crate::PathError::AmbiguousKey(_))
    ));

    edit::set(&mut t, &[Seg::Index(3)], "30", &Default::default()).unwrap();
    assert_eq!(t.emit(), r#"{"a": 0, "k": 2, "o": {"k": 7}, "k": 30}"#);
}

#[test]
fn positions_count_every_kind_of_line_break() {
    use crate::{TextSize, line_col};
    let at = |src: &str, off: u32| line_col(TextSize::from(off), src);

    assert_eq!(at("[1,\r2,\r\n3]", 4), (2, 0));
    assert_eq!(at("[1,\r2,\r\n3]", 8), (3, 0));
    assert_eq!(at("a\nb", 2), (2, 0));

    assert_eq!(at("[\"é\"]", 3), (1, 2));

    assert_eq!(at("ab", 99), (1, 2));
}

#[test]
fn parse_errors_have_a_range_to_underline() {
    let src = "[1, @oops, 3]";
    let err = parse(src).unwrap_err();
    assert_eq!(u32::from(err.offset), 4);
    assert_eq!(&src[err.text_range(src)], "@oops,");

    let err = parse("[1,").unwrap_err();
    assert!(err.text_range("[1,").is_empty());
}
