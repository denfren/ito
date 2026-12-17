use crate::ast::ExprTree;
use crate::value::AmbiguousKey;
use crate::{
    BuildError, DecodeOptions, Document, DuplicateKeys, Error, LayoutError, LayoutOptions, Newline,
    Number, ParseErrorKind, ParseOptions, Seg, Value, ValueError, ValueErrorKind, diagnostics,
    line_col, parse, parse_recover, parse_recover_with, parse_with,
};
use pretty_assertions::assert_eq;

fn value_err(src: &str) -> ValueError {
    match Value::parse(src).unwrap_err() {
        Error::Value(v) => v,
        other => panic!("expected a value error, got {other:?}"),
    }
}

fn read_expr(src: &str) -> Value {
    let doc = Document::parse_recover(&format!("x = {src}\n"));
    let attr = doc.body().attributes_named("x").next().unwrap();
    Value::from_raw(&attr.value().unwrap()).unwrap()
}

#[test]
fn parse_is_strict_and_parse_recover_recovers() {
    let ok = "a = 1\nb {\n  c = 2\n}\n";
    assert_eq!(parse(ok).unwrap().emit(), ok);
    let (t, errs) = parse_recover(ok);
    assert!(errs.is_empty());
    assert_eq!(t.emit(), ok);

    let bad = "a = 1\n???\nb =\nc {\n";
    let err = parse(bad).unwrap_err();
    let (t, errs) = parse_recover(bad);
    assert_eq!(t.emit(), bad, "recovery keeps every byte");
    assert!(errs.len() >= 3, "{errs:?}");
    assert_eq!(errs[0], err, "the first recovered error is the strict one");
    assert!(errs.windows(2).all(|w| w[0].offset <= w[1].offset));
}

#[test]
fn parse_is_strict_at_every_layer_and_parse_recover_reads_structure() {
    for bad in ["b = \"\\q\"\n", "b = 1 +\n", "b = \"${\"\n"] {
        let e = parse(bad).unwrap_err();
        assert_eq!(
            Some(&e),
            diagnostics(&parse_recover(bad).0).first(),
            "{bad:?}"
        );
        assert!(Document::parse(bad).is_err());
        assert!(parse_recover(bad).1.is_empty(), "{bad:?}");
    }
}

#[test]
fn parse_with_options_limits_block_nesting() {
    let src = "a {\n".repeat(6) + &"}\n".repeat(6);
    assert!(parse(&src).is_ok());
    let o = ParseOptions::default().with_max_depth(5);
    let err = parse_with(&src, &o).unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::DepthLimit { max_depth: 5 });
    let (t, errs) = parse_recover_with(&src, &o);
    assert_eq!(t.emit(), src);
    assert_eq!(errs, vec![err], "nothing else is reported after the limit");

    let ok = "a {\n".repeat(5) + &"}\n".repeat(5);
    assert!(parse_with(&ok, &o).is_ok());
}

#[test]
fn parse_options_defaults_and_builders() {
    let o = ParseOptions::default();
    assert_eq!(o.max_depth, ParseOptions::DEFAULT_MAX_DEPTH);
    assert_eq!(ParseOptions::DEFAULT_MAX_DEPTH, 128);
    assert_eq!(o.effective_max_depth(), 128);
    let big = o.with_max_depth(1_000_000);
    assert_eq!(big.max_depth, 1_000_000);
    assert_eq!(big.effective_max_depth(), ParseOptions::HARD_MAX_DEPTH);
}

#[test]
fn too_many_errors_are_cut_off_with_a_marker() {
    let src = "?\n".repeat(500);
    let (t, errs) = parse_recover(&src);
    assert_eq!(t.emit(), src);
    assert_eq!(errs.len(), ParseOptions::MAX_ERRORS + 1);
    assert_eq!(errs.last().unwrap().kind, ParseErrorKind::TooManyErrors);
    assert!(
        errs[..ParseOptions::MAX_ERRORS]
            .iter()
            .all(|e| e.kind == ParseErrorKind::Syntax)
    );
    let all = diagnostics(&t);
    assert_eq!(all.len(), ParseOptions::MAX_ERRORS + 1);
    assert_eq!(all.last().unwrap().kind, ParseErrorKind::TooManyErrors);
}

#[test]
fn diagnostics_cover_all_layers_in_source_order() {
    let src = "a = \"\\q\"\nb ?\nc = (1\nd = \"${\"\n";
    let t = parse_recover(src).0;
    let all = diagnostics(&t);
    assert!(all.len() >= 4, "{all:?}");
    assert!(
        all.windows(2).all(|w| w[0].offset <= w[1].offset),
        "{all:?}"
    );
    assert_eq!(all, Document::parse_recover(src).diagnostics());

    let deep = "a = ((((1))))\n";
    let t = parse(deep).unwrap();
    assert!(diagnostics(&t).is_empty());
    let t = parse_recover_with(deep, &ParseOptions::default().with_max_depth(2)).0;
    let d = diagnostics(&t);
    assert_eq!(d[0].kind, ParseErrorKind::DepthLimit { max_depth: 2 });
}

#[test]
fn diag_diagnostics_starts_from_the_trees_own_errors() {
    let src = "a = 1 2\n";
    let (t, l1) = parse_recover(src);
    assert_eq!(t.structure_errors(), &l1[..]);
    let a = crate::diag::diagnostics(&t);
    assert_eq!(a, diagnostics(&t));
    let et = ExprTree::parse("1 +");
    assert!(!crate::diag::expr_diagnostics(&et).is_empty());
}

#[test]
fn errors_display_with_their_byte_offset_and_have_line_col() {
    let src = "a = 1\nb =\n";
    let e = parse(src).unwrap_err();
    assert_eq!(e.to_string(), "expected a value after `=` at byte 9");
    assert_eq!(e.line_col(src), (2, 3));
    let v = value_err("a = x\n");
    assert_eq!(v.kind, ValueErrorKind::NeedsEvaluation);
    assert!(v.to_string().ends_with("at byte 4"), "{v}");
    assert_eq!(v.line_col("a = x\n"), (1, 4));
    assert_eq!(&"a = x\n"[v.text_range().unwrap()], "x");

    let p = Value::parse("a = 1\n???\n").unwrap_err();
    assert!(matches!(p, Error::Parse(_)), "{p:?}");
    assert_eq!(
        p.to_string(),
        parse("a = 1\n???\n").unwrap_err().to_string()
    );
}

#[test]
fn line_col_is_one_based_line_zero_based_byte_column() {
    use crate::TextSize;
    let s = "ab\ncd\r\néx";
    assert_eq!(line_col(TextSize::new(0), s), (1, 0));
    assert_eq!(line_col(TextSize::new(2), s), (1, 2));
    assert_eq!(line_col(TextSize::new(3), s), (2, 0));
    assert_eq!(line_col(TextSize::new(9), s), (3, 2));
    assert_eq!(
        line_col(TextSize::new(999), s),
        (3, 3),
        "clamped to the end"
    );
}

#[test]
fn value_error_kinds() {
    let kind = |src: &str| value_err(src).kind;
    assert_eq!(kind("a = 1 2\n"), ValueErrorKind::Syntax);
    assert_eq!(kind("a = \"\\q\"\n"), ValueErrorKind::Syntax);
    assert_eq!(kind("a = f(1)\n"), ValueErrorKind::NeedsEvaluation);
    assert_eq!(kind("a = -x\n"), ValueErrorKind::NeedsEvaluation);
    assert_eq!(kind("a = \"${x}\"\n"), ValueErrorKind::Template);
    assert_eq!(kind("a = 1e999\n"), ValueErrorKind::Number);
    assert_eq!(kind("r \"${x}\" {}\n"), ValueErrorKind::Malformed);
    assert_eq!(kind("a = 1\na = 2\n"), ValueErrorKind::DuplicateKey);
    assert_eq!(kind("a = 1\na {}\n"), ValueErrorKind::AttributeBlockClash);
    assert_eq!(kind("a {}\na = 1\n"), ValueErrorKind::AttributeBlockClash);
    assert_eq!(kind("a {}\na \"x\" {}\n"), ValueErrorKind::BlockShapeClash);
    let deep = format!("a = {}1{}\n", "(".repeat(200), ")".repeat(200));
    assert_eq!(kind(&deep), ValueErrorKind::DepthLimit { max_depth: 128 });
}

#[test]
fn value_error_position_of_a_template_sequence_is_the_sequence() {
    let src = "a = \"x ${y}\"\n";
    let e = value_err(src);
    assert_eq!(usize::from(e.offset), src.find("${").unwrap());
}

#[test]
fn from_tree_refuses_a_tree_with_structure_errors() {
    let t = parse_recover("a = 1\n???\n").0;
    let e = Value::from_tree(&t).unwrap_err();
    assert_eq!(e.kind, ValueErrorKind::Syntax);
    assert_eq!(usize::from(e.offset), 6);
    let t = parse("a = 1\n").unwrap();
    assert_eq!(Value::from_tree(&t).unwrap(), Value::from_iter([("a", 1)]));
}

#[test]
fn decode_options_duplicate_keys() {
    let src = "a = 1\nb = 2\na = 3\n";
    let with = |d| DecodeOptions::default().with_duplicate_keys(d);
    assert!(Value::parse_with(src, &ParseOptions::default(), &with(DuplicateKeys::Error)).is_err());
    assert_eq!(
        DecodeOptions::default().duplicate_keys,
        DuplicateKeys::Error
    );

    assert_eq!(
        Value::parse_with(src, &ParseOptions::default(), &with(DuplicateKeys::Last)).unwrap(),
        Value::from_iter([("a", 3), ("b", 2)])
    );

    let kept =
        Value::parse_with(src, &ParseOptions::default(), &with(DuplicateKeys::Keep)).unwrap();
    assert_eq!(kept.pairs().len(), 3);
    let ambiguous: AmbiguousKey = kept.get("a").unwrap_err();
    assert_eq!(
        (ambiguous.key.clone(), ambiguous.path.is_empty()),
        (crate::KeyBuf::from("a"), true)
    );
    assert_eq!(
        (ambiguous.first.index, ambiguous.second.index),
        (Some(0), Some(2))
    );
    assert_eq!(kept.get_all("a").collect::<Vec<_>>().len(), 2);
    assert_eq!(kept.get_all("b").next(), Some(&Value::from(2)));
    assert_eq!(kept.get_all("zz").next(), None);
    assert_eq!(kept.get("b").unwrap(), Some(&Value::from(2)));
}

#[test]
fn decode_options_attribute_block_clash() {
    let src = "a = 1\na { x = 2 }\n";
    let with = |d| DecodeOptions::default().with_duplicate_keys(d);
    assert_eq!(
        Value::parse_with(src, &ParseOptions::default(), &with(DuplicateKeys::Last)).unwrap(),
        Value::from_iter([("a", Value::from_iter([("x", 2)]))])
    );
    let kept =
        Value::parse_with(src, &ParseOptions::default(), &with(DuplicateKeys::Keep)).unwrap();
    assert_eq!(kept.pairs().len(), 2);
    let src = "a { x = 2 }\na = 1\n";
    assert_eq!(
        Value::parse_with(src, &ParseOptions::default(), &with(DuplicateKeys::Last)).unwrap(),
        Value::from_iter([("a", 1)])
    );
}

#[test]
fn the_nesting_limit_of_decoding_is_the_parse_options() {
    let src = "a = [[[1]]]\n";
    assert!(Value::parse(src).is_ok());
    let o = ParseOptions::default().with_max_depth(2);
    let Err(Error::Value(e)) = Value::parse_with(src, &o, &DecodeOptions::default()) else {
        panic!()
    };
    assert_eq!(e.kind, ValueErrorKind::DepthLimit { max_depth: 2 });
    let blocks = "a {\n".repeat(4) + &"}\n".repeat(4);
    let Err(Error::Parse(e)) = Value::parse_with(&blocks, &o, &DecodeOptions::default()) else {
        panic!()
    };
    assert_eq!(e.kind, ParseErrorKind::DepthLimit { max_depth: 2 });
}

#[test]
fn blocks_decode_to_nested_objects_and_arrays() {
    let v = Value::parse("svc \"api\" { port = 1 }\nrule { id = 1 }\nrule { id = 2 }\nempty {}\n")
        .unwrap();
    assert_eq!(
        v.get_path(&[Seg::key("svc"), Seg::key("api"), Seg::key("port")])
            .unwrap(),
        Some(&Value::from(1))
    );
    assert_eq!(v.get("rule").unwrap().unwrap().items().len(), 2);
    assert_eq!(v.get("empty").unwrap(), Some(&Value::Object(vec![])));
}

#[test]
fn from_node_from_raw_and_from_expr_agree_with_parse() {
    let src = "a = [1, \"x\"]\nr {\n  b = true\n}\n";
    let d = Document::parse_recover(src);
    let whole = Value::parse(src).unwrap();
    assert_eq!(
        Value::from_node(&crate::ast::Node::Body(d.body())).unwrap(),
        whole
    );
    assert_eq!(Value::from_tree(d.tree()).unwrap(), whole);

    let raw = ExprTree::parse("[1, \"x\"]");
    let v = Value::from_expr(&raw.expr().unwrap()).unwrap();
    assert_eq!(v, Value::Array(vec![1.into(), "x".into()]));
    assert_eq!(read_expr("[1, \"x\"]"), v);
}

#[test]
fn number_constructors_and_accessors() {
    let n = Number::from_spelling("1e3").unwrap();
    assert_eq!(n.spelling(), "1e3");
    assert_eq!(n.to_string(), "1e3");
    assert_eq!(n.as_i64(), Some(1000));
    assert_eq!(n.as_u64(), Some(1000));
    assert_eq!(n.as_f64(), Some(1000.0));

    let neg = Number::from_spelling("-2").unwrap();
    assert_eq!((neg.as_i64(), neg.as_u64()), (Some(-2), None));
    let frac = Number::from_spelling("1.5").unwrap();
    assert_eq!(
        (frac.as_i64(), frac.as_u64(), frac.as_f64()),
        (None, None, Some(1.5))
    );

    assert_eq!(
        Number::from_i64(i64::MIN).spelling(),
        "-9223372036854775808"
    );
    assert_eq!(Number::from_i64(i64::MIN).as_i64(), Some(i64::MIN));
    assert_eq!(Number::from_u64(u64::MAX).as_u64(), Some(u64::MAX));
    assert_eq!(Number::from_u64(u64::MAX).as_i64(), None);
    assert_eq!(Number::from_f64(0.5).unwrap().as_f64(), Some(0.5));
    assert!(Number::from_f64(f64::NAN).is_none());
    assert!(Number::from_f64(f64::INFINITY).is_none());
}

#[test]
fn number_from_spelling_rejects_non_numbers() {
    for bad in [
        "", "-", "x", "0x10", "1_000", "+1", "--1", "1e999", ".5", "NaN", "inf", "1 ", "1.",
        "1.e5", "1e", "1e+", "1.5.2", "1-2", "-.5",
    ] {
        assert!(Number::from_spelling(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn number_equality_is_by_value_not_spelling() {
    let n = |s| Number::from_spelling(s).unwrap();
    assert_eq!(n("1"), n("1.0"));
    assert_eq!(n("1e2"), n("100"));
    assert_ne!(n("1"), n("2"));

    assert_ne!(n("9007199254740993"), n("9007199254740992"));

    let v = Value::parse("a = 1.50\n").unwrap();
    assert_eq!(
        v.get("a").unwrap().unwrap().as_number().unwrap().spelling(),
        "1.50"
    );
}

#[test]
fn value_accessors() {
    let v =
        Value::parse("n = null\nb = true\ns = \"x\"\ni = 7\nf = 0.5\nt = [1, 2]\no = { k = 1 }\n")
            .unwrap();
    let g = |k: &str| v.get(k).unwrap().unwrap();
    assert!(g("n").is_null() && !g("b").is_null());
    assert_eq!(g("b").as_bool(), Some(true));
    assert_eq!(g("s").as_str(), Some("x"));
    assert_eq!(g("i").as_i64(), Some(7));
    assert_eq!(g("i").as_u64(), Some(7));
    assert_eq!(g("i").as_f64(), Some(7.0));
    assert_eq!(g("f").as_f64(), Some(0.5));
    assert_eq!(g("f").as_i64(), None);
    assert_eq!(g("i").as_number().unwrap().spelling(), "7");
    assert_eq!(g("t").as_array().unwrap().len(), 2);
    assert_eq!(g("t").items().len(), 2);
    assert_eq!(g("o").as_object().unwrap()[0].0, "k");
    assert_eq!(g("o").pairs().len(), 1);

    assert_eq!(g("s").as_bool(), None);
    assert_eq!(g("s").as_i64(), None);
    assert_eq!(g("i").as_str(), None);
    assert!(g("i").as_array().is_none() && g("i").as_object().is_none());
    assert!(g("i").items().is_empty() && g("i").pairs().is_empty());
    assert_eq!(g("i").get("x").unwrap(), None);
    assert_eq!(g("i").get_index(0), None);
}

#[test]
fn value_get_index_and_get_path() {
    let v = Value::parse("a = [10, { b = 20 }]\n").unwrap();
    let a = v.get("a").unwrap().unwrap();
    assert_eq!(a.get_index(0), Some(&Value::from(10)));
    assert_eq!(a.get_index(2), None);
    assert_eq!(v.get_index(0), Some(a), "an object by entry position");
    assert_eq!(
        v.get_path(&[Seg::key("a"), Seg::Index(1), Seg::key("b")])
            .unwrap(),
        Some(&Value::from(20))
    );
    assert_eq!(v.get_path(&[]).unwrap(), Some(&v));
    assert_eq!(v.get_path(&[Seg::key("a"), Seg::Index(9)]).unwrap(), None);
    assert_eq!(v.get_path(&[Seg::key("zz"), Seg::key("b")]).unwrap(), None);
}

#[test]
fn value_from_conversions() {
    assert_eq!(Value::from(true), Value::Bool(true));
    assert_eq!(Value::from("s"), Value::String("s".into()));
    assert_eq!(Value::from(String::from("s")), Value::String("s".into()));
    assert_eq!(Value::from(&String::from("s")), Value::String("s".into()));
    assert_eq!(Value::from(-1i64).as_i64(), Some(-1));
    assert_eq!(Value::from(-1i32).as_i64(), Some(-1));
    assert_eq!(Value::from(u64::MAX).as_u64(), Some(u64::MAX));
    assert_eq!(Value::from(1u32).as_u64(), Some(1));
    assert_eq!(Value::try_from(0.25f64).unwrap().as_f64(), Some(0.25));

    assert!(Value::try_from(f64::NAN).is_err());
    assert!(Value::try_from(f64::INFINITY).is_err());
    assert!(Number::from_f64(f64::NAN).is_none());
    assert_eq!(
        Value::from(vec![Value::Null]),
        Value::Array(vec![Value::Null])
    );
    assert_eq!(
        Value::from(vec![("k".to_string(), Value::Null)]),
        Value::Object(vec![("k".into(), Value::Null)])
    );
    assert_eq!(Value::from(None::<i32>), Value::Null);
    assert_eq!(Value::from(Some(3)), Value::from(3));
    let o: Value = [("a", 1), ("b", 2)].into_iter().collect();
    assert_eq!(o.pairs().len(), 2);
}

#[test]
fn to_hcl_string_writes_a_body() {
    let v = Value::from_iter([
        ("name", Value::from("x")),
        ("list", Value::Array(vec![1.into(), 2.into()])),
        ("obj", Value::from_iter([("k", true)])),
        ("nothing", Value::Null),
    ]);
    let text = v.to_hcl_string().unwrap();
    assert_eq!(
        text,
        "name = \"x\"\nlist = [1, 2]\nobj = {\n  k = true\n}\nnothing = null\n"
    );
    assert_eq!(Value::parse(&text).unwrap(), v, "reads back equal");
    assert_eq!(v.build().unwrap().emit(), text);
    assert_eq!(
        v.to_string(),
        v.to_expr_string().unwrap(),
        "Display is the expression form"
    );
}

#[test]
fn to_expr_string_writes_an_expression() {
    assert_eq!(Value::from(1).to_expr_string().unwrap(), "1");
    assert_eq!(Value::from("a\"b").to_expr_string().unwrap(), "\"a\\\"b\"");
    assert_eq!(Value::Null.to_expr_string().unwrap(), "null");
    assert_eq!(
        Value::Array(vec![1.into(), 2.into()])
            .to_expr_string()
            .unwrap(),
        "[1, 2]"
    );

    assert_eq!(
        Value::Array(vec![1.into(), Value::Array(vec![])])
            .to_expr_string()
            .unwrap(),
        "[\n  1,\n  [],\n]"
    );
    assert_eq!(Value::Object(vec![]).to_expr_string().unwrap(), "{}");
    let o = Value::from_iter([("a", 1), ("two words", 2)]);
    let s = o.to_expr_string().unwrap();
    assert_eq!(read_expr(&s), o, "{s}");
}

#[test]
fn string_values_round_trip_through_quoting() {
    for s in [
        "",
        "plain",
        "q\"uote",
        "back\\slash",
        "nl\nand\ttab",
        "${x}",
        "%{if}",
        "$${",
        "é ü",
        "\u{1}ctl",
        "end$",
        "a$",
    ] {
        let v = Value::from(s);
        let text = v.to_expr_string().unwrap();
        let back = read_expr(&text);
        assert_eq!(back, v, "{s:?} -> {text}");
    }
}

#[test]
fn writing_errors() {
    assert_eq!(
        Value::from(1).to_hcl_string().unwrap_err(),
        BuildError::NotAnObject
    );
    assert_eq!(
        Value::from_iter([("two words", 1)])
            .to_hcl_string()
            .unwrap_err(),
        BuildError::InvalidKey {
            key: "two words".into()
        }
    );
    let mut deep = Value::Null;
    for _ in 0..200 {
        deep = Value::Array(vec![deep]);
    }
    assert_eq!(
        deep.to_expr_string().unwrap_err(),
        BuildError::TooDeep {
            max_depth: ParseOptions::DEFAULT_MAX_DEPTH
        }
    );
    let bad = LayoutOptions::default().with_indent(LayoutOptions::MAX_WIDTH + 1);
    let err = Value::from_iter([("a", 1)])
        .to_hcl_string_with(&bad)
        .unwrap_err();
    assert!(
        matches!(err, BuildError::Layout(LayoutError::TooWide { .. })),
        "{err:?}"
    );
    assert!(err.to_string().contains("indent"));
    assert!(Value::from(1).to_expr_string_with(&bad).is_err());
    assert!(Value::from_iter([("a", 1)]).build_with(&bad).is_err());
}

#[test]
fn layout_options_builders_and_check() {
    let d = LayoutOptions::default();
    assert_eq!((d.indent, d.newline, d.align_equals), (None, None, None));
    assert!(d.check().is_ok());
    let o = d
        .with_indent(4)
        .with_newline(Newline::CrLf)
        .with_align_equals(true);
    assert_eq!(
        (o.indent, o.newline, o.align_equals),
        (Some(4), Some(Newline::CrLf), Some(true))
    );
    assert!(o.check().is_ok());
    assert!(
        LayoutOptions::default()
            .with_indent(LayoutOptions::MAX_WIDTH)
            .check()
            .is_ok()
    );
    assert_eq!(
        LayoutOptions::default()
            .with_indent(LayoutOptions::MAX_WIDTH + 1)
            .check(),
        Err(LayoutError::TooWide(
            crate::TooWide::check(
                "indent",
                LayoutOptions::MAX_WIDTH + 1,
                LayoutOptions::MAX_WIDTH
            )
            .unwrap_err()
        ))
    );
}

#[test]
fn layout_options_shape_written_text() {
    let v = Value::from_iter([
        ("a", Value::from(1)),
        ("longer", Value::from(2)),
        ("obj", Value::from_iter([("x", 1), ("yy", 2)])),
    ]);
    let o = LayoutOptions::default()
        .with_indent(4)
        .with_newline(crate::Newline::CrLf)
        .with_align_equals(true);

    assert_eq!(
        v.to_hcl_string_with(&o).unwrap(),
        "a      = 1\r\nlonger = 2\r\nobj = {\r\n    x  = 1\r\n    yy = 2\r\n}\r\n"
    );
    let tabless = LayoutOptions::default().with_indent(0);
    assert_eq!(
        v.to_hcl_string_with(&tabless).unwrap(),
        "a = 1\nlonger = 2\nobj = {\nx = 1\nyy = 2\n}\n"
    );
}

#[test]
fn quoting_helpers() {
    use crate::quoting::{format_key, is_identifier, quote_string};
    assert!(is_identifier("web-1") && is_identifier("_x") && is_identifier("é"));
    assert!(
        !is_identifier("") && !is_identifier("1a") && !is_identifier("-a") && !is_identifier("a b")
    );
    assert_eq!(format_key("name"), "name");
    assert_eq!(format_key("two words"), "\"two words\"");
    assert_eq!(format_key("true"), "\"true\"");
    assert_eq!(format_key(""), "\"\"");
    assert_eq!(quote_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    assert_eq!(quote_string("${x}"), "\"$${x}\"");
    assert_eq!(quote_string("%{x}"), "\"%%{x}\"");
}

#[test]
fn built_documents_are_valid_and_round_trip() {
    let v = Value::from_iter([("a", Value::Array(vec![1.into(), "x".into()]))]);
    let t = v.build().unwrap();
    assert!(diagnostics(&t).is_empty());
    assert_eq!(Value::from_tree(&t).unwrap(), v);

    let d = Document::parse(&t.emit()).unwrap();
    assert_eq!(d.value().unwrap(), v);
}

#[test]
fn template_writers_refuse_invalid_templates() {
    let layout = LayoutOptions::default();
    for s in ["%{ if x }y", "${}", "${ 1 +  }"] {
        let expr = Value::from(s);
        let err = expr.to_expr_template_string_with(&layout).unwrap_err();
        assert!(
            matches!(err, BuildError::InvalidTemplate { .. }),
            "{s:?} expr: {err:?}"
        );

        let body = Value::from_iter([("k", Value::from(s))]);
        let err = body.to_hcl_template_string_with(&layout).unwrap_err();
        assert!(
            matches!(err, BuildError::InvalidTemplate { .. }),
            "{s:?} body: {err:?}"
        );

        let keyed = Value::from_iter([(s, Value::from(1))]);
        let err = keyed.to_expr_template_string_with(&layout).unwrap_err();
        assert!(
            matches!(err, BuildError::InvalidTemplate { .. }),
            "{s:?} key: {err:?}"
        );
    }
}

#[test]
fn template_writers_keep_valid_templates_and_escape_markers() {
    let layout = LayoutOptions::default();
    for (s, want) in [
        ("${x}", "\"${x}\""),
        ("hello ${name}!", "\"hello ${name}!\""),
        ("%{ if x }y%{ endif }", "\"%{ if x }y%{ endif }\""),
        ("%{x}", "\"%%%{x}\""),
        ("$${x}", "\"$${x}\""),
        ("abc", "\"abc\""),
        ("q\"${", "\"q\\\"$${\""),
    ] {
        let v = Value::from(s);
        let text = v.to_expr_template_string_with(&layout).unwrap();
        assert_eq!(text, want, "{s:?}");
        let src = format!("x = {text}\n");
        assert!(parse(&src).is_ok(), "{src:?}");
        assert!(diagnostics(&parse_recover(&src).0).is_empty(), "{src:?}");
    }

    let body = Value::from_iter([("k", Value::from("${x}"))]);
    assert_eq!(
        body.to_hcl_template_string_with(&layout).unwrap(),
        "k = \"${x}\"\n"
    );
}
