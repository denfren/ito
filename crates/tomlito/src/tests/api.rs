use crate::ast::{self, AstNode};
use crate::{
    BuildError, Datetime, DatetimeKind, DecodeOptions, DuplicateKeys, Error, Float, Integer,
    LayoutOptions, Newline, ParseOptions, Seg, SegBuf, Table, Value, ValueErrorKind, parse,
    path::segs, value,
};
use proptest::prelude::*;

fn val(src: &str) -> Value {
    Value::parse(src).unwrap_or_else(|e| panic!("{src:?}: {e}"))
}

#[test]
fn value_parse_and_error_split() {
    let v = Value::parse("a = 1\n").unwrap();
    assert_eq!(v.get("a").and_then(Value::as_i64), Some(1));
    match Value::parse("a = \n").unwrap_err() {
        Error::Parse(e) => assert_eq!(e.kind, crate::ParseErrorKind::Syntax),
        e => panic!("{e:?}"),
    }
    match Value::parse("a = 1\na = 2\n").unwrap_err() {
        Error::Value(e) => assert_eq!(e.kind, ValueErrorKind::DuplicateKey),
        e => panic!("{e:?}"),
    }

    assert!(
        Value::parse("a = \n")
            .unwrap_err()
            .to_string()
            .contains(" at byte ")
    );
}

#[test]
fn as_u64_rejects_negative_integers() {
    let v = val("n = -1\n");
    assert_eq!(v.get("n").and_then(Value::as_i64), Some(-1));
    assert_eq!(v.get("n").and_then(Value::as_u64), None);
}

#[test]
fn accessors_and_predicates() {
    let v = val("s = \"x\"\ni = 7\nf = 1.5\nb = true\nd = 1979-05-27\na = [1, [2]]\n[t]\nk = 1\n");
    assert_eq!(v.get("s").and_then(Value::as_str), Some("x"));
    assert_eq!(v.get("i").and_then(Value::as_i64), Some(7));
    assert_eq!(v.get("i").and_then(Value::as_u64), Some(7));
    assert_eq!(v.get("f").and_then(Value::as_f64), Some(1.5));
    assert_eq!(v.get("b").and_then(Value::as_bool), Some(true));
    assert_eq!(
        v.get("d").and_then(Value::as_datetime).map(Datetime::kind),
        Some(DatetimeKind::LocalDate)
    );
    assert!(v.get("t").and_then(Value::as_table).is_some());
    assert_eq!(
        v.get("a").and_then(Value::as_array).map(<[_]>::len),
        Some(2)
    );
    assert!(v.get("s").unwrap().is_string());
    assert!(v.get("i").unwrap().is_integer());
    assert!(v.get("f").unwrap().is_float());
    assert!(v.get("b").unwrap().is_bool());
    assert!(v.get("d").unwrap().is_datetime());
    assert!(v.get("a").unwrap().is_array());
    assert!(v.get("t").unwrap().is_table());
    assert!(!v.get("s").unwrap().is_table());
    assert!(v.get("missing").is_none());
    assert!(v.get("s").unwrap().get("x").is_none());
    assert_eq!(
        v.get("a").unwrap().get_index(0).and_then(Value::as_i64),
        Some(1)
    );
    assert!(v.get("a").unwrap().get_index(9).is_none());
    assert!(v.get("t").unwrap().get_index(0).is_none());
    let path = [Seg::key("a"), Seg::Index(1), Seg::Index(0)];
    assert_eq!(v.get_path(&path).and_then(Value::as_i64), Some(2));

    assert_eq!(
        v.get_path(&[Seg::key("t"), Seg::Index(0)])
            .and_then(Value::as_i64),
        Some(1)
    );
    assert!(v.get_path(&[Seg::key("t"), Seg::Index(1)]).is_none());
    assert_eq!(v.get_path(&[]), Some(&v));
}

#[test]
fn mutable_accessors() {
    let mut v = val("a = [1, 2]\n[t]\nk = 1\n");
    *v.get_mut("t").unwrap().get_mut("k").unwrap() = 5.into();
    *v.get_mut("a").unwrap().get_index_mut(1).unwrap() = "two".into();
    *v.get_path_mut(&[Seg::key("a"), Seg::Index(0)]).unwrap() = true.into();
    assert_eq!(v, val("a = [true, \"two\"]\n[t]\nk = 5\n"));
    assert!(v.get_mut("zzz").is_none());
    assert!(v.get_index_mut(0).is_none());
    assert!(v.get_path_mut(&[Seg::key("a"), Seg::Index(7)]).is_none());
}

#[test]
fn value_conversions() {
    assert_eq!(Value::from(3i32), Value::from(3i64));
    assert_eq!(Value::from(3u32), Value::from(3i64));
    let d: Datetime = "07:32:00".parse().unwrap();
    assert_eq!(Value::from(d), Value::Datetime(d));
    assert_eq!(Value::from(true).as_bool(), Some(true));
}

#[test]
fn from_str_keeps_spelling() {
    let i: Integer = "0xFF".parse().unwrap();
    assert_eq!((i.value(), i.spelling()), (255, "0xFF"));
    assert!("0x".parse::<Integer>().is_err());
    let f: Float = "1e3".parse().unwrap();
    assert_eq!((f.value(), f.spelling()), (1000.0, "1e3"));
    assert!("1.".parse::<Float>().is_err());
    let d: Datetime = "1979-05-27 07:32Z".parse().unwrap();
    assert_eq!(d.to_string(), "1979-05-27T07:32:00Z");
    let e = "1979-13-01".parse::<Datetime>().unwrap_err();
    assert_eq!(e.offset, 0.into());
}

fn last(src: &str) -> Value {
    let tree = parse(src).unwrap();
    let o = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    Value::from_tree_with(&tree, &o).unwrap_or_else(|e| panic!("{src:?}: {e}"))
}

#[test]
fn duplicate_keys_error_is_the_default() {
    assert_eq!(
        DecodeOptions::default().duplicate_keys,
        DuplicateKeys::Error
    );
    for src in [
        "a = 1\na = 2\n",
        "[t]\n[t]\n",
        "a = 1\n[a]\n",
        "a.b = 1\n[a]\n",
    ] {
        assert!(Value::from_tree(&parse(src).unwrap()).is_err(), "{src}");
        let o = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Error);
        assert!(
            Value::from_tree_with(&parse(src).unwrap(), &o).is_err(),
            "{src}"
        );
    }
}

#[test]
fn duplicate_keys_last_wins() {
    assert_eq!(last("a = 1\nb = 0\na = 2\n"), val("a = 2\nb = 0\n"));

    let v = last("a = 1\nb = 0\na = 2\n");
    assert_eq!(v.as_table().unwrap().keys().collect::<Vec<_>>(), ["a", "b"]);

    assert_eq!(last("[t]\nx = 1\n[t]\ny = 2\n"), val("[t]\ny = 2\n"));

    assert_eq!(last("a = 1\n[a]\nx = 1\n"), val("[a]\nx = 1\n"));
    assert_eq!(
        last("[a]\nx = 1\n[a.b]\ny = 1\n[a]\nz = 1\n"),
        val("[a]\nz = 1\n")
    );
    assert_eq!(last("[a]\nx = 1\n"), val("[a]\nx = 1\n"));

    assert_eq!(last("a = 1\na.b = 2\n"), val("a.b = 2\n"));

    assert_eq!(last("a = 1\n[[a]]\nx = 1\n"), val("[[a]]\nx = 1\n"));

    assert_eq!(
        last("t = { a = 1, a = 2 }\n").get("t").unwrap().get("a"),
        Some(&2.into())
    );
}

#[test]
fn from_node_with_options() {
    let tree = parse("t = { a = 1, a = 2 }\n").unwrap();
    let entry = ast::root(&tree).entries().next().unwrap();
    let node = entry.value().unwrap();
    assert!(Value::from_node(&node).is_err());
    let o = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
    let v = Value::from_node_with(&node, &o).unwrap();
    assert_eq!(v.get("a").and_then(Value::as_i64), Some(2));
}

#[test]
fn last_mode_is_total_on_the_corpus() {
    for c in crate::tests::common::cases() {
        let Ok(src) = std::str::from_utf8(&c.toml) else {
            continue;
        };
        let Ok(tree) = parse(src) else { continue };
        let o = DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last);
        Value::from_tree_with(&tree, &o).unwrap_or_else(|e| panic!("{}: {e}", c.id));
        if Value::from_tree(&tree).is_ok() {
            assert_eq!(
                Value::from_tree_with(&tree, &o).unwrap(),
                Value::from_tree(&tree).unwrap(),
                "{}",
                c.id
            );
        }
    }
}

#[test]
fn value_error_has_a_span_and_position() {
    let src = "a = 1\nb = 2\nb = 3\n";
    let e = Value::from_tree(&parse(src).unwrap()).unwrap_err();
    assert_eq!(e.kind, ValueErrorKind::DuplicateKey);
    let span = e.text_range().unwrap();
    assert_eq!(&src[span], "b");
    assert_eq!(u32::from(e.offset), 12);
    assert_eq!(e.line_col(src), (3, 0));
    assert_eq!(e.to_string(), format!("{} at byte 12", e.message));
}

#[test]
fn value_error_kinds_are_reported() {
    let kind = |src: &str| Value::from_tree(&parse(src).unwrap()).unwrap_err().kind;
    assert_eq!(kind("a = 1\na = 2\n"), ValueErrorKind::DuplicateKey);
    assert_eq!(kind("[a]\n[a]\n"), ValueErrorKind::Redefined);
    assert_eq!(kind("a = 1\n[a.b]\n"), ValueErrorKind::NotATable);
    let (tree, errs) = crate::parse_recover("a = \nb = 1\n");
    assert!(!errs.is_empty());
    assert_eq!(
        Value::from_tree(&tree).unwrap_err().kind,
        ValueErrorKind::Recovered
    );
}

#[test]
fn build_error_is_structured() {
    let e = Value::from(1).to_toml_string().unwrap_err();
    assert_eq!(
        e,
        BuildError::RootNotTable {
            found: "an integer"
        }
    );
    assert!(e.to_string().contains("an integer"));
    assert!(matches!(
        Value::Array(vec![]).build().unwrap_err(),
        BuildError::RootNotTable { found: "an array" }
    ));
}

#[test]
fn ast_node_trait() {
    let tree = parse("# c\n[t]\nk = [1]\n").unwrap();
    let doc = ast::root(&tree);
    assert_eq!(doc.text_range(), tree.root().text_range());
    let table = doc.tables().next().unwrap();
    assert_eq!(table.syntax().kind(), crate::SyntaxKind::TABLE);
    let entry = table.entries().next().unwrap();
    let s = entry.value().unwrap();

    assert!(ast::Node::cast(s.syntax().clone()).is_some());
    assert!(ast::Entry::cast(entry.syntax().clone()).is_some());
    assert!(ast::Entry::cast(table.syntax().clone()).is_none());
    assert!(ast::Array::cast(s.syntax().clone()).is_some());
    assert!(ast::Scalar::cast(s.syntax().clone()).is_none());
    let r = entry.text_range();
    assert_eq!(
        &tree.emit()[usize::from(r.start())..usize::from(r.end())],
        "k = [1]"
    );
}

#[test]
fn key_names_come_from_the_value_layer() {
    let tree = parse("a.\"b c\".'d' = 1\n").unwrap();
    let key = ast::root(&tree).entries().next().unwrap().key().unwrap();
    assert_eq!(key.parts().count(), 3);
    assert_eq!(value::key_path(&key), ["a", "b c", "d"]);
}

fn dup_ranges(src: &str) -> Vec<(Vec<SegBuf>, Vec<String>)> {
    let tree = parse(src).unwrap();
    ast::duplicates(&tree)
        .into_iter()
        .map(|d| {
            let texts = d
                .ranges
                .iter()
                .map(|r| src[usize::from(r.start())..usize::from(r.end())].to_string())
                .collect();
            (d.path, texts)
        })
        .collect()
}

fn path(parts: &[&str]) -> Vec<SegBuf> {
    parts
        .iter()
        .map(|p| match p.parse::<usize>() {
            Ok(i) => SegBuf::Index(i),
            Err(_) => SegBuf::from(*p),
        })
        .collect()
}

#[test]
fn duplicates_reports_each_kind() {
    assert!(ast::duplicates(&parse("a = 1\n[t]\nb = 2\n[[u]]\n[[u]]\n").unwrap()).is_empty());
    assert_eq!(
        dup_ranges("a = 1\na = 2\n"),
        [(path(&["a"]), vec!["a".into(), "a".into()])]
    );
    assert_eq!(
        dup_ranges("[t]\nx = 1\n[t]\n"),
        [(path(&["t"]), vec!["t".into(), "t".into()])]
    );

    assert_eq!(
        dup_ranges("a = 1\n[a.b]\n"),
        [(path(&["a"]), vec!["a".into(), "a.b".into()])]
    );

    assert_eq!(dup_ranges("a.b = 1\n[a]\n").len(), 1);

    assert_eq!(dup_ranges("[[a]]\n[a]\n").len(), 1);

    assert!(dup_ranges("[[a]]\nx = 1\n[[a]]\nx = 2\n").is_empty());
    assert_eq!(
        dup_ranges("[[a]]\nx = 1\nx = 2\n"),
        [(path(&["a", "0", "x"]), vec!["x".into(), "x".into()])]
    );

    assert_eq!(
        dup_ranges("t = { a = 1, a = 2 }\n"),
        [(path(&["t", "a"]), vec!["a".into(), "a".into()])]
    );
    assert_eq!(dup_ranges("t = { a = 1 }\n[t.b]\n").len(), 1);
    assert_eq!(dup_ranges("t = [{ a = 1, a.b = 2 }]\n").len(), 1);
}

#[test]
fn segbuf_round_trips() {
    let p = [SegBuf::Key("a".into()), SegBuf::Index(2)];
    assert_eq!(segs(&p), [Seg::key("a"), Seg::Index(2)]);
    assert_eq!(SegBuf::from(Seg::key("a")), p[0]);
    assert_eq!(p[1].as_seg(), Seg::Index(2));
}

#[test]
fn duplicates_agree_with_decoding_on_the_corpus() {
    for c in crate::tests::common::cases() {
        let Ok(src) = std::str::from_utf8(&c.toml) else {
            continue;
        };
        let Ok(tree) = parse(src) else { continue };
        let clean = ast::duplicates(&tree).is_empty();
        let decodes = Value::from_tree(&tree).is_ok();
        assert_eq!(clean, decodes, "{}", c.id);
    }
}

fn line() -> impl Strategy<Value = String> {
    let key = prop::sample::select(vec!["a", "b", "a.b", "a.c", "b.a", "\"a\""]);
    let table = prop::sample::select(vec!["a", "a.b", "b", "a.c", "b.a", "a.b.c"]);
    prop_oneof![
        (
            key.clone(),
            prop::sample::select(vec![
                "1",
                "{ x = 1 }",
                "{ x = 1, x = 2 }",
                "[1]",
                "{ x.y = 1, x = 2 }"
            ])
        )
            .prop_map(|(k, v)| format!("{k} = {v}")),
        table.clone().prop_map(|t| format!("[{t}]")),
        table.prop_map(|t| format!("[[{t}]]")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn duplicates_agree_with_decoding_on_generated_documents(lines in prop::collection::vec(line(), 1..8)) {
        let src = lines.join("\n") + "\n";
        let tree = parse(&src).unwrap();
        prop_assert_eq!(
            ast::duplicates(&tree).is_empty(),
            Value::from_tree(&tree).is_ok(),
            "{}", src
        );
    }
}

#[test]
fn layout_options_builders() {
    let d = LayoutOptions::default();
    assert_eq!((d.indent, d.newline, d.blank_lines), (None, None, None));
    let l = d
        .with_indent(4)
        .with_newline(Newline::CrLf)
        .with_blank_lines(false);
    assert_eq!(
        (l.indent, l.newline, l.blank_lines),
        (Some(4), Some(Newline::CrLf), Some(false))
    );
    assert_eq!(Newline::Lf.as_str(), "\n");
    assert_eq!(Newline::CrLf.as_str(), "\r\n");
}

#[test]
fn to_toml_string_with_layout() {
    let v = val("a = 1\n[t]\nb = 2\n[t.u]\nc = 3\n[[v]]\nd = 4\n");
    assert_eq!(
        v.to_toml_string().unwrap(),
        "a = 1\n\n[t]\nb = 2\n\n[t.u]\nc = 3\n\n[[v]]\nd = 4\n"
    );
    let flat = LayoutOptions::default().with_blank_lines(false);
    assert_eq!(
        v.to_toml_string_with(&flat).unwrap(),
        "a = 1\n[t]\nb = 2\n[t.u]\nc = 3\n[[v]]\nd = 4\n"
    );
    let ind = LayoutOptions::default()
        .with_indent(2)
        .with_blank_lines(false);
    assert_eq!(
        v.to_toml_string_with(&ind).unwrap(),
        "a = 1\n[t]\n  b = 2\n[t.u]\n  c = 3\n[[v]]\n  d = 4\n"
    );
    let crlf = LayoutOptions::default().with_newline(Newline::CrLf);
    assert!(v.to_toml_string_with(&crlf).unwrap().contains("\r\n"));
    assert!(
        !v.to_toml_string_with(&crlf)
            .unwrap()
            .replace("\r\n", "")
            .contains('\n')
    );

    for l in [&flat, &ind, &crlf] {
        assert_eq!(val(&v.to_toml_string_with(l).unwrap()), v);
    }
}

#[test]
fn build_is_the_parsed_writer_output() {
    let v = val("name = \"x\"\n[t]\nk = [1, 2]\n[[u]]\nz = 1\n");
    let tree = v.build().unwrap();
    assert_eq!(tree.emit(), v.to_toml_string().unwrap());
    assert_eq!(Value::from_tree(&tree).unwrap(), v);
    let l = LayoutOptions::default()
        .with_newline(Newline::CrLf)
        .with_indent(1);
    let tree = v.build_with(&l).unwrap();
    assert_eq!(tree.emit(), v.to_toml_string_with(&l).unwrap());
    assert_eq!(Value::from_tree(&tree).unwrap(), v);

    assert_eq!(Value::Table(Table::new()).build().unwrap().emit(), "");
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn build_agrees_with_value(seed in any::<u64>(), indent in 0usize..5) {
        let model = tomlito_model(seed);
        let l = LayoutOptions::default().with_indent(indent);
        let tree = model.build_with(&l).unwrap();
        prop_assert_eq!(Value::from_tree(&tree).unwrap(), model);
    }
}

fn tomlito_model(seed: u64) -> Value {
    let mut x = seed | 1;
    let mut next = move |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    fn make(next: &mut dyn FnMut(u64) -> u64, depth: u32) -> Value {
        match next(if depth > 2 { 4 } else { 6 }) {
            0 => Value::from(next(1000) as i64 - 500),
            1 => Value::from(["a", "b c", "d\"e", "é"][next(4) as usize]),
            2 => Value::from(next(2) == 0),
            3 => Value::from(next(100) as f64 / 4.0),
            4 => Value::Array((0..next(3)).map(|_| make(next, depth + 1)).collect()),
            _ => {
                let mut t = Table::new();
                for i in 0..next(4) {
                    t.insert(["k", "l m", "n", "o"][i as usize], make(next, depth + 1));
                }
                Value::Table(t)
            }
        }
    }
    let mut t = Table::new();
    for i in 0..1 + next(4) {
        t.insert(["x", "y z", "w", "v"][i as usize], make(&mut next, 0));
    }
    Value::Table(t)
}

#[test]
fn parse_options_are_unchanged() {
    assert_eq!(
        ParseOptions::default().max_depth,
        ParseOptions::DEFAULT_MAX_DEPTH
    );
}
