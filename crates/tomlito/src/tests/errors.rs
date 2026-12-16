use crate::edit;
use crate::{
    EditError, NotFound, ParseErrorKind, ParseOptions, Seg, SegBuf, Value, ValueErrorKind, parse,
    parse_recover, parse_with,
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
