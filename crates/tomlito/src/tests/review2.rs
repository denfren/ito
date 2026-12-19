use crate::edit::{self, TableStyle};
use crate::{
    Classify, CommentErrorKind, CommentSlot, Date, Datetime, EditError, ErrorClass, Float,
    InputKind, Key, KeyBuf, LayoutOptions, NodeKind, Offset, ParseErrorKind, ParseOptions, Seg,
    SegBuf, Table, Time, Value, ValueErrorKind, ast, parse, parse_recover, parse_with,
};
use proptest::prelude::*;

fn tree(s: &str) -> crate::SyntaxTree {
    parse(s).unwrap()
}

fn d() -> LayoutOptions {
    LayoutOptions::default()
}

#[test]
fn offsets_beyond_23_59_are_refused_and_display_cannot_overflow() {
    assert!(Offset::minutes(i16::MIN).is_err());
    assert!(Offset::minutes(24 * 60).is_err());
    assert!(Offset::minutes(-(23 * 60 + 59)).is_ok());
    let date = Date::new(1979, 5, 27).unwrap();
    let time = Time::new(7, 32, 0, 0).unwrap();

    let e = Datetime::new(Some(date), Some(time), Some(Offset::Minutes(i16::MIN))).unwrap_err();
    assert_eq!(e.kind, InputKind::Value);
    assert_eq!(e.class(), ErrorClass::InvalidInput);
    let ok = Datetime::new(Some(date), Some(time), Some(Offset::Minutes(-1439))).unwrap();
    assert_eq!(ok.to_string(), "1979-05-27T07:32:00-23:59");
}

#[test]
fn dates_and_times_are_checked() {
    assert!(Date::new(2024, 2, 29).is_ok());
    assert!(Date::new(2023, 2, 29).is_err());
    assert!(Date::new(1900, 2, 29).is_err());
    assert!(Date::new(2000, 2, 29).is_ok());
    assert!(Date::new(2024, 4, 31).is_err());
    assert!(Date::new(2024, 0, 1).is_err());
    assert!(Date::new(2024, 1, 0).is_err());
    assert!(Date::new(10_000, 1, 1).is_err());
    assert!(Time::new(25, 0, 0, 0).is_err());
    assert!(Time::new(0, 60, 0, 0).is_err());
    assert!(Time::new(0, 0, 61, 0).is_err());
    assert!(Time::new(23, 59, 60, 0).is_ok());

    assert!(Time::new(0, 0, 0, 2_000_000_000).is_err());
    assert!(Time::new(0, 0, 0, 999_999_999).is_ok());
}

#[test]
fn an_offset_needs_a_date_and_a_time() {
    let time = Time::new(1, 2, 3, 0).unwrap();
    let date = Date::new(2020, 1, 1).unwrap();
    assert!(Datetime::new(None, Some(time), Some(Offset::Z)).is_err());
    assert!(Datetime::new(Some(date), None, Some(Offset::Z)).is_err());
    assert!(Datetime::new(None, None, None).is_err());
    assert_eq!(Datetime::from(date).to_string(), "2020-01-01");
}

#[test]
fn every_constructible_datetime_writes_and_reads_back() {
    let date = Date::new(2020, 2, 29).unwrap();
    let time = Time::new(23, 59, 60, 120_000_000).unwrap();
    for dt in [
        Datetime::new(Some(date), Some(time), Some(Offset::Minutes(-420))).unwrap(),
        Datetime::new(Some(date), Some(time), Some(Offset::Z)).unwrap(),
        Datetime::new(Some(date), Some(time), None).unwrap(),
        Datetime::from(date),
        Datetime::from(time),
    ] {
        let mut t = Table::new();
        t.insert("d", Value::from(dt));
        let v = Value::Table(t);
        let text = v.to_toml_string().unwrap();
        assert_eq!(Value::parse(&text).unwrap(), v, "{text}");
        assert!(v.build().is_ok());
    }
    let read = Value::parse("d = 1979-05-27T07:32:00.5+01:30\n").unwrap();
    let dt = read.get("d").and_then(Value::as_datetime).unwrap();
    let (date, time) = (dt.date().unwrap(), dt.time().unwrap());
    assert_eq!((date.year(), date.month(), date.day()), (1979, 5, 27));
    assert_eq!(time.nanosecond(), 500_000_000);
    assert_eq!(dt.offset(), Some(Offset::Minutes(90)));
}

#[test]
fn hand_built_floats_write_and_read_back() {
    for f in [
        f64::NAN,
        0.0,
        -0.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e300,
        5e-324,
    ] {
        let mut t = Table::new();
        t.insert("f", Value::Float(Float::new(f)));
        let v = Value::Table(t);
        let text = v.to_toml_string().unwrap();
        let back = Value::parse(&text).unwrap();
        assert_eq!(back, v, "{text}");
        let got = back.get("f").and_then(Value::as_f64).unwrap();
        assert_eq!(
            got.is_sign_negative(),
            f.is_sign_negative() && !f.is_nan(),
            "{text}"
        );

        let mut tr = tree("a = 1\n");
        edit::set(&mut tr, &["a".into()], &Value::Float(Float::new(f)), &d()).unwrap();
        assert_eq!(Value::from_tree(&tr).unwrap().get("a"), v.get("f"));
    }
}

fn nested(n: usize) -> Value {
    let mut v = Value::from(1);
    for _ in 0..n {
        v = Value::Array(vec![v]);
    }
    v
}

#[test]
fn a_value_too_deep_where_it_lands_is_invalid_input() {
    let max = ParseOptions::DEFAULT_MAX_DEPTH;
    let mut t = tree("a = 1\n");

    let e = edit::set(&mut t, &["a".into()], &nested(max + 1), &d()).unwrap_err();
    assert!(
        matches!(&e, EditError::InvalidInput(i) if i.kind == InputKind::Value),
        "{e:?}"
    );
    assert_eq!(e.class(), ErrorClass::InvalidInput);

    edit::set(&mut t, &["a".into()], &nested(max), &d()).unwrap();

    let mut t = tree("[t]\nx = 1\n");
    let e = edit::set(&mut t, &["t".into(), "x".into()], &nested(max), &d()).unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");
    let e = edit::insert_member(&mut t, &["t".into()], "y", &nested(max), None, &d()).unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");

    let text = format!("{}1{}", "[".repeat(max), "]".repeat(max));
    let e = edit::set(&mut t, &["t".into(), "x".into()], text.as_str(), &d()).unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");
    assert_eq!(t.emit(), "[t]\nx = 1\n");

    let mut t = tree("a = [1]\n");
    let e = edit::insert_element(&mut t, &["a".into()], &nested(max), None, &d()).unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");
}

#[test]
fn a_tree_parsed_with_a_higher_limit_takes_deeper_values() {
    let options = ParseOptions::default().with_max_depth(300);
    let mut t = parse_with("[t]\nx = 1\n", &options).unwrap();
    assert_eq!(t.options().max_depth, 300);
    edit::set(&mut t, &["t".into(), "x".into()], &nested(200), &d()).unwrap();
    assert!(parse_with(&t.emit(), &options).is_ok());
    let e = edit::set(&mut t, &["t".into(), "x".into()], &nested(300), &d()).unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");
}

#[test]
fn recovery_reports_at_most_max_errors_plus_one() {
    for lines in [99, 100, 101, 102, 5000] {
        let (_, errs) = parse_recover(&"= 1\n".repeat(lines));
        let expected = if lines <= ParseOptions::MAX_ERRORS {
            lines
        } else {
            ParseOptions::MAX_ERRORS + 1
        };
        assert_eq!(errs.len(), expected, "{lines} broken lines");
        if lines > ParseOptions::MAX_ERRORS {
            assert_eq!(errs.last().unwrap().kind, ParseErrorKind::TooManyErrors);
            assert_eq!(
                errs.iter()
                    .filter(|e| e.kind == ParseErrorKind::TooManyErrors)
                    .count(),
                1
            );
        }
    }
}

#[test]
fn edits_next_to_errors_keep_the_old_errors_and_add_none() {
    let mut t = parse_recover("a = 1\nb = @\nc = 3\n").0;
    edit::set(&mut t, &["a".into()], "2", &d()).unwrap();
    edit::set(&mut t, &["z".into()], "9", &d()).unwrap();
    assert_eq!(t.emit(), "a = 2\nb = @\nc = 3\nz = 9\n");
    assert_eq!(parse_recover(&t.emit()).1.len(), 1);

    edit::set(&mut t, &["b".into()], "4", &d()).unwrap();
    assert!(parse(&t.emit()).is_ok());
}

type EditOp<'a> = dyn Fn(&mut crate::SyntaxTree) -> Result<(), EditError> + 'a;

#[test]
fn edit_fuzz_on_recovered_trees_never_reports_a_bug() {
    let broken = [
        "a = 1\nb = @\n[t]\nx = 1\n",
        "[t\nx = 1\n[u]\ny = [1, 2\n",
        "a = 1\na = 2\n[t]\n[t]\n",
        "x = {a = 1, a = 2}\ny = 2\n= 3\n",
        "[[a]]\nb = 1\n[a]\nc = 1\n",
        "k = \"unterminated\n[t]\nx = 1 # c\n",
    ];
    let paths: Vec<Vec<Seg>> = vec![
        vec!["a".into()],
        vec!["b".into()],
        vec!["t".into()],
        vec!["t".into(), "x".into()],
        vec!["u".into(), "y".into()],
        vec!["x".into(), "a".into()],
        vec!["y".into()],
        vec!["a".into(), 0.into()],
        vec!["new".into()],
        vec!["t".into(), "new".into()],
    ];
    for src in broken {
        let (base, errs) = parse_recover(src);
        for p in &paths {
            let ops: Vec<Box<EditOp>> = vec![
                Box::new(|t| edit::set(t, p, "7", &d())),
                Box::new(|t| edit::set(t, p, &Value::from("v"), &d())),
                Box::new(|t| edit::remove(t, p)),
                Box::new(|t| edit::insert_member(t, p, "q", "1", None, &d())),
                Box::new(|t| edit::insert_element(t, p, "1", None, &d())),
                Box::new(|t| edit::rename_key(t, p, "renamed")),
                Box::new(|t| edit::set_leading_comment(t, p, "c")),
                Box::new(|t| edit::set_trailing_comment(t, p, "c")),
                Box::new(|t| edit::remove_trailing_comment(t, p)),
                Box::new(|t| edit::restyle(t, p, TableStyle::Inline, &d())),
                Box::new(|t| edit::move_member(t, p, 0)),
            ];
            for op in &ops {
                let mut t = base.clone();
                match op(&mut t) {
                    Ok(()) => {
                        let after = parse_recover(&t.emit()).1;
                        assert!(
                            after.len() <= errs.len(),
                            "{src:?} {p:?}: {} -> {}\n{}",
                            errs.len(),
                            after.len(),
                            t.emit()
                        );
                    }
                    Err(e) => {
                        assert_ne!(e.class(), ErrorClass::Internal, "{src:?} {p:?}: {e}");
                        assert_eq!(t.emit(), src, "a refused edit changes nothing");
                    }
                }
            }
        }
    }
}

#[test]
fn lookups_work_on_trees_without_a_value() {
    let t = parse_recover("# c\na = 1 # t\nb = @\nb = 2\n").0;
    assert!(Value::from_tree(&t).is_err());
    assert!(ast::get(&t, &["a".into()]).unwrap().is_some());
    assert_eq!(
        ast::leading_comment(&t, &["a".into()]).unwrap().as_deref(),
        Some("c")
    );
    assert_eq!(
        ast::trailing_comment(&t, &["a".into()]).unwrap().as_deref(),
        Some("t")
    );
}

fn has_error_token(t: &crate::SyntaxTree) -> bool {
    t.root()
        .descendants_with_tokens()
        .any(|e| e.kind() == crate::SyntaxKind::ERROR)
}

fn rules_agree(src: &str) {
    let (t, _) = parse_recover(src);
    let decodes = Value::from_tree(&t).is_ok();
    let clean = ast::duplicates(&t).is_empty() && !has_error_token(&t);
    assert_eq!(decodes, clean, "{src:?}: {:?}", Value::from_tree(&t).err());
}

#[test]
fn duplicates_and_decoding_agree_on_the_corpus() {
    for case in crate::tests::common::cases() {
        if let Ok(src) = std::str::from_utf8(&case.toml) {
            rules_agree(src);
        }
    }
}

fn line() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "[a]",
        "[a.b]",
        "[b]",
        "[[a]]",
        "[[a.b]]",
        "[[c]]",
        "[a.b.c]",
        "a = 1",
        "b = 2",
        "a.b = 1",
        "a.c = 1",
        "b.c = 1",
        "c = { d = 1 }",
        "c.d = 1",
        "a = [1]",
        "b = {}",
        "d = { e.f = 1, e.g = 2 }",
        "d = { e = 1, e.f = 2 }",
        "x.y.z = 1",
        "[x.y]",
        "[x]",
    ])
}

proptest! {
    #[test]
    fn duplicates_and_decoding_agree_on_generated_documents(lines in prop::collection::vec(line(), 0..8)) {
        let src: String = lines.iter().map(|l| format!("{l}\n")).collect();
        rules_agree(&src);
    }
}

#[test]
fn strict_parse_reports_the_first_error() {
    let src = "a = @\nb = [\n[t\n";
    let first = parse(src).unwrap_err();
    assert_eq!(first, parse_recover(src).1[0]);
    assert_eq!(u32::from(first.offset), 4);
}

#[test]
fn comment_readers_say_none_for_no_comment_and_empty_for_a_bare_marker() {
    let t = tree("#\na = 1 #\nb = 2\n[s] #\n");
    let root = ast::root(&t);
    let entries: Vec<_> = root.entries().collect();
    assert_eq!(entries[0].leading_comment().as_deref(), Some(""));
    assert_eq!(entries[0].trailing_comment().as_deref(), Some(""));
    assert_eq!(entries[1].leading_comment(), None);
    assert_eq!(entries[1].trailing_comment(), None);

    for k in ["a", "b"] {
        let e = &entries[if k == "a" { 0 } else { 1 }];
        assert_eq!(
            ast::leading_comment(&t, &[k.into()]).unwrap(),
            e.leading_comment()
        );
        assert_eq!(
            ast::trailing_comment(&t, &[k.into()]).unwrap(),
            e.trailing_comment()
        );
    }
    let s = root.tables().next().unwrap();
    assert_eq!(s.trailing_comment().as_deref(), Some(""));
    assert_eq!(s.leading_comment(), None);
    assert_eq!(ast::key_comment(&t, &["a".into()]).unwrap(), None);
}

#[test]
fn comment_writes_follow_the_shared_contract() {
    let mut t = tree("a.b = 1\nc = 1\n");

    let e = edit::set_leading_comment(&mut t, &["a".into()], "x").unwrap_err();
    let EditError::Comment(c) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(c.slot, CommentSlot::Leading);
    assert!(matches!(c.kind, CommentErrorKind::NoSlot { .. }));
    assert_eq!(e.class(), ErrorClass::Unrepresentable);
    edit::remove_leading_comment(&mut t, &["a".into()]).unwrap();
    edit::remove_trailing_comment(&mut t, &["a".into()]).unwrap();

    assert!(matches!(
        edit::remove_leading_comment(&mut t, &["zz".into()]),
        Err(EditError::NotFound(_))
    ));

    edit::set_trailing_comment(&mut t, &["c".into()], "").unwrap();
    assert_eq!(t.emit(), "a.b = 1\nc = 1 #\n");
    assert_eq!(
        ast::trailing_comment(&t, &["c".into()]).unwrap().as_deref(),
        Some("")
    );

    let e = edit::set_trailing_comment(&mut t, &["c".into()], "x\ny").unwrap_err();
    assert_eq!(e.class(), ErrorClass::InvalidInput);

    let e = edit::set_key_comment(&mut t, &["c".into()], "x").unwrap_err();
    assert!(matches!(
        e,
        EditError::Comment(ref c) if c.kind == CommentErrorKind::NoSlot { instead: Some(CommentSlot::Trailing) }
    ));
    edit::remove_key_comment(&mut t, &["c".into()]).unwrap();
    assert_eq!(t.emit(), "a.b = 1\nc = 1 #\n");
}

#[test]
fn junk_after_a_header_says_so() {
    let e = parse("[a] x\n").unwrap_err();
    assert_eq!(e.message, "expected a newline after the table header");
    let e = parse("a = 1 x\n").unwrap_err();
    assert_eq!(e.message, "expected a newline after the value");
}

#[test]
fn value_errors_name_the_first_definition() {
    let cases = [
        ("a = 1\na = 2\n", ValueErrorKind::DuplicateKey, 0, 6),
        ("[t]\n[t]\n", ValueErrorKind::Redefined, 1, 5),
        ("a = 1\n[a]\n", ValueErrorKind::NotATable, 0, 7),
        (
            "[a.b]\nc = 1\n[a]\nb = 2\n",
            ValueErrorKind::DuplicateKey,
            1,
            16,
        ),
        ("a.b = 1\n[a]\n", ValueErrorKind::Redefined, 0, 9),
    ];
    for (src, kind, first, second) in cases {
        let e = Value::from_tree(&tree(src)).unwrap_err();
        assert_eq!(e.kind, kind, "{src:?}");
        assert_eq!(u32::from(e.offset), second, "{src:?}");
        assert_eq!(
            e.first.map(|r| u32::from(r.start())),
            Some(first),
            "{src:?}"
        );
    }
    let recovered = Value::from_tree(&parse_recover("a = @\n").0).unwrap_err();
    assert_eq!(recovered.first, None);
}

#[test]
fn an_ordinary_tree_is_not_too_large() {
    assert!(!tree("a = 1\n").is_too_large());
}

#[test]
fn path_errors_say_exactly_what_is_wrong() {
    let mut t = tree("a = 1\nb = [1, 2]\n[t]\nx = { y = 1 }\n[[p]]\n");
    let err = |t: &mut crate::SyntaxTree, p: &[Seg]| edit::remove(t, p).unwrap_err();

    let e = err(&mut t, &[Seg::Key(Key::Integer(1))]);
    assert!(matches!(e, EditError::UnsupportedKey(_)), "{e:?}");
    assert_eq!(e.class(), ErrorClass::InvalidInput);

    let e = err(&mut t, &[Seg::Document(0)]);
    assert!(
        matches!(e, EditError::InvalidInput(ref i) if i.kind == InputKind::Path),
        "{e:?}"
    );

    let e = err(&mut t, &["zz".into(), "deeper".into(), "still".into()]);
    let EditError::NotFound(nf) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(nf.path, vec![SegBuf::from("zz")]);

    let e = err(&mut t, &["a".into(), "k".into()]);
    let EditError::WrongKind(w) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(
        (w.found, w.path.clone()),
        (NodeKind::Scalar, vec![SegBuf::from("a")])
    );

    let e = err(&mut t, &["b".into(), "k".into()]);
    assert!(
        matches!(e, EditError::WrongKind(ref w) if w.found == NodeKind::Sequence),
        "{e:?}"
    );
    let e = err(&mut t, &["t".into(), 0.into()]);
    assert!(
        matches!(e, EditError::WrongKind(ref w) if w.found == NodeKind::Mapping),
        "{e:?}"
    );
    let e = err(&mut t, &["t".into(), "x".into(), 0.into()]);
    assert!(
        matches!(e, EditError::WrongKind(ref w) if w.found == NodeKind::Mapping),
        "{e:?}"
    );
    let e = err(&mut t, &["p".into(), "k".into()]);
    assert!(
        matches!(e, EditError::WrongKind(ref w) if w.found == NodeKind::Sequence),
        "{e:?}"
    );

    let e = err(&mut t, &["b".into(), 5.into()]);
    assert!(
        matches!(e, EditError::IndexOutOfRange(ref i) if i.index == 5 && i.len == 2),
        "{e:?}"
    );
    let e = err(&mut t, &["p".into(), 1.into()]);
    assert!(
        matches!(e, EditError::IndexOutOfRange(ref i) if i.len == 1),
        "{e:?}"
    );

    assert_eq!(e.class(), ErrorClass::Address);

    assert!(ast::get(&t, &[Seg::Key(Key::Bool(true))]).is_err());
    assert!(ast::get(&t, &["a".into(), "k".into()]).unwrap().is_none());
}

#[test]
fn appending_by_index_still_works() {
    let mut t = tree("b = [1, 2]\n[[p]]\nx = 1\n");
    edit::set(&mut t, &["b".into(), 2.into()], "3", &d()).unwrap();
    edit::set(&mut t, &["p".into(), 1.into()], "{ x = 2 }", &d()).unwrap();
    assert_eq!(t.emit(), "b = [1, 2, 3]\n[[p]]\nx = 1\n[[p]]\nx = 2\n");
    let e = edit::set(&mut t, &["b".into(), 9.into()], "3", &d()).unwrap_err();
    assert!(matches!(e, EditError::IndexOutOfRange(_)), "{e:?}");
}

#[test]
fn ambiguous_keys_are_the_shared_shape() {
    let t = tree("a = { x = 1, x = 2 }\nb.c = 1\nb.c = 2\n");
    let ast::KeyError::Ambiguous(e) = ast::get(&t, &["a".into(), "x".into()]).unwrap_err() else {
        panic!()
    };
    assert_eq!(e.path, vec![SegBuf::from("a")]);
    assert_eq!(e.key, KeyBuf::from("x"));
    assert_eq!(e.first.offset().map(u32::from), Some(6));
    assert_eq!(e.second.offset().map(u32::from), Some(13));
    let ast::KeyError::Ambiguous(e) = ast::get(&t, &["b".into(), "c".into()]).unwrap_err() else {
        panic!()
    };
    assert_eq!(e.path, vec![SegBuf::from("b")]);
    assert_eq!(e.key, KeyBuf::from("c"));
}

#[test]
fn ast_get_agrees_with_value_get_path_on_the_corpus() {
    for case in crate::tests::common::cases()
        .into_iter()
        .filter(|c| c.valid)
    {
        let Ok(src) = std::str::from_utf8(&case.toml) else {
            continue;
        };
        let Ok(t) = parse(src) else { continue };
        let Ok(v) = Value::from_tree(&t) else {
            continue;
        };
        let mut paths = Vec::new();
        leaf_paths(&v, &mut Vec::new(), &mut paths);
        for p in paths {
            let segs = crate::segs(&p);
            let want = v.get_path(&segs);
            let node = ast::get(&t, &segs).unwrap_or_else(|e| panic!("{}: {e}", case.id));

            match node {
                Some(n) => assert_eq!(
                    Value::from_node(&n).ok().as_ref(),
                    want,
                    "{}: {p:?}",
                    case.id
                ),
                None => assert!(
                    want.is_some_and(|w| w.is_table() || w.is_array()),
                    "{}: {p:?}",
                    case.id
                ),
            }
        }
    }
}

fn leaf_paths(v: &Value, prefix: &mut Vec<SegBuf>, out: &mut Vec<Vec<SegBuf>>) {
    match v {
        Value::Table(t) => {
            for (k, c) in t.iter() {
                prefix.push(SegBuf::from(k));
                out.push(prefix.clone());
                leaf_paths(c, prefix, out);
                prefix.pop();
            }
        }
        Value::Array(a) => {
            for (i, c) in a.iter().enumerate() {
                prefix.push(SegBuf::Index(i));
                out.push(prefix.clone());
                leaf_paths(c, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

#[test]
fn caller_mistakes_are_never_internal() {
    let mut t = tree("a = 1\n[t]\nx = 1\n");
    let attempts: Vec<Result<(), EditError>> = vec![
        edit::set(&mut t, &["a".into()], "1 2", &d()),
        edit::set(&mut t, &["a".into()], " 1", &d()),
        edit::set(&mut t, &["a".into()], "{ a = 1, a = 2 }", &d()),
        edit::set(&mut t, &[], "1", &d()),
        edit::set(&mut t, &["a".into()], "1", &d().with_indent(999)),
        edit::remove(&mut t, &[]),
        edit::insert_member(&mut t, &["t".into()], "x", "1", None, &d()),
        edit::move_member(&mut t, &["a".into()], 99),
        edit::set_leading_comment(&mut t, &["a".into()], "a\rb"),
    ];
    for r in attempts {
        let e = r.unwrap_err();
        assert_ne!(e.class(), ErrorClass::Internal, "{e}");
    }
    assert_eq!(t.emit(), "a = 1\n[t]\nx = 1\n");
}

#[test]
fn integer_range_limits_are_pinned() {
    for (src, want) in [
        ("m = 9223372036854775807\n", i64::MAX),
        ("m = -9223372036854775808\n", i64::MIN),
    ] {
        let v = Value::parse(src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
        assert_eq!(v.get("m").and_then(Value::as_i64), Some(want), "{src:?}");
    }
    for src in [
        "m = 9223372036854775808\n",
        "m = -9223372036854775809\n",
        "m = 0x8000000000000000\n",
        "m = 0o1777777777777777777777\n",
        "m = 0b10000000000000000000000000000000000000000000000000000000000000000\n",
    ] {
        let e = Value::parse(src).unwrap_err();
        assert!(
            e.to_string().contains("integer out of range"),
            "{src:?}: {e}"
        );
    }
}

#[test]
fn datetime_offset_and_nanosecond_edges_are_pinned() {
    let v = Value::parse("d = 1979-05-27T07:32:00+23:59\n").unwrap();
    let dt = v.get("d").and_then(Value::as_datetime).unwrap();
    assert_eq!(dt.offset(), Some(Offset::Minutes(23 * 60 + 59)));

    for src in [
        "d = 1979-05-27T07:32:00+24:00\n",
        "d = 1979-05-27T07:32:00-24:00\n",
    ] {
        let e = Value::parse(src).unwrap_err();
        assert!(
            e.to_string().contains("offset out of range"),
            "{src:?}: {e}"
        );
    }

    let v = Value::parse("d = 1979-05-27T07:32:00.123456789\n").unwrap();
    let dt = v.get("d").and_then(Value::as_datetime).unwrap();
    assert_eq!(dt.time().unwrap().nanosecond(), 123_456_789);
}

#[test]
fn float_range_edges_are_pinned() {
    let v = Value::parse("f = 5e-324\n").unwrap();
    assert_eq!(v.get("f").and_then(Value::as_f64), Some(5e-324));

    let e = Value::parse("f = 1e-400\n").unwrap_err();
    assert!(e.to_string().contains("float too small"), "{e}");
    let e = Value::parse("f = 1e400\n").unwrap_err();
    assert!(e.to_string().contains("float out of range"), "{e}");
}
