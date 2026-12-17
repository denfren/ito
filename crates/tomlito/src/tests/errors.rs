use crate::edit;
use crate::{
    Classify, EditError, ErrorClass, LayoutOptions, NotFound, ParseError, ParseErrorKind,
    ParseOptions, Seg, SegBuf, Value, ValueErrorKind, parse, parse_recover, parse_with,
};

fn parse_err(src: &str) -> (ParseErrorKind, u32, (u32, u32), String) {
    let e = parse(src).expect_err("must fail");
    (e.kind, u32::from(e.offset), e.line_col(src), e.to_string())
}

#[test]
fn syntax_errors() {
    let cases: &[(&str, u32, (u32, u32), &str)] = &[
        ("a = ", 4, (1, 4), "expected a value at byte 4"),
        (
            "a = 1\nb = 1x\n",
            10,
            (2, 4),
            "invalid integer in \"1x\" at byte 10",
        ),
        (
            "[a\n",
            2,
            (1, 2),
            "expected `]` to close the table header at byte 2",
        ),
        ("a = [1,\n", 4, (1, 4), "unterminated array at byte 4"),
        ("a = \"x\n", 4, (1, 4), "unterminated string at byte 4"),
    ];
    for (src, off, lc, msg) in cases {
        assert_eq!(
            parse_err(src),
            (ParseErrorKind::Syntax, *off, *lc, msg.to_string()),
            "{src:?}"
        );
    }
}

#[test]
fn depth_limit() {
    let e = parse_with("a=[[[[1]]]]", &ParseOptions::default().with_max_depth(2))
        .err()
        .unwrap();
    assert_eq!(e.kind, ParseErrorKind::DepthLimit { max_depth: 2 });
    assert_eq!(e.to_string(), "nested deeper than 2 levels at byte 4");
}

#[test]
fn too_many_errors_is_last_and_bounded() {
    let (_, errs) = parse_recover(&"x = \n".repeat(150));

    assert_eq!(errs.len(), ParseOptions::MAX_ERRORS + 1);
    let last = errs.last().unwrap();
    assert_eq!(last.kind, ParseErrorKind::TooManyErrors);
    assert_eq!(
        last.to_string(),
        "more than 100 errors, giving up at byte 500"
    );
    assert!(
        errs[..errs.len() - 1]
            .iter()
            .all(|e| e.kind == ParseErrorKind::Syntax)
    );
}

#[test]
fn line_col_clamps_past_the_end() {
    let e = parse("a = ").err().unwrap();
    assert_eq!(e.line_col(""), (1, 0));
    assert_eq!(e.line_col("a = \n\nzz"), (1, 4));
}

#[test]
fn value_errors() {
    type Case<'a> = (&'a str, ValueErrorKind, u32, (u32, u32), &'a str);
    let cases: &[Case] = &[
        (
            "a = 1\na = 2\n",
            ValueErrorKind::DuplicateKey,
            6,
            (2, 0),
            "duplicate key `a` at byte 6",
        ),
        (
            "[a]\n[a]\n",
            ValueErrorKind::Redefined,
            5,
            (2, 1),
            "table `a` is defined twice at byte 5",
        ),
        (
            "a = 1\n[a]\n",
            ValueErrorKind::NotATable,
            7,
            (2, 1),
            "`a` is a value, not a table at byte 7",
        ),
        (
            "a.b = 1\n[a]\n",
            ValueErrorKind::Redefined,
            9,
            (2, 1),
            "table `a` is defined twice at byte 9",
        ),
        (
            "a = {b=1}\n[a.c]\n",
            ValueErrorKind::NotATable,
            11,
            (2, 1),
            "`a` is a value, not a table at byte 11",
        ),
    ];
    for (src, kind, off, lc, msg) in cases {
        let tree = parse(src).unwrap();
        let e = Value::from_tree(&tree).expect_err("must fail");
        assert_eq!(e.kind, *kind, "{src:?}");
        assert_eq!(u32::from(e.offset), *off, "{src:?}");
        assert_eq!(e.line_col(src), *lc, "{src:?}");
        assert_eq!(e.to_string(), *msg, "{src:?}");
    }
}

#[test]
fn value_parse_reports_the_parse_error() {
    let e = Value::parse("a = ").err().unwrap();
    assert_eq!(e.to_string(), "expected a value at byte 4");
}

#[test]
fn edit_errors() {
    let mut t = parse("a = 1\n[t]\nx = 1\n").unwrap();
    let a = [Seg::key("a")];
    assert!(matches!(
        edit::set(&mut t, &a, "[1", &Default::default()),
        Err(EditError::InvalidInput(_))
    ));
    assert_eq!(
        edit::remove(&mut t, &[Seg::key("nope")]),
        Err(EditError::NotFound(NotFound::new(vec![SegBuf::from(
            "nope"
        )])))
    );
    assert_eq!(edit::remove(&mut t, &[]), Err(EditError::RemoveRoot));
    assert!(matches!(
        edit::set(
            &mut t,
            &[Seg::key("a"), Seg::key("b")],
            "1",
            &Default::default()
        ),
        Err(EditError::WrongKind(_))
    ));

    let e = edit::remove(&mut t, &[Seg::key("t"), Seg::Index(3)]).unwrap_err();
    assert_eq!(
        e.to_string(),
        "$.\"t\": expected a sequence, found a mapping"
    );

    assert_eq!(t.emit(), "a = 1\n[t]\nx = 1\n");
}

#[test]
fn golden_parse_errors_pin_kind_offset_position_message_and_display() {
    struct Golden {
        src: &'static str,
        kind: ParseErrorKind,
        off: u32,
        lc: (u32, u32),
        message: &'static str,
    }
    let cases = [
        Golden {
            src: "a = ",
            kind: ParseErrorKind::Syntax,
            off: 4,
            lc: (1, 4),
            message: "expected a value",
        },
        Golden {
            src: "a = 1\nb = 1x\n",
            kind: ParseErrorKind::Syntax,
            off: 10,
            lc: (2, 4),
            message: "invalid integer in \"1x\"",
        },
        Golden {
            src: "[a\n",
            kind: ParseErrorKind::Syntax,
            off: 2,
            lc: (1, 2),
            message: "expected `]` to close the table header",
        },
        Golden {
            src: "a = [1,\n",
            kind: ParseErrorKind::Syntax,
            off: 4,
            lc: (1, 4),
            message: "unterminated array",
        },
        Golden {
            src: "a = \"x\n",
            kind: ParseErrorKind::Syntax,
            off: 4,
            lc: (1, 4),
            message: "unterminated string",
        },
        Golden {
            src: "a = 1979-02-30\n",
            kind: ParseErrorKind::Syntax,
            off: 4,
            lc: (1, 4),
            message: "day out of range in \"1979-02-30\"",
        },
        Golden {
            src: "a = \"\\q\"\n",
            kind: ParseErrorKind::Syntax,
            off: 5,
            lc: (1, 5),
            message: "invalid escape \\q",
        },
    ];
    for g in cases {
        let e = parse(g.src).unwrap_err();
        assert_eq!(e.kind, g.kind, "{:?}", g.src);
        assert_eq!(u32::from(e.offset), g.off, "{:?}", g.src);
        assert_eq!(e.line_col(g.src), g.lc, "{:?}", g.src);
        assert_eq!(e.message, g.message, "{:?}", g.src);
        assert_eq!(
            e.to_string(),
            format!("{} at byte {}", g.message, g.off),
            "{:?}",
            g.src
        );
    }

    let src = "a=[[[[1]]]]";
    let e = parse_with(src, &ParseOptions::default().with_max_depth(2)).unwrap_err();
    assert_eq!(e.kind, ParseErrorKind::DepthLimit { max_depth: 2 });
    assert_eq!(u32::from(e.offset), 4);
    assert_eq!(e.line_col(src), (1, 4));
    assert_eq!(e.message, "nested deeper than 2 levels");
    assert_eq!(e.to_string(), "nested deeper than 2 levels at byte 4");

    let src = "x = \n".repeat(150);
    let (_, errs) = parse_recover(&src);
    let last = errs.last().unwrap();
    assert_eq!(last.kind, ParseErrorKind::TooManyErrors);
    assert_eq!(u32::from(last.offset), 500);
    assert_eq!(last.line_col(&src), (101, 0));
    assert_eq!(last.message, "more than 100 errors, giving up");
    assert_eq!(
        last.to_string(),
        "more than 100 errors, giving up at byte 500"
    );
    assert!(last.text_range(&src).is_empty() || last.text_range(&src).start() == last.offset);
}

#[test]
fn golden_value_errors_pin_kind_offset_position_message_and_display() {
    type Case<'a> = (&'a str, ValueErrorKind, u32, (u32, u32), &'a str);
    let cases: &[Case] = &[
        (
            "a = 1\na = 2\n",
            ValueErrorKind::DuplicateKey,
            6,
            (2, 0),
            "duplicate key `a`",
        ),
        (
            "[a]\n[a]\n",
            ValueErrorKind::Redefined,
            5,
            (2, 1),
            "table `a` is defined twice",
        ),
        (
            "a = 1\n[a]\n",
            ValueErrorKind::NotATable,
            7,
            (2, 1),
            "`a` is a value, not a table",
        ),
        (
            "a.b = 1\n[a]\n",
            ValueErrorKind::Redefined,
            9,
            (2, 1),
            "table `a` is defined twice",
        ),
    ];
    for &(src, kind, off, lc, message) in cases {
        let e = Value::from_tree(&parse(src).unwrap()).unwrap_err();
        assert_eq!(e.kind, kind, "{src:?}");
        assert_eq!(u32::from(e.offset), off, "{src:?}");
        assert_eq!(e.line_col(src), lc, "{src:?}");
        assert_eq!(e.message, message, "{src:?}");
        assert_eq!(e.to_string(), format!("{message} at byte {off}"), "{src:?}");
        assert!(e.text_range().is_some_and(|r| r.start() == e.offset));
    }

    let src = "a = \nb = 1\n";
    let (tree, _) = parse_recover(src);
    let e = Value::from_tree(&tree).unwrap_err();
    assert_eq!(e.kind, ValueErrorKind::Recovered);
    assert_eq!(u32::from(e.offset), 0);
    assert_eq!(e.line_col(src), (1, 0));
    assert_eq!(e.message, "the tree holds text that did not parse");
    assert_eq!(
        e.to_string(),
        "the tree holds text that did not parse at byte 0"
    );
}

#[test]
fn golden_edit_errors_pin_class_and_display() {
    let mut t = parse("a = 1\n[t]\nx = 1\n").unwrap();
    let d = LayoutOptions::default();
    let cases: Vec<(EditError, ErrorClass, &str)> = vec![
        (
            edit::remove(&mut t, &[]).unwrap_err(),
            ErrorClass::InvalidInput,
            "cannot remove the document",
        ),
        (
            edit::remove(&mut t, &[Seg::key("nope")]).unwrap_err(),
            ErrorClass::Address,
            "nothing at $.\"nope\"",
        ),
        (
            edit::set(&mut t, &[Seg::key("a"), Seg::key("b")], "1", &d).unwrap_err(),
            ErrorClass::Address,
            "$.\"a\": expected a mapping, found a scalar",
        ),
        (
            edit::set(&mut t, &[Seg::key("a")], "[1", &d).unwrap_err(),
            ErrorClass::InvalidInput,
            "invalid value: unterminated array (at byte 0 of the input)",
        ),
        (
            edit::set(
                &mut t,
                &[Seg::key("a")],
                "1",
                &LayoutOptions::default().with_indent(99),
            )
            .unwrap_err(),
            ErrorClass::InvalidInput,
            "indent 99 is too wide: the limit is 32",
        ),
        (
            edit::insert_member(&mut t, &[], "a", "3", None, &d).unwrap_err(),
            ErrorClass::Conflict,
            "key \"a\" already exists at $",
        ),
    ];
    for (e, class, display) in cases {
        assert_eq!(e.class(), class, "{e:?}");
        assert_eq!(e.to_string(), display, "{e:?}");
    }

    let mut dup = parse("a = 1\na = 2\n").unwrap();
    let e = edit::set(&mut dup, &[Seg::key("a")], "3", &d).unwrap_err();
    assert_eq!(e.class(), ErrorClass::Ambiguous);
    assert_eq!(
        e.to_string(),
        "key \"a\" occurs more than once at $ (byte 0 and byte 6); address one by position"
    );
}

#[test]
fn parse_error_helper_pins_range_and_classification() {
    let e = ParseError::of(ParseErrorKind::TooLarge, 0, "too large");
    assert_eq!(e.kind, ParseErrorKind::TooLarge);
    assert_eq!(e.line_col("abc"), (1, 0));
    let r = e.text_range("abc");
    assert_eq!(r.start(), e.offset);
    assert!(!r.is_empty());
    assert_eq!(parse_err("a = ").0, ParseErrorKind::Syntax);
}
