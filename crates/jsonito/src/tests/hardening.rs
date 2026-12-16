use crate::{
    EditError, ParseErrorKind, ParseOptions, Seg, Value, ValueErrorKind, ast, edit, parse,
    parse_recover, parse_recover_with, parse_with,
};

fn multi() -> ParseOptions {
    ParseOptions::default().with_multiple_documents(true)
}

type Shape = (&'static str, fn(usize) -> String);
const SHAPES: &[Shape] = &[
    ("arrays", |n| format!("{}{}", "[".repeat(n), "]".repeat(n))),
    ("objects", |n| {
        format!("{}1{}", "{\"a\":".repeat(n), "}".repeat(n))
    }),
    ("alternating", |n| {
        let (mut open, mut close) = (String::new(), String::new());
        for i in 0..n {
            if i % 2 == 0 {
                open.push('[');
                close.insert(0, ']');
            } else {
                open.push_str("{\"k\":");
                close.insert(0, '}');
            }
        }
        format!("{open}0{close}")
    }),
];

#[test]
fn the_limit_is_exact_for_every_shape() {
    let max = ParseOptions::DEFAULT_MAX_DEPTH;
    for (name, shape) in SHAPES {
        let at = shape(max);
        let tree = parse(&at).unwrap_or_else(|e| panic!("{name} at the limit: {e}"));
        assert_eq!(tree.emit(), at);

        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(v.depth(), max, "{name}");
        assert_eq!(v.to_compact().len(), at.len(), "{name}");
        assert!(v.build().is_ok(), "{name}");

        let over = shape(max + 1);
        let err = parse(&over).unwrap_err();
        assert_eq!(
            err.kind,
            ParseErrorKind::DepthLimit { max_depth: max },
            "{name}"
        );

        let offset = usize::from(err.offset);
        assert!(over[offset..].starts_with(['[', '{']), "{name}: {offset}");
    }
}

#[test]
fn huge_depth_is_an_error_not_a_crash() {
    for (name, shape) in SHAPES {
        let src = shape(1_000_000);
        let e = parse(&src).unwrap_err();
        assert!(
            matches!(e.kind, ParseErrorKind::DepthLimit { .. }),
            "{name}"
        );
        let (tree, errors) = parse_recover(&src);
        assert_eq!(tree.emit(), src, "{name}");
        assert!(!errors.is_empty());
        assert!(errors.len() <= ParseOptions::MAX_ERRORS + 1);
    }

    let src = "[".repeat(1_000_000);
    assert!(parse(&src).is_err());
    assert_eq!(parse_recover(&src).0.emit(), src);
    let src = "{\"a\":".repeat(300_000);
    assert_eq!(parse_recover(&src).0.emit(), src);
}

#[test]
fn raised_limits_work_given_a_stack() {
    crate::tests::common::with_big_stack(|| {
        let opts = ParseOptions::default().with_max_depth(20_000);
        let src = "[".repeat(20_000) + &"]".repeat(20_000);
        let tree = parse_with(&src, &opts).unwrap();
        assert_eq!(tree.emit(), src);
        assert!(parse_with(&format!("[{src}]"), &opts).is_err());
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(v.depth(), 20_000);

        assert!(v.to_json_string().is_err());

        let mut tree = tree;
        let path = vec![Seg::Index(0); 19_999];
        edit::insert_element(&mut tree, &path, "1", None, &Default::default()).unwrap();
    });
}

#[test]
fn each_document_starts_again_at_depth_zero() {
    let max = ParseOptions::DEFAULT_MAX_DEPTH;
    let doc = "[".repeat(max) + &"]".repeat(max) + "\n";
    let src = doc.repeat(3);
    assert!(parse_with(&src, &multi()).is_ok());
}

#[test]
fn edits_cannot_push_a_tree_past_the_limit() {
    let max = ParseOptions::DEFAULT_MAX_DEPTH;
    let mut tree = parse(&("[".repeat(max) + &"]".repeat(max))).unwrap();
    let path = vec![Seg::Index(0); max - 1];
    let before = tree.emit();
    for text in ["[]", "[1]", "{\"a\": 1}"] {
        let err =
            edit::insert_element(&mut tree, &path, text, None, &Default::default()).unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
    }
    assert_eq!(tree.emit(), before);
    edit::insert_element(&mut tree, &path, "1", None, &Default::default()).unwrap();
}

#[test]
fn recovery_holds_every_byte_of_hostile_text() {
    let long_a = "a".repeat(100_000);
    let cases: Vec<String> = vec![
        String::new(),
        "\0".into(),
        "\u{feff}".into(),
        "\u{feff}\u{feff}[]".into(),
        "[\u{feff}]".into(),
        "\u{a0}".into(),
        "\u{2028}[]".into(),
        "\r\r\n\n".into(),
        "/*".into(),
        "/**/".into(),
        "/* /* */ */".into(),
        "//".into(),
        "///\n///".into(),
        "\"".into(),
        "\"\\".into(),
        "\"\\u".into(),
        "\"\\ud800\\u".into(),
        "{\"a\"".into(),
        "{\"a\":".into(),
        "[1,".into(),
        ",,,,".into(),
        "]]]]".into(),
        "}}}}".into(),
        "[}{]".into(),
        "{\"a\":1}}}".into(),
        "[1]]]".into(),
        "-".into(),
        "-0e".into(),
        "1.e1".into(),
        "0x10".into(),
        "tru".into(),
        "nulll".into(),
        "[nul, tru, fals]".into(),
        "\u{1F600}\u{1F600}".into(),
        format!("[\"{long_a}"),
        format!("[{long_a}]"),
        format!("{{\"{long_a}\": }}"),
        "{\"a\": 1, \"a\": 2, \"a\": 3}".into(),
        "[\"\u{1}\"]".into(),
        "\u{7f}".into(),
    ];
    for src in &cases {
        for opts in [ParseOptions::default(), multi()] {
            let (tree, errors) = parse_recover_with(src, &opts);
            let shown: String = src.chars().take(40).collect();
            assert_eq!(&tree.emit(), src, "{shown:?}");
            assert_eq!(
                errors.is_empty(),
                parse_with(src, &opts).is_ok(),
                "{shown:?}: {errors:?}"
            );
            for e in &errors {
                assert!(usize::from(e.offset) <= src.len(), "{shown:?}: {e}");

                let _ = e.line_col(src);
            }

            let _ = Value::from_tree(&tree);
            let _ = Value::from_stream(&tree);
        }
    }
}

#[test]
fn every_prefix_of_a_document_is_held() {
    let src = "\u{feff}// head\n{\"a\": [1, 2.5e3, \"x\\u00e9\\n\", true, null], /* c */ \"b\": {\"c\": {}}}\n// tail\n";
    for end in (0..=src.len()).filter(|&i| src.is_char_boundary(i)) {
        let p = &src[..end];
        let (tree, errors) = parse_recover(p);
        assert_eq!(tree.emit(), p);
        assert_eq!(errors.is_empty(), parse(p).is_ok(), "{p:?}");
    }

    for (i, c) in src.char_indices() {
        let mut m = src.to_string();
        m.replace_range(i..i + c.len_utf8(), "");
        let (tree, errors) = parse_recover(&m);
        assert_eq!(tree.emit(), m);
        assert_eq!(errors.is_empty(), parse(&m).is_ok(), "{m:?}");
    }
}

#[test]
fn error_count_is_bounded() {
    for src in [
        "@\n".repeat(100_000),
        "[".to_string() + &"1 ".repeat(100_000) + "]",
        "{".to_string() + &"\"a\" 1,".repeat(100_000) + "}",
        "\"\n".repeat(100_000),
        "/* ".repeat(100_000),
    ] {
        for opts in [ParseOptions::default(), multi()] {
            let (tree, errors) = parse_recover_with(&src, &opts);
            assert_eq!(tree.emit(), src);
            assert!(errors.len() <= ParseOptions::MAX_ERRORS + 1);
            if errors.len() == ParseOptions::MAX_ERRORS + 1 {
                let last = errors.last().unwrap();
                assert_eq!(last.kind, ParseErrorKind::TooManyErrors);

                let tail = tree.root().last_token().unwrap();
                assert_eq!(tail.kind(), crate::SyntaxKind::ERROR);
                assert_eq!(
                    usize::from(tail.text_range().start()),
                    usize::from(last.offset)
                );
            }
        }
    }
}

#[test]
fn numbers_of_any_size_keep_their_spelling() {
    let digits = "9".repeat(100_000);
    for n in [
        "0".to_string(),
        "-0".into(),
        "1e999999".into(),
        "-1E-999999".into(),
        "123456789012345678901234567890".into(),
        "0.000000000000000000000000000001".into(),
        digits.clone(),
        format!("0.{digits}"),
        format!("1e{digits}"),
    ] {
        let tree = parse(&n).unwrap();
        let v = Value::from_tree(&tree).unwrap();
        assert_eq!(v.to_compact(), n);
        assert_eq!(Value::number(&n).unwrap().to_compact(), n);
    }

    let big = Value::parse("123456789012345678901234567890").unwrap();
    assert_eq!(big.as_i64(), None);
    assert_eq!(big.as_u64(), None);
    assert!(big.as_f64().is_some());
    assert_eq!(Value::parse("1e999").unwrap().as_f64(), None);
    assert_eq!(Value::parse(&digits).unwrap().as_f64(), None);
}

#[test]
fn strings_of_any_size_and_content() {
    let long = "x".repeat(1_000_000);
    let src = format!("\"{long}\"");
    let tree = parse(&src).unwrap();
    assert_eq!(
        Value::from_tree(&tree).unwrap().as_str(),
        Some(long.as_str())
    );
    let escaped = "\\u00e9".repeat(100_000);
    let src = format!("[\"{escaped}\"]");
    let v = Value::parse(&src).unwrap();
    assert_eq!(
        v.get_index(0).and_then(Value::as_str),
        Some("é".repeat(100_000).as_str())
    );

    for (src, at) in [
        ("\"a\u{1}\"", 2),
        ("\"\\q\"", 1),
        ("\"\\u12g4\"", 1),
        ("\"a\nb\"", 2),
    ] {
        let e = parse(src).unwrap_err();
        assert_eq!(usize::from(e.offset), at, "{src:?}");
    }
}

#[test]
fn lone_surrogates_are_syntax_but_not_values() {
    for src in [
        r#""\ud800""#,
        r#""\udc00""#,
        r#""\ud800\u0041""#,
        r#""\udc00\ud800""#,
        r#"{"\ud800": 1}"#,
    ] {
        let tree = parse(src).unwrap();
        assert_eq!(tree.emit(), src);
        assert_eq!(
            Value::from_tree(&tree).unwrap_err().kind,
            ValueErrorKind::LoneSurrogate,
            "{src}"
        );
    }

    assert_eq!(
        Value::parse(r#""\ud83d\ude00""#).unwrap().as_str(),
        Some("😀")
    );

    let mut tree = parse(r#"{"k": "\ud800", "n": 1}"#).unwrap();
    edit::set(&mut tree, &[Seg::key("n")], "2", &Default::default()).unwrap();
    assert_eq!(tree.emit(), r#"{"k": "\ud800", "n": 2}"#);
}

#[test]
fn many_documents_and_many_comments() {
    let src = "1\n".repeat(200_000);
    let tree = parse_with(&src, &multi()).unwrap();
    assert_eq!(ast::documents(&tree).count(), 200_000);
    let src = "// c\n".repeat(200_000) + "[]";
    let tree = parse(&src).unwrap();
    assert_eq!(tree.emit(), src);

    let c = crate::tests::common::comment(&tree, &[], crate::CommentSlot::Leading).unwrap();
    assert_eq!(c.lines().count(), 200_000);
}

#[test]
fn edits_on_degenerate_trees() {
    let mut t = parse("{}").unwrap();
    for i in 0..200 {
        edit::insert_member(
            &mut t,
            &[],
            &format!("k{i}"),
            "[]",
            None,
            &Default::default(),
        )
        .unwrap();
        edit::insert_element(
            &mut t,
            &[Seg::key(&format!("k{i}"))],
            "{}",
            None,
            &Default::default(),
        )
        .unwrap();
    }
    assert!(parse(&t.emit()).is_ok());
    let mut t = parse("[\r1,\r2\r]").unwrap();
    edit::insert_element(&mut t, &[], "3", None, &Default::default()).unwrap();
    assert_eq!(t.emit(), "[\r1,\r2,\r3\r]");
    edit::remove(&mut t, &[Seg::Index(0)]).unwrap();
    assert_eq!(t.emit(), "[\r2,\r3\r]");
}

fn deep_value(n: usize) -> Value {
    let mut v = Value::Null;
    for i in 0..n {
        v = if i % 2 == 0 {
            Value::Array(vec![v])
        } else {
            Value::Object(vec![("k".into(), v)])
        };
    }
    v
}

fn dismantle(v: Value) {
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(items) => stack.extend(items),
            Value::Object(members) => stack.extend(members.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

#[test]
fn user_built_deep_values_never_overflow_the_stack() {
    ito_testkit::with_stack(256 * 1024, || {
        let n = 1_000_000;
        let v = deep_value(n);
        assert_eq!(v.depth(), n);

        assert!(matches!(
            v.to_json_string(),
            Err(crate::BuildError::TooDeep { max_depth: 128 })
        ));
        assert!(v.build().is_err());
        assert!(Value::to_multi_string(std::slice::from_ref(&v)).is_err());

        let compact = v.to_compact();
        assert_eq!(compact.len(), v.to_string().len());
        assert!(
            compact.starts_with("{\"k\":[{\"k\":["),
            "{}",
            &compact[..20]
        );

        let mut tree = parse("[1]").unwrap();
        let err = edit::set(&mut tree, &[Seg::Index(0)], &v, &Default::default()).unwrap_err();
        assert!(matches!(err, EditError::InvalidInput(_)), "{err}");
        assert_eq!(tree.emit(), "[1]");
        dismantle(v);
    });
}

#[test]
fn a_tree_remembers_its_parse_options() {
    let opts = ParseOptions::default().with_max_depth(2);
    let mut tree = parse_with("[[1]]", &opts).unwrap();
    assert_eq!(tree.parse_options(), &opts);
    for err in [
        edit::set(
            &mut tree,
            &[Seg::Index(0), Seg::Index(0)],
            "[2]",
            &Default::default(),
        ),
        edit::set(
            &mut tree,
            &[Seg::Index(0), Seg::Index(0)],
            &Value::Array(vec![]),
            &Default::default(),
        ),
    ] {
        assert!(matches!(err, Err(EditError::InvalidInput(_))), "{err:?}");
    }
    assert_eq!(tree.emit(), "[[1]]");
    edit::set(
        &mut tree,
        &[Seg::Index(0), Seg::Index(0)],
        "2",
        &Default::default(),
    )
    .unwrap();

    let mut tree = parse_with("1\n2\n", &multi()).unwrap();
    edit::set(&mut tree, &[Seg::Document(1)], "[3]", &Default::default()).unwrap();
    assert_eq!(tree.emit(), "1\n[3]\n");
}
