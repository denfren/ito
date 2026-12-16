use crate::edit::{self, TriviaOptions};
use crate::{EditError, Seg, SegBuf, SyntaxTree, ast, parse, segs};
use ito_testkit::Rng;
use itocore::{BlankPolicy, RemoveOptions, TriviaErrorKind};
use pretty_assertions::assert_eq;

fn k(s: &str) -> Seg<'_> {
    Seg::key(s)
}

fn v(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|s| s.to_string()).collect()
}

fn before(src: &str, path: &[Seg]) -> Vec<String> {
    ast::trivia_before(&parse(src).unwrap(), path)
        .unwrap()
        .unwrap()
}

fn after(src: &str, path: &[Seg]) -> Vec<String> {
    ast::trivia_after(&parse(src).unwrap(), path)
        .unwrap()
        .unwrap()
}

fn set_before(src: &str, path: &[Seg], lines: &[&str]) -> Result<String, EditError> {
    let mut t = parse(src).unwrap();
    edit::set_trivia_before(&mut t, path, &v(lines))?;
    Ok(t.emit())
}

fn set_after(src: &str, path: &[Seg], lines: &[&str]) -> Result<String, EditError> {
    let mut t = parse(src).unwrap();
    edit::set_trivia_after(&mut t, path, &v(lines))?;
    Ok(t.emit())
}

fn kind(e: EditError) -> TriviaErrorKind {
    match e {
        EditError::Trivia(t) => t.kind,
        other => panic!("not a trivia error: {other}"),
    }
}

const SHAPES: [&str; 17] = [
    "C", "CB", "C_B", "BC", "B_C", "CBC", "C_B_C", "BCB", "B_CB", "B_C_B", "B_C_CB", "B_C_C_B",
    "CCB", "C_CB", "CC_B", "BC_C", "B_C_C",
];

fn render(shape: &str, indent: &str, eol: &str) -> (String, usize) {
    let last_b = shape.rfind('B');
    let (mut out, mut nb, mut nc) = (format!("{{{eol}"), 0, 0);
    for (i, ch) in shape.char_indices() {
        match ch {
            'B' => {
                nb += 1;
                let sep = if Some(i) == last_b { "" } else { "," };
                out += &format!("{indent}\"b{nb}\": {{\"x\": 1}}{sep}{eol}");
            }
            'C' => {
                nc += 1;
                out += &format!("{indent}// c{nc}{eol}");
            }
            _ => out += eol,
        }
    }
    out += &format!("}}{eol}");
    (out, nb)
}

fn assert_identity(src: &str, paths: &[Vec<String>]) {
    let tree = parse(src).unwrap();
    let mut all: Vec<Vec<Seg>> = vec![vec![]];
    for p in paths {
        all.push(p.iter().map(|s| k(s)).collect());
    }
    for path in &all {
        for which in 0..3 {
            let got = match which {
                0 => ast::trivia_before(&tree, path),
                1 => ast::trivia_after(&tree, path),
                _ => ast::trivia_inside(&tree, path),
            };
            let Ok(Some(lines)) = got else { continue };
            let mut t = parse(src).unwrap();
            match which {
                0 => edit::set_trivia_before(&mut t, path, &lines),
                1 => edit::set_trivia_after(&mut t, path, &lines),
                _ => edit::set_trivia_inside(&mut t, path, &lines),
            }
            .unwrap_or_else(|e| panic!("{src:?} {path:?} {which}: {e}"));
            assert_eq!(t.emit(), src, "identity at {path:?} slot {which}");
        }
    }
}

#[test]
fn identity_on_the_17_shapes() {
    for shape in SHAPES {
        for (indent, eol) in [("", "\n"), ("  ", "\n"), ("  ", "\r\n"), ("\t", "\n")] {
            let (src, nb) = render(shape, indent, eol);
            let paths: Vec<Vec<String>> = (1..=nb).map(|i| vec![format!("b{i}")]).collect();
            assert_identity(&src, &paths);

            let t = parse(&src).unwrap();
            for i in 1..nb {
                let a = ast::trivia_after(&t, &[k(&format!("b{i}"))])
                    .unwrap()
                    .unwrap();
                let b = ast::trivia_before(&t, &[k(&format!("b{}", i + 1))])
                    .unwrap()
                    .unwrap();
                assert_eq!(a, b, "{shape} {i}");
            }
        }
    }
}

#[test]
fn shapes_read_as_expected() {
    let (src, _) = render("B_C_B", "  ", "\n");
    assert_eq!(before(&src, &[k("b2")]), v(&["", "  // c1", ""]));
    let (src, _) = render("CB", "  ", "\n");
    assert_eq!(before(&src, &[k("b1")]), v(&["  // c1"]));
    let (src, _) = render("BC", "  ", "\n");
    assert_eq!(after(&src, &[k("b1")]), v(&["  // c1"]));
    let (src, _) = render("B_C_C", "", "\n");
    assert_eq!(after(&src, &[k("b1")]), v(&["", "// c1", "", "// c2"]));
}

#[test]
fn identity_on_the_root_outside_comments() {
    for src in [
        "// c1\n{\"b1\": 1}\n",
        "{\"b1\": 1}\n// c1\n",
        "// c1\n{\"b1\": 1}\n// c2\n",
        "// c1\n\n/* c2\n   c3 */\n{\"b1\": 1}\n\n// c4",
        "\u{feff}// c1\n[1]\n",
    ] {
        assert_identity(src, &[]);
    }
}

#[test]
fn identity_on_mixed_shapes() {
    for src in [
        "{\"a\":1,\"b\":2}",
        "{ \"a\" : 1 , \"b\" : [ 1 , 2 ] }",
        "{\n  \"a\": 1, // t\n  /* b */ \"b\": 2,\n\n  \"c\": [ // o\n    1,\n\n    // two\n    2\n  ]\n}\n",
        "[\n  /* multi\n     line */\n  1, /* x */ 2\n]",
        "{}",
        "{\n}",
        "{\n  // only\n}\n",
        "[ ]\n",
        "{\r\n  \"a\": 1,\r\n  // m\r\n  \"b\": 2\r\n}\r\n",
        "{\n  \"a\": 1,\r\n  // m\n  \"b\": /* a\r\nb */ 2\r}",
    ] {
        let tree = parse(src).unwrap();

        let mut paths = vec![];
        collect(
            &crate::Value::from_tree(&tree).unwrap(),
            &mut vec![],
            &mut paths,
        );
        assert_identity(src, &paths);
    }
}

fn collect(v: &crate::Value, cur: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    if let crate::Value::Object(pairs) = v {
        for (key, val) in pairs.iter() {
            cur.push(key.to_string());
            out.push(cur.clone());
            collect(val, cur, out);
            cur.pop();
        }
    }
}

#[test]
fn strict_mode_rejects_comment_lines() {
    let src = "{\n  \"a\": 1\n}\n";
    let mut t = parse(src).unwrap();
    let strict = TriviaOptions::default().with_comments(false);
    let e = edit::set_trivia_before_with(&mut t, &[k("a")], &v(&["  // c"]), &strict).unwrap_err();
    let EditError::Trivia(e) = e else { panic!() };
    assert!(matches!(
        e.kind,
        TriviaErrorKind::CommentsDisabled {
            line: 1,
            col: 3,
            ..
        }
    ));
    assert!(e.message.contains("comments"), "{}", e.message);

    assert!(edit::set_trivia_before_with(&mut t, &[k("a")], &v(&["/* c */"]), &strict).is_err());
    edit::set_trivia_before_with(&mut t, &[k("a")], &v(&["", "  "]), &strict).unwrap();
    assert_eq!(t.emit(), "{\n\n  \n  \"a\": 1\n}\n");
}

#[test]
fn line_comment_as_the_last_line_before_the_closer() {
    let src = "{\n  \"a\": 1\n  // last\n}\n";
    assert_eq!(after(src, &[k("a")]), v(&["  // last"]));
    assert_eq!(
        set_after("{\n  \"a\": 1\n}\n", &[k("a")], &["  // last"]).unwrap(),
        src
    );
}

#[test]
fn the_gap_after_a_comma_belongs_to_the_following_item() {
    let src = "{\n  \"a\": 1, // tail of a\n\n  // about b\n  \"b\": 2\n}\n";
    assert_eq!(before(src, &[k("b")]), v(&["", "  // about b"]));
    assert_eq!(after(src, &[k("a")]), v(&["", "  // about b"]));

    let out = set_after(src, &[k("a")], &["  // new"]).unwrap();
    assert_eq!(
        out,
        "{\n  \"a\": 1, // tail of a\n  // new\n  \"b\": 2\n}\n"
    );
    assert_eq!(
        ast::trailing_comment(&parse(&out).unwrap(), &[k("a")])
            .unwrap()
            .unwrap(),
        "tail of a"
    );
}

#[test]
fn compact_single_line_json_has_inline_gaps() {
    let src = "{\"a\":1, \"b\":/* x */2}";
    assert_eq!(before(src, &[k("a")]), Vec::<String>::new());
    assert_eq!(before(src, &[k("b")]), v(&[" "]));
    assert_eq!(after(src, &[k("a")]), v(&[" "]));
    assert_eq!(after(src, &[k("b")]), Vec::<String>::new());

    assert_eq!(
        set_before(src, &[k("b")], &[]).unwrap(),
        "{\"a\":1,\"b\":/* x */2}"
    );
    assert_eq!(
        set_before(src, &[k("b")], &["  /* c */ "]).unwrap(),
        "{\"a\":1,  /* c */ \"b\":/* x */2}"
    );

    for lines in [&["// c"][..], &["/* a */", "/* b */"][..]] {
        let e = set_before(src, &[k("b")], lines).unwrap_err();
        assert_eq!(kind(e), TriviaErrorKind::NoGap);
    }

    assert_eq!(before("[1]", &[]), Vec::<String>::new());

    assert_eq!(set_before("[1]", &[], &["// c"]).unwrap(), "// c\n[1]");

    assert_eq!(
        set_after("[1]\n", &[], &["// end"]).unwrap(),
        "[1]\n// end\n"
    );
    assert!(set_after("[1]", &[], &["// end"]).is_err());
}

#[test]
fn empty_object_and_array_interior() {
    for (open, close) in [("{", "}"), ("[", "]")] {
        let src = format!("{open}\n  // c\n\n{close}\n");
        let t = parse(&src).unwrap();
        assert_eq!(
            ast::trivia_inside(&t, &[]).unwrap().unwrap(),
            v(&["  // c", ""])
        );
        let mut t = parse(&format!("{open}{close}")).unwrap();
        assert_eq!(
            ast::trivia_inside(&t, &[]).unwrap().unwrap(),
            Vec::<String>::new()
        );

        assert!(edit::set_trivia_inside(&mut t, &[], &v(&["// c"])).is_err());
        edit::set_trivia_inside(&mut t, &[], &v(&[" /* c */ "])).unwrap();
        assert_eq!(t.emit(), format!("{open} /* c */ {close}"));
        let mut t = parse(&format!("{open}\n{close}")).unwrap();
        edit::set_trivia_inside(&mut t, &[], &v(&["  // c"])).unwrap();
        assert_eq!(t.emit(), format!("{open}\n  // c\n{close}"));
        edit::set_trivia_inside(&mut t, &[], &[]).unwrap();
        assert_eq!(t.emit(), format!("{open}\n{close}"));
    }

    let t = parse("[1]").unwrap();
    assert_eq!(ast::trivia_inside(&t, &[]).unwrap(), None);
    let e = edit::set_trivia_inside(&mut parse("[1]").unwrap(), &[], &[]).unwrap_err();
    assert_eq!(kind(e), TriviaErrorKind::NoGap);
    let t = parse("{\"a\": 1}").unwrap();
    assert_eq!(ast::trivia_inside(&t, &[k("a")]).unwrap(), None);

    let t = parse("{\"a\": {\n  // x\n}}").unwrap();
    assert_eq!(
        ast::trivia_inside(&t, &[k("a")]).unwrap().unwrap(),
        v(&["  // x"])
    );
}

#[test]
fn header_and_footer_around_the_root_value() {
    let src = "// header\n\n/* b */\n{\"a\": 1}\n\n// footer\n";
    assert_eq!(before(src, &[]), v(&["// header", "", "/* b */"]));
    assert_eq!(after(src, &[]), v(&["", "// footer"]));

    let out = set_before("{\"a\": 1}\n", &[], &["// new header"]).unwrap();
    assert_eq!(out, "// new header\n{\"a\": 1}\n");
    let out = set_after("{\"a\": 1}\n", &[], &["// new footer"]).unwrap();
    assert_eq!(out, "{\"a\": 1}\n// new footer\n");

    assert_eq!(after("1\n// end", &[]), v(&["// end"]));

    assert_eq!(after("{} // t", &[]), Vec::<String>::new());
    assert_eq!(
        kind(set_after("{} // t", &[], &["// x"]).unwrap_err()),
        TriviaErrorKind::NoGap
    );
}

#[test]
fn crlf_documents_get_crlf() {
    let src = "{\r\n  \"a\": 1\r\n}\r\n";
    assert_eq!(
        set_before(src, &[k("a")], &["// x", "", "  // y"]).unwrap(),
        "{\r\n// x\r\n\r\n  // y\r\n  \"a\": 1\r\n}\r\n"
    );

    assert_eq!(
        set_after("{\"a\":1}\n", &[], &["// x"]).unwrap(),
        "{\"a\":1}\n// x\n"
    );
}

#[test]
fn bom_is_not_trivia() {
    let src = "\u{feff}// h\n{\"a\": 1}\n";
    assert_eq!(before(src, &[]), v(&["// h"]));
    assert_eq!(
        set_before(src, &[], &["// g", "// h"]).unwrap(),
        "\u{feff}// g\n// h\n{\"a\": 1}\n"
    );
    assert_eq!(set_before(src, &[], &[]).unwrap(), "\u{feff}{\"a\": 1}\n");

    let e = set_before(src, &[], &["\u{feff}"]).unwrap_err();
    assert!(matches!(kind(e), TriviaErrorKind::NotTrivia { .. }));
}

#[test]
fn write_basics() {
    let src = "{\n  \"a\": 1,\n  \"b\": 2\n}\n";

    assert_eq!(set_before(src, &[k("b")], &[]).unwrap(), src);
    assert_eq!(
        set_before(src, &[k("b")], &[""]).unwrap(),
        "{\n  \"a\": 1,\n\n  \"b\": 2\n}\n"
    );
    assert_eq!(
        set_before(src, &[k("b")], &["", "", " "]).unwrap(),
        "{\n  \"a\": 1,\n\n\n \n  \"b\": 2\n}\n"
    );

    assert_eq!(
        set_before(src, &[k("a")], &["  // first"]).unwrap(),
        "{\n  // first\n  \"a\": 1,\n  \"b\": 2\n}\n"
    );
    assert_eq!(
        set_after(src, &[k("b")], &["  // last"]).unwrap(),
        "{\n  \"a\": 1,\n  \"b\": 2\n  // last\n}\n"
    );

    let src2 = "{\n  \"a\": 1,\n\n\n  \"b\": 2\n}\n";
    assert_eq!(set_before(src2, &[k("b")], &[]).unwrap(), src);

    assert_eq!(
        set_before(src, &[k("b")], &["  /* one", "     two */"]).unwrap(),
        "{\n  \"a\": 1,\n  /* one\n     two */\n  \"b\": 2\n}\n"
    );
}

#[test]
fn write_refusals_leave_the_tree_alone() {
    let src = "{\n  \"a\": 1,\n  \"b\": 2\n}\n";
    type Case<'a> = (&'a [&'a str], fn(&TriviaErrorKind) -> bool);
    let cases: [Case; 7] = [
        (&["a\nb"], |k| *k == TriviaErrorKind::LineBreak),
        (&["a\r"], |k| *k == TriviaErrorKind::LineBreak),
        (&["  42"], |k| {
            matches!(
                k,
                TriviaErrorKind::NotTrivia {
                    line: 1,
                    col: 3,
                    ..
                }
            )
        }),
        (&["", "\"x\""], |k| {
            matches!(
                k,
                TriviaErrorKind::NotTrivia {
                    line: 2,
                    col: 1,
                    ..
                }
            )
        }),
        (&["/* open"], |k| {
            matches!(k, TriviaErrorKind::NotTrivia { .. })
        }),
        (&["close */"], |k| {
            matches!(k, TriviaErrorKind::NotTrivia { .. })
        }),
        (&["/* a", "b */ ,"], |k| {
            matches!(k, TriviaErrorKind::NotTrivia { line: 2, .. })
        }),
    ];
    for (lines, ok) in cases {
        let mut t = parse(src).unwrap();
        let e = edit::set_trivia_before(&mut t, &[k("b")], &v(lines)).unwrap_err();
        assert!(ok(&kind(e.clone())), "{lines:?}: {e}");
        assert_eq!(t.emit(), src);
    }

    let mut t = parse(src).unwrap();
    assert!(matches!(
        edit::set_trivia_before(&mut t, &[k("zz")], &[]).unwrap_err(),
        EditError::NotFound(_)
    ));
}

#[test]
fn a_documents_footer_is_no_gap_when_another_follows() {
    let opts = crate::ParseOptions::default().with_multiple_documents(true);
    let t = crate::parse_with("1\n// h2\n2\n", &opts).unwrap();
    assert_eq!(ast::trivia_after(&t, &[Seg::Document(0)]).unwrap(), None);
    assert_eq!(
        ast::trivia_before(&t, &[Seg::Document(1)])
            .unwrap()
            .unwrap(),
        v(&["// h2"])
    );
    assert_eq!(
        ast::trivia_after(&t, &[Seg::Document(1)]).unwrap().unwrap(),
        Vec::<String>::new()
    );
}

fn doc(spec: &str) -> String {
    let mut out = String::from("{\n");
    let toks: Vec<&str> = spec.split_whitespace().collect();
    let last = toks
        .iter()
        .rposition(|t| t.chars().all(|c| c.is_ascii_uppercase()))
        .unwrap();
    for (i, t) in toks.iter().enumerate() {
        match *t {
            "b" => out += "\n",
            t if t.starts_with('#') => out += &format!("  // {}\n", &t[1..]),
            t => out += &format!("  \"{t}\": 1{}\n", if i == last { "" } else { "," }),
        }
    }
    out + "}\n"
}

fn rm(spec: &str, item: &str, o: RemoveOptions) -> String {
    let mut t = parse(&doc(spec)).unwrap();
    edit::remove_with(&mut t, &[k(item)], &o).unwrap();
    t.emit()
}

#[test]
fn remove_option_table() {
    let d = RemoveOptions::default;
    let same = |spec: &str, item: &str, o: RemoveOptions, want: &str| {
        assert_eq!(rm(spec, item, o), doc(want), "{spec} -{item}");
    };
    same("A b B b C", "B", d(), "A b C");
    same("A b b B b b C", "B", d(), "A b C");
    same("A b #B B b C", "B", d(), "A b C");
    same("#h b #B B C", "B", d(), "#h b C");
    same(
        "A b b B b b C",
        "B",
        RemoveOptions {
            blank_before: BlankPolicy::Remove,
            ..d()
        },
        "A b C",
    );
    same(
        "A b b B b b C",
        "B",
        RemoveOptions {
            blank_before: BlankPolicy::Remove,
            blank_after: BlankPolicy::Remove,
            ..d()
        },
        "A C",
    );
    same(
        "A b #B B b C",
        "B",
        RemoveOptions {
            comment: false,
            ..d()
        },
        "A b #B b C",
    );
    same("A b B", "B", d(), "A");
    same("A b B b", "B", d(), "A b");
    same("B b C", "B", d(), "C");
    same("b B b C", "B", d(), "b C");
    same(
        "A b b B b b C",
        "B",
        RemoveOptions {
            blank_before: BlankPolicy::Keep,
            ..d()
        },
        "A b b b C",
    );
    same(
        "A b b B b b C",
        "B",
        RemoveOptions {
            blank_after: BlankPolicy::Keep,
            ..d()
        },
        "A b b b C",
    );
    same(
        "A b b B b b C",
        "B",
        RemoveOptions::ITEM_ONLY,
        "A b b b b C",
    );
    same("A #x b B b C", "B", d(), "A #x b C");
}

#[test]
fn remove_keeps_a_trailing_comment_when_comments_stay() {
    let src = "{\n  \"a\": 1,\n  // up\n  \"b\": 2, // tail\n  \"c\": 3\n}\n";
    let mut t = parse(src).unwrap();
    edit::remove_with(
        &mut t,
        &[k("b")],
        &RemoveOptions {
            comment: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        t.emit(),
        "{\n  \"a\": 1,\n  // up\n  // tail\n  \"c\": 3\n}\n"
    );
    let mut t = parse(src).unwrap();
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "{\n  \"a\": 1,\n  \"c\": 3\n}\n");
}

#[test]
fn remove_preserves_unrelated_bytes() {
    let src = "{\r\n  \"a\": 1,\r\n\r\n  \"b\": 2,\r\n\r\n  \"c\": 3\n}\r\n";
    let mut t = parse(src).unwrap();
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "{\r\n  \"a\": 1,\r\n\r\n  \"c\": 3\n}\r\n");
}

const LINE_PIECES: [&str; 22] = [
    "",
    " ",
    "  ",
    "\t",
    "// c",
    "  // c",
    "//",
    "/* b */",
    "  /* b */  ",
    "/* open",
    "close */",
    "/*",
    "*/",
    "\"s\"",
    "1",
    ",",
    "{",
    "}",
    "//\u{e9}",
    "a b",
    "/* x */ // y",
    "  \u{feff}",
];

const DOCS: [&str; 7] = [
    "{\n  \"a\": 1,\n  \"b\": [1, 2],\n  \"c\": {}\n}\n",
    "{\"a\":1,\"b\":[1,2],\"c\":{}}",
    "// h\n[\n  // x\n  1, // t\n\n  2\n]\n// f\n",
    "{\r\n  \"a\": {\r\n    \"x\": [ ]\r\n  }\r\n}\r\n",
    "[ ]",
    "[[], {}, [\n\n]]",
    "\u{feff}{\"k\": [1, /* c */ 2]}",
];

fn all_paths(tree: &SyntaxTree) -> Vec<Vec<SegBuf>> {
    fn walk(v: &crate::Value, cur: &mut Vec<SegBuf>, out: &mut Vec<Vec<SegBuf>>) {
        match v {
            crate::Value::Object(p) => {
                for (key, val) in p.iter() {
                    cur.push(SegBuf::from(key.to_string().as_str()));
                    out.push(cur.clone());
                    walk(val, cur, out);
                    cur.pop();
                }
            }
            crate::Value::Array(items) => {
                for (i, val) in items.iter().enumerate() {
                    cur.push(SegBuf::Index(i));
                    out.push(cur.clone());
                    walk(val, cur, out);
                    cur.pop();
                }
            }
            _ => {}
        }
    }
    let mut out = vec![vec![]];
    walk(
        &crate::Value::from_tree(tree).unwrap(),
        &mut vec![],
        &mut out,
    );
    out
}

#[test]
fn sweep_accepted_trivia_never_changes_the_value_and_rejected_changes_nothing() {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let (mut accepted, mut rejected) = (0, 0);
    for src in DOCS {
        let base = parse(src).unwrap();
        let value = crate::Value::from_tree(&base).unwrap();
        for path in all_paths(&base) {
            let path = segs(&path);
            for round in 0..40 {
                let n = (rng.next() % 4) as usize;
                let lines: Vec<String> =
                    (0..n).map(|_| rng.pick(&LINE_PIECES).to_string()).collect();
                let mut t = parse(src).unwrap();
                let res = match round % 3 {
                    0 => edit::set_trivia_before(&mut t, &path, &lines),
                    1 => edit::set_trivia_after(&mut t, &path, &lines),
                    _ => edit::set_trivia_inside(&mut t, &path, &lines),
                };
                match res {
                    Ok(()) => {
                        accepted += 1;
                        let out = t.emit();
                        let re = parse(&out)
                            .unwrap_or_else(|e| panic!("{src:?} {lines:?}: {e}\n{out:?}"));
                        assert_eq!(
                            crate::Value::from_tree(&re).unwrap(),
                            value,
                            "{src:?} {lines:?}"
                        );
                        assert_eq!(re.emit(), out);

                        if round % 3 != 2 {
                            let back = if round % 3 == 0 {
                                ast::trivia_before(&t, &path)
                            } else {
                                ast::trivia_after(&t, &path)
                            };
                            if let Ok(Some(back)) = back
                                && back.len() == lines.len()
                            {
                                assert_eq!(back, lines, "{src:?} {path:?}");
                            }
                        }
                    }
                    Err(_) => {
                        rejected += 1;
                        assert_eq!(t.emit(), src);
                    }
                }
            }
        }
    }
    assert!(
        accepted > 200 && rejected > 200,
        "{accepted} accepted, {rejected} rejected"
    );
}

#[test]
fn sweep_remove_options_keep_the_document_valid() {
    let srcs = [
        "{\n  \"a\": 1,\n\n  // b\n  \"b\": 2, // t\n\n\n  \"c\": 3\n}\n",
        "[\n  1,\n\n  // two\n  2,\n  3\n]\n",
        "{\n  // only\n  \"a\": 1\n}",
        "{\n\n  \"a\": 1\n\n}\n",
    ];
    let pols = [
        BlankPolicy::Keep,
        BlankPolicy::Collapse,
        BlankPolicy::Remove,
    ];
    for src in srcs {
        let base = parse(src).unwrap();
        for path in all_paths(&base).into_iter().filter(|p| !p.is_empty()) {
            let path = segs(&path);
            for comment in [true, false] {
                for bb in pols {
                    for ba in pols {
                        let mut t = parse(src).unwrap();
                        let o = RemoveOptions {
                            comment,
                            blank_before: bb,
                            blank_after: ba,
                        };
                        edit::remove_with(&mut t, &path, &o)
                            .unwrap_or_else(|e| panic!("{src:?} {path:?}: {e}"));
                        parse(&t.emit()).unwrap_or_else(|e| {
                            panic!("{src:?} {path:?} {o:?}: {e}\n{}", t.emit())
                        });
                    }
                }
            }
        }
    }
}

#[test]
fn a_read_has_three_outcomes_like_get() {
    let t = parse("{\"a\": 1, \"a\": 2,\n\"b\": [1], \"e\": {\n}}").unwrap();

    assert!(matches!(
        ast::trivia_before(&t, &[k("a")]),
        Err(crate::PathError::AmbiguousKey(_))
    ));
    assert!(ast::trivia_after(&t, &[k("a")]).is_err());
    assert!(ast::trivia_inside(&t, &[k("a")]).is_err());
    assert!(matches!(
        ast::trivia_before(&t, &[k("b"), Seg::Document(0)]),
        Err(crate::PathError::InvalidInput(_))
    ));

    assert_eq!(ast::trivia_inside(&t, &[k("b")]).unwrap(), None);

    assert_eq!(ast::trivia_before(&t, &[k("b")]).unwrap(), Some(vec![]));
    assert_eq!(ast::trivia_inside(&t, &[k("e")]).unwrap(), Some(vec![]));
}

#[test]
fn a_missing_item_is_an_error_with_the_stop_position() {
    let t = parse("{\"a\": 1, \"b\": [1]}").unwrap();
    for read in [ast::trivia_before, ast::trivia_after, ast::trivia_inside] {
        let e = read(&t, &[k("zz")]).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");
    }
}

#[test]
fn a_step_through_a_scalar_is_an_error() {
    let t = parse("{\"a\": 1}").unwrap();
    let e = ast::trivia_before(&t, &[k("a"), k("x")]).unwrap_err();
    assert!(e.is_not_found());
}

#[test]
fn an_index_past_the_end_is_an_error() {
    let t = parse("{\"b\": [1]}").unwrap();
    let e = ast::trivia_after(&t, &[k("b"), Seg::Index(9)]).unwrap_err();
    assert!(e.is_not_found());
}

#[test]
fn an_ambiguous_key_is_an_error_but_not_a_missing_item() {
    let t = parse("{\"a\": 1, \"a\": 2}").unwrap();
    let e = ast::trivia_before(&t, &[k("a")]).unwrap_err();
    assert!(!e.is_not_found());
}

#[test]
fn a_resolved_item_without_trivia_is_ok_none_or_an_empty_gap() {
    let t = parse("{\"a\": 1,\n\"b\": [1], \"e\": {\n}}").unwrap();

    assert_eq!(ast::trivia_before(&t, &[k("b")]).unwrap(), Some(vec![]));

    assert_eq!(ast::trivia_inside(&t, &[k("b")]).unwrap(), None);
    assert_eq!(ast::trivia_inside(&t, &[k("a")]).unwrap(), None);
}
