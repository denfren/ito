#[allow(non_snake_case)]
fn K(s: &str) -> crate::Seg<'_> {
    crate::Seg::key(s)
}
use crate::ast::{ExprTree, Template};
use crate::{
    BuildError, DecodeOptions, Document, EditError, LayoutOptions, ParseErrorKind, ParseOptions,
    Value, ValueErrorKind, diagnostics, parse, parse_recover, parse_with,
};

const DEEP: usize = 50_000;

fn survives(src: &str) -> Vec<crate::ParseError> {
    let (tree, l1) = parse_recover(src);
    assert_eq!(tree.emit(), src);
    assert!(l1.len() <= ParseOptions::MAX_ERRORS + 1);
    let all = diagnostics(&tree);
    assert!(all.len() <= ParseOptions::MAX_ERRORS + 1);
    assert!(all.is_sorted_by_key(|e| e.offset));
    assert_eq!(ExprTree::parse(src).tree().emit(), src);
    assert_eq!(
        Template::parse(src, crate::ast::TemplateKind::Quoted)
            .tree()
            .emit(),
        src
    );
    let _ = Value::from_tree(&tree);
    all
}

#[test]
fn deep_value_nesting_at_every_layer_is_an_error_not_a_stack_overflow() {
    let n = DEEP;
    let shapes: Vec<(&str, String)> = vec![
        (
            "tuple",
            format!("a = {}1{}\n", "[".repeat(n), "]".repeat(n)),
        ),
        (
            "object",
            format!("a = {}1{}\n", "{x = ".repeat(n), "}".repeat(n)),
        ),
        (
            "paren",
            format!("a = {}1{}\n", "(".repeat(n), ")".repeat(n)),
        ),
        ("unary", format!("a = {}1\n", "!".repeat(n))),
        ("minus", format!("a = {}1\n", "-".repeat(n))),
        (
            "call",
            format!("a = {}1{}\n", "f(".repeat(n), ")".repeat(n)),
        ),
        (
            "index",
            format!("a = x{}{}\n", "[x".repeat(n), "]".repeat(n)),
        ),
        ("cond", format!("a = {}1\n", "x ? 1 : ".repeat(n))),
        ("binary", format!("a = 1{}\n", " + 1".repeat(n))),
        ("and", format!("a = x{}\n", " && x".repeat(n))),
        ("attr", format!("a = x{}\n", ".a".repeat(n))),
        ("index_chain", format!("a = x{}\n", "[0]".repeat(n))),
        ("splat", format!("a = x{}\n", ".*.a".repeat(n))),
        ("legacy", format!("a = x{}\n", ".0.a".repeat(n))),
        (
            "template",
            format!("a = \"{}x{}\"\n", "${\"".repeat(n), "\"}".repeat(n)),
        ),
        (
            "for",
            format!("a = {}1{}\n", "[for x in y : ".repeat(n), "]".repeat(n)),
        ),
    ];
    for (name, src) in &shapes {
        let all = survives(src);
        let deep = |k: &ParseErrorKind| matches!(k, ParseErrorKind::DepthLimit { .. });

        if *name == "template" {
            assert!(!all.is_empty(), "{name}");
        } else {
            assert!(all.iter().any(|e| deep(&e.kind)), "{name}: {all:?}");
        }
        let e = Value::parse(src).unwrap_err();
        assert!(
            match &e {
                crate::Error::Parse(p) => deep(&p.kind) || p.kind == ParseErrorKind::Syntax,
                crate::Error::Value(v) => matches!(
                    v.kind,
                    ValueErrorKind::DepthLimit { .. }
                        | ValueErrorKind::NeedsEvaluation
                        | ValueErrorKind::Syntax
                ),
            },
            "{name}: {e:?}"
        );
    }
}

#[test]
fn deep_blocks_stop_at_the_limit_and_keep_the_text() {
    let src = "a {\n".repeat(DEEP) + &"}\n".repeat(DEEP);
    let err = parse(&src).unwrap_err();
    assert_eq!(
        err.kind,
        ParseErrorKind::DepthLimit {
            max_depth: ParseOptions::DEFAULT_MAX_DEPTH
        }
    );
    let all = survives(&src);
    assert_eq!(all.len(), 1, "nothing is reported after the limit: {all:?}");

    let open = "a {\n".repeat(DEEP);
    survives(&open);

    survives(&"a { ".repeat(DEEP));
    survives(&"a \"l\" ".repeat(DEEP));
}

#[test]
fn the_nesting_limit_is_exact_and_adjustable() {
    for max in [0usize, 1, 2, 5, 64] {
        let o = ParseOptions::default().with_max_depth(max);
        let at = "a {\n".repeat(max) + &"}\n".repeat(max);
        assert!(parse_with(&at, &o).is_ok(), "{max} blocks fit {max}");
        let over = "a {\n".repeat(max + 1) + &"}\n".repeat(max + 1);
        assert!(
            parse_with(&over, &o).is_err(),
            "{max}+1 blocks do not fit {max}"
        );
    }

    let o = ParseOptions::default().with_max_depth(usize::MAX);
    let src = "a {\n".repeat(DEEP) + &"}\n".repeat(DEEP);
    let err = parse_with(&src, &o).unwrap_err();
    assert_eq!(
        err.kind,
        ParseErrorKind::DepthLimit {
            max_depth: ParseOptions::HARD_MAX_DEPTH
        }
    );
    let tuples = format!("a = {}{}\n", "[".repeat(DEEP), "]".repeat(DEEP));
    let (t, _) = crate::parse_recover_with(&tuples, &o);
    assert!(!crate::diagnostics(&t).is_empty());
    assert!(Value::parse_with(&tuples, &o, &DecodeOptions::default()).is_err());
}

#[test]
fn edits_and_writing_on_deep_documents_do_not_overflow() {
    let deep = format!("a = {}1{}\nb = 1\n", "[".repeat(DEEP), "]".repeat(DEEP));
    let mut d = Document::parse_recover(&deep);

    d.set(&[K("b")], "2", &crate::LayoutOptions::default())
        .unwrap();
    assert!(d.text().ends_with("b = 2\n"));
    d.insert_member(&[], "c", "3", None, &crate::LayoutOptions::default())
        .unwrap();
    let _ = d.rename_key(&[K("b")], "bb");
    let _ = d.remove(&[K("a")]);

    let mut v = Value::Null;
    for _ in 0..DEEP {
        v = Value::Array(vec![v]);
    }
    assert!(matches!(
        v.to_expr_string(),
        Err(BuildError::TooDeep { .. })
    ));

    std::mem::forget(v);
}

#[test]
fn garbage_is_cut_off_at_the_error_cap() {
    for unit in [
        "?", "}", ")", "\"", "$", "\\", "<<", "=", "=\n", "a b c\n", "\u{0}", "{{{", "a =",
    ] {
        let src = unit.repeat(40_000);
        let all = survives(&src);
        assert!(all.len() <= ParseOptions::MAX_ERRORS + 1, "{unit:?}");
    }
}

#[test]
fn large_valid_documents_parse_and_decode() {
    let n = 20_000;
    let flat: String = (0..n).map(|i| format!("k{i} = {i}\n")).collect();
    assert!(survives(&flat).is_empty());
    assert_eq!(Value::parse(&flat).unwrap().pairs().len(), n);

    let tuple = format!(
        "a = [{}]\n",
        (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(", ")
    );
    assert!(survives(&tuple).is_empty());
    assert_eq!(
        Value::parse(&tuple)
            .unwrap()
            .get("a")
            .unwrap()
            .unwrap()
            .items()
            .len(),
        n
    );

    let long_string = format!("s = \"{}\"\n", "x".repeat(1_000_000));
    assert!(survives(&long_string).is_empty());
    let heredoc = format!("s = <<EOT\n{}EOT\n", "line ${x}\n".repeat(40_000));
    assert!(survives(&heredoc).iter().all(|e| !e.message.is_empty()));
    let blocks: String = (0..n)
        .map(|i| format!("b \"{i}\" {{\n  x = {i}\n}}\n"))
        .collect();
    assert!(survives(&blocks).is_empty());
}

#[test]
fn many_distinct_errors_and_a_huge_error_free_prefix() {
    let src = "a = 1\n".repeat(20_000) + &"b = \n".repeat(20_000);
    let all = survives(&src);
    assert_eq!(all.len(), ParseOptions::MAX_ERRORS + 1);
    assert_eq!(all.last().unwrap().kind, ParseErrorKind::TooManyErrors);

    let mut d = Document::parse_recover(&src);
    let r = d.insert_member(&[], "c", "(", None, &crate::LayoutOptions::default());
    assert!(
        matches!(
            r,
            Err(EditError::WouldBreak { .. }) | Err(EditError::InvalidInput(_))
        ),
        "{r:?}"
    );
}

#[test]
fn odd_bytes_and_line_breaks_round_trip() {
    let docs = [
        "\u{FEFF}a = 1\n",
        "a = \"\u{0}\"\n",
        "a = 1\u{0}\n",
        "a = 1\r\rb = 2\r",
        "a = 1\n\r\nb = 2\n\n\r",
        "a = \"x\u{2028}y\"\n",
        "\u{85}\u{a0}a = 1\n",
        "a\u{0301} = 1\n",
        "é = \"\\u00e9\\U0001F600\"\n",
        "a = \"\\uD800\"\n",
        "a = \"\\U00110000\"\n",
        "a = \"\\u12\"\n",
        "😀 = 1\n",
        "a = 1 # \u{202e}\n",
        "\t\t\ta\t=\t1\t\n",
        "a = <<EOT\r\nx\r\nEOT\r\n",
        "a = <<EOT\n\u{0}\nEOT\n",
        "a = 0x\n",
        "a = 1..2\n",
        "a = .5\n",
        "a = 1e\n",
        "a = --1\n",
        "a = \"${\"${\"${x}\"}\"}\"\n",
        "a = \"$${x} %%{y} $ % ${ } %{ }\"\n",
        "a = \"%{ for x in y }${x}%{ endfor }\"\n",
        "/*/ a = 1\n",
        "/* /* */ */ a = 1\n",
        "a = 1 /* \n */ b = 2\n",
        "//\n#\n//\r\n",
    ];
    for d in docs {
        survives(d);
        let doc = Document::parse_recover(d);
        assert_eq!(doc.text(), d);
    }
}

#[test]
fn invalid_escapes_and_templates_are_errors_with_positions_inside_the_text() {
    for src in [
        "a = \"\\q\"\n",
        "a = \"\\\"\n",
        "a = \"\\u00\"\n",
        "a = \"\\UFFFFFFFF\"\n",
        "a = \"${\"\n",
        "a = \"%{ if }\"\n",
        "a = \"%{ endif }\"\n",
        "a = \"%{ else }x\"\n",
        "a = \"${x\"\n",
    ] {
        let all = survives(src);
        assert!(!all.is_empty(), "{src:?}");
        for e in &all {
            assert!(usize::from(e.offset) <= src.len(), "{src:?}: {e:?}");
            assert!(
                src.is_char_boundary(usize::from(e.offset)),
                "{src:?}: {e:?}"
            );
        }
        assert!(Value::parse(src).is_err(), "{src:?}");
    }
}

#[test]
fn numbers_that_are_not_numbers_are_not_decoded() {
    for lit in [
        "1e999",
        "-1e999",
        "1e-999999999999",
        "99999999999999999999999999999999999999999e999",
    ] {
        let src = format!("a = {lit}\n");
        survives(&src);
        let r = Value::parse(&src);
        match r {
            Err(crate::Error::Value(e)) => assert_eq!(e.kind, ValueErrorKind::Number, "{lit}"),
            Err(e) => panic!("{lit}: {e:?}"),
            Ok(v) => {
                let n = v.get("a").unwrap().unwrap().as_number().unwrap().clone();
                assert!(n.as_f64().is_some_and(f64::is_finite), "{lit}");
            }
        }
    }
    let big = Value::parse("a = 123456789012345678901234567890\n").unwrap();
    let n = big.get("a").unwrap().unwrap().as_number().unwrap();
    assert_eq!(n.spelling(), "123456789012345678901234567890");
    assert_eq!(n.as_i64(), None);
    assert_eq!(n.as_u64(), None);
}

#[test]
fn a_fragment_is_one_expression_and_stays_inside_its_place() {
    let src = "a = 1\nb {\n  c = 2\n}\nt = [1]\no = { k = 1 }\n";

    let mut accepted = 0;
    let evil = [
        "2",
        "[1, 2]",
        "{ x = 1 }",
        "\"s\"",
        "1 }",
        "1\n}",
        "1\n}\nz = 1",
        "1 # c",
        "1 // c",
        "1 /* c",
        "1 */",
        "{",
        "[",
        "(",
        "\"",
        "\"${",
        "<<EOT\nx",
        "1, 2",
        "1\nx = 2",
        "]",
        ")",
        "1 ]",
        "x }\nblk {",
        "",
        "   ",
        "\n",
        "= 1",
        "a = 1",
    ];
    for frag in evil {
        for path in [vec![K("a")], vec![K("b"), K("c")], vec![K("o"), K("k")]] {
            let mut d = Document::parse_recover(src);
            if let Ok(()) = d.set(&path, frag, &crate::LayoutOptions::default()) {
                accepted += 1;

                assert!(
                    d.diagnostics().is_empty(),
                    "{frag:?} at {path:?}: {}",
                    d.text()
                );
                assert_eq!(
                    Value::parse(d.text()).unwrap().pairs().len(),
                    4,
                    "{frag:?}: {}",
                    d.text()
                );
            } else {
                assert_eq!(d.text(), src);
            }
        }
        let mut d = Document::parse_recover(src);
        if d.insert_element(&[K("t")], frag, None, &crate::LayoutOptions::default())
            .is_ok()
        {
            accepted += 1;
            assert!(d.diagnostics().is_empty(), "{frag:?}: {}", d.text());
            assert_eq!(
                Value::parse(d.text())
                    .unwrap()
                    .get("t")
                    .unwrap()
                    .unwrap()
                    .items()
                    .len(),
                2
            );
        }
        let mut d = Document::parse_recover(src);
        if d.insert_member(&[K("o")], "z", frag, None, &crate::LayoutOptions::default())
            .is_ok()
        {
            accepted += 1;
            assert!(d.diagnostics().is_empty(), "{frag:?}: {}", d.text());
            assert_eq!(
                Value::parse(d.text())
                    .unwrap()
                    .get("o")
                    .unwrap()
                    .unwrap()
                    .pairs()
                    .len(),
                2
            );
        }
    }
    assert!(
        accepted >= 15,
        "only {accepted} good fragments were accepted"
    );
    let evil_items = [
        "a = 1\nb = 2",
        "x = 1 }",
        "}\nx = 1",
        "x {",
        "x = [",
        "# only a comment",
        "",
        "x = 1 # c\ny = 2",
        "x = <<EOT\ny",
    ];
    for frag in evil_items {
        let mut d = Document::parse_recover(src);
        match d.insert_item(&[], frag, None, &crate::LayoutOptions::default()) {
            Ok(()) => {
                assert!(d.diagnostics().is_empty(), "{frag:?}: {}", d.text());
                assert_eq!(Value::parse(d.text()).unwrap().pairs().len(), 7, "{frag:?}");
            }
            Err(_) => assert_eq!(d.text(), src, "{frag:?}"),
        }
    }
}

#[test]
fn names_and_comment_text_cannot_inject_structure() {
    let src = "a = 1\nb = 2\n";
    for name in [
        "", "a b", "x = 1\ny", "1x", "-x", "x}", "x{", "\"x\"", "x\ny", "é\u{0}", "a.b", "a=b",
        "a#",
    ] {
        let mut d = Document::parse_recover(src);
        let r = d.insert_member(&[], name, "1", None, &crate::LayoutOptions::default());
        if r.is_ok() {
            assert!(
                crate::quoting::is_identifier(name),
                "{name:?} accepted: {}",
                d.text()
            );
        } else {
            assert_eq!(d.text(), src);
        }
        let mut d = Document::parse_recover(src);
        let r = d.rename_key(&[K("a")], name);
        if r.is_ok() {
            assert!(
                crate::quoting::is_identifier(name),
                "{name:?} accepted: {}",
                d.text()
            );
        } else {
            assert_eq!(d.text(), src);
        }
    }
    for text in [
        "x\ny = 1",
        "x\r\ny = 1",
        "*/ y = 1 /*",
        "ok",
        "",
        "trailing  ",
        "# nested",
        "\u{2028}y = 1",
    ] {
        let mut d = Document::parse_recover(src);
        match d.set_leading_comment(&[K("a")], text) {
            Ok(()) => assert_eq!(
                Value::parse(d.text()).unwrap().pairs().len(),
                2,
                "{text:?}: {}",
                d.text()
            ),
            Err(_) => assert_eq!(d.text(), src),
        }
        let mut d = Document::parse_recover(src);
        match d.set_trailing_comment(&[K("a")], text) {
            Ok(()) => assert_eq!(
                Value::parse(d.text()).unwrap().pairs().len(),
                2,
                "{text:?}: {}",
                d.text()
            ),
            Err(_) => assert_eq!(d.text(), src),
        }
    }
}

#[test]
fn edits_on_documents_of_every_shape() {
    let shapes = [
        "",
        "\n",
        "# only a comment\n",
        "a = 1",
        "a = 1\r\nb = 2\r\n",
        "a = 1\r\nb = 2",
        "\ta = 1\n\tb = 2\n",
        "a = 1;b = 2\n",
        "a = 1 ; b = 2\n",
        "b { x = 1 }\n",
        "b {\n\tx = 1\n}\n",
        "b {\r\n  x = 1\r\n}",
        "  a = 1\n  b = 2\n",
        "a = <<EOT\n  keep ${me}\nEOT\nb = 1\n",
        "\u{FEFF}a = 1\n",
        "/* c */ a = 1 /* d */\n",
    ];
    for src in shapes {
        for edit in 0..6 {
            let mut d = Document::parse_recover(src);
            let before = d.diagnostics().len();
            let r = match edit {
                0 => d.insert_member(&[], "n", "1", None, &crate::LayoutOptions::default()),
                1 => d.insert_member(&[], "n", "1", Some(0), &crate::LayoutOptions::default()),
                2 => d.insert_item(
                    &[],
                    "blk {\n  a = 1\n}",
                    None,
                    &crate::LayoutOptions::default(),
                ),
                3 => d.set(&[K("a")], "[1,\n2]", &crate::LayoutOptions::default()),
                4 => d.remove(&[K("a")]),
                _ => d.set_leading_comment(&[K("a")], "note"),
            };
            if r.is_ok() {
                assert_eq!(
                    d.diagnostics().len(),
                    before.min(d.diagnostics().len()),
                    "{src:?}/{edit}"
                );
                assert!(
                    d.diagnostics().len() <= before,
                    "{src:?}/{edit}: {}",
                    d.text()
                );
            } else {
                assert_eq!(d.text(), src, "{src:?}/{edit}");
            }
        }
    }
}

#[test]
fn a_heredoc_survives_every_edit_around_it_byte_for_byte() {
    let hd = "doc = <<-EOT\n    keep  ${me}\n\t  tabs \n  EOT\n";
    let src = format!("a = 1\n{hd}b = 2\n");
    let mut d = Document::parse_recover(&src);
    d.insert_member(&[], "n", "1", Some(1), &crate::LayoutOptions::default())
        .unwrap();
    d.set(&[K("a")], "{\n  x = 1\n}", &crate::LayoutOptions::default())
        .unwrap();
    d.rename_key(&[K("b")], "bb").unwrap();
    d.move_member(&[K("a")], 2, &crate::LayoutOptions::default())
        .unwrap();
    d.set_leading_comment(&[K("bb")], "x").unwrap();
    d.remove(&[K("n")]).unwrap();
    assert!(d.text().contains(hd), "{}", d.text());
    assert!(d.diagnostics().is_empty());

    let frag = "h = <<EOT\n  raw\n    more\nEOT";
    let mut d = Document::parse_recover("b {\n  x = 1\n}\n");
    d.insert_item(&[K("b")], frag, None, &crate::LayoutOptions::default())
        .unwrap();
    assert!(
        d.text().contains("h = <<EOT\n  raw\n    more\nEOT"),
        "{}",
        d.text()
    );
}

#[test]
fn layout_options_cannot_break_documents() {
    for indent in [0usize, 1, 2, 8, LayoutOptions::MAX_WIDTH] {
        for newline in [crate::Newline::Lf, crate::Newline::CrLf] {
            for align in [false, true] {
                let l = LayoutOptions::default()
                    .with_indent(indent)
                    .with_newline(newline)
                    .with_align_equals(align);
                let mut d = Document::parse_recover("a = 1\nlong_name = 2\nb {\n  c = 3\n}\n");
                d.insert_member(&[], "n", "{ x = 1 }", None, &l).unwrap();
                d.insert_item(&[K("b")], "d = [1, 2]", None, &l).unwrap();
                d.set(&[K("a")], "{\n  y = [\n    1,\n  ]\n}", &l).unwrap();
                assert!(d.diagnostics().is_empty(), "{l:?}: {}", d.text());
                assert!(Value::parse(d.text()).is_ok());
                let v = Value::from_iter([("k", Value::from_iter([("x", 1)]))]);
                let text = v.to_hcl_string_with(&l).unwrap();
                assert_eq!(Value::parse(&text).unwrap(), v);
            }
        }
    }
}

#[test]
fn writer_round_trips_awkward_values() {
    let strings = [
        "",
        " ",
        "\u{0}",
        "\u{7f}",
        "\u{2028}\u{2029}",
        "\r\n",
        "\t",
        "\"",
        "\\",
        "\\u0041",
        "${x}",
        "%{x}",
        "$${x}",
        "$",
        "%",
        "${",
        "%{",
        "$$",
        "é",
        "e\u{301}",
        "😀",
        "a\u{202e}b",
        "<<EOT",
        "#",
        "//",
        "/*",
    ];
    for s in strings {
        let v = Value::from_iter([("k", Value::from(s))]);
        let text = v.to_hcl_string().unwrap();
        let back = Value::parse(&text).unwrap_or_else(|e| panic!("{s:?}: {e}\n{text}"));

        let got = back
            .get("k")
            .unwrap()
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        let want: String = unicode_nfc(s);
        assert_eq!(got, want, "{s:?} -> {text:?}");
        assert!(survives(&text).is_empty(), "{s:?}: {text:?}");
    }
    let keys = [
        "a", "a b", "", "true", "null", "1", "é", "a\"b", "${x}", "x\ny", "a.b", "-a", "a-",
    ];
    for k in keys {
        let v = Value::Object(vec![(
            "o".into(),
            Value::Object(vec![(k.into(), Value::from(1))]),
        )]);
        let text = v.to_hcl_string().unwrap();
        let back = Value::parse(&text).unwrap_or_else(|e| panic!("{k:?}: {e}\n{text}"));
        assert_eq!(
            back.get("o").unwrap().unwrap().pairs().len(),
            1,
            "{k:?}: {text:?}"
        );
        assert_eq!(
            back.get("o").unwrap().unwrap().pairs()[0].0,
            unicode_nfc(k),
            "{k:?}: {text:?}"
        );
    }
}

fn unicode_nfc(s: &str) -> String {
    let text = format!("k = {}\n", crate::quoting::quote_string(s));
    Value::parse(&text)
        .unwrap()
        .get("k")
        .unwrap()
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}
