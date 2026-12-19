use crate::tests::common::Rng;
use crate::{
    BlankPolicy, Document, EditError, RemoveOptions, Seg, TriviaErrorKind, ast, edit, parse,
    parse_recover,
};

#[allow(non_snake_case)]
fn K(s: &str) -> Seg<'_> {
    Seg::key(s)
}

fn lines(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn doc(src: &str) -> Document {
    Document::parse(src).unwrap_or_else(|e| panic!("{src:?}: {e}"))
}

fn kind(e: &EditError) -> TriviaErrorKind {
    match e {
        EditError::Trivia(t) => t.kind.clone(),
        other => panic!("not a trivia error: {other:?}"),
    }
}

fn set_before(src: &str, path: &[Seg<'_>], l: &[&str]) -> Result<String, EditError> {
    let mut t = parse_recover(src).0;
    let r = edit::set_trivia_before(&mut t, path, &lines(l));
    if r.is_err() {
        assert_eq!(t.emit(), src, "a refused set changes nothing");
    }
    r.map(|()| t.emit())
}

fn set_after(src: &str, path: &[Seg<'_>], l: &[&str]) -> Result<String, EditError> {
    let mut t = parse_recover(src).0;
    let r = edit::set_trivia_after(&mut t, path, &lines(l));
    if r.is_err() {
        assert_eq!(t.emit(), src, "a refused set changes nothing");
    }
    r.map(|()| t.emit())
}

fn set_inside(src: &str, path: &[Seg<'_>], l: &[&str]) -> Result<String, EditError> {
    let mut t = parse_recover(src).0;
    let r = edit::set_trivia_inside(&mut t, path, &lines(l));
    if r.is_err() {
        assert_eq!(t.emit(), src, "a refused set changes nothing");
    }
    r.map(|()| t.emit())
}

fn before(src: &str, path: &[Seg<'_>]) -> Option<Vec<String>> {
    ast::trivia_before(&parse_recover(src).0, path).unwrap()
}

fn after(src: &str, path: &[Seg<'_>]) -> Option<Vec<String>> {
    ast::trivia_after(&parse_recover(src).0, path).unwrap()
}

fn inside(src: &str, path: &[Seg<'_>]) -> Option<Vec<String>> {
    ast::trivia_inside(&parse_recover(src).0, path).unwrap()
}

const SHAPES: &[&str] = &[
    "C", "CB", "C_B", "BC", "B_C", "CBC", "C_B_C", "BCB", "B_CB", "B_C_B", "B_C_CB", "B_C_C_B",
    "CCB", "C_CB", "CC_B", "BC_C", "B_C_C",
];

fn render(shape: &str, nl: &str, flavour: usize) -> (String, Vec<String>) {
    let (mut out, mut gap_lines) = (String::new(), Vec::new());
    let (mut nb, mut nc) = (0, 0);
    for ch in shape.chars() {
        match ch {
            'B' => {
                nb += 1;
                out.push_str(&format!("b{nb} {{{nl}  x = 1{nl}}}{nl}"));
            }
            'C' => {
                nc += 1;
                let ls: Vec<String> = match (flavour + nc) % 4 {
                    0 => vec![format!("# c{nc}")],
                    1 => vec![format!("// c{nc}")],
                    2 => vec![format!("  /* c{nc} */")],
                    _ => vec![format!("/* c{nc}"), "   more */".to_string()],
                };
                for l in &ls {
                    out.push_str(l);
                    out.push_str(nl);
                }
                gap_lines.extend(ls);
            }
            _ => {
                out.push_str(nl);
                gap_lines.push(String::new());
            }
        }
    }
    (out, gap_lines)
}

fn gaps(tree: &crate::SyntaxTree, n: usize) -> Vec<Vec<String>> {
    if n == 0 {
        return vec![
            ast::trivia_inside(tree, &[])
                .unwrap()
                .expect("the file is a gap"),
        ];
    }
    let mut out = vec![
        ast::trivia_before(tree, &[K("b1")])
            .unwrap()
            .expect("header"),
    ];
    for i in 1..=n {
        let a = ast::trivia_after(tree, &[K(&format!("b{i}"))])
            .unwrap()
            .expect("after");
        if i < n {
            let b = ast::trivia_before(tree, &[K(&format!("b{}", i + 1))])
                .unwrap()
                .expect("before");
            assert_eq!(a, b, "after(b{i}) and before(b{}) are one gap", i + 1);
        }
        out.push(a);
    }
    out
}

#[test]
fn the_seventeen_shapes_read_every_comment_once_and_identity_is_byte_identical() {
    for shape in SHAPES {
        for nl in ["\n", "\r\n"] {
            for flavour in 0..4 {
                for bom in [false, true] {
                    let (body, expected) = render(shape, nl, flavour);
                    let src = format!("{}{body}", if bom { "\u{FEFF}" } else { "" });
                    let n = shape.matches('B').count();
                    let tree = parse(&src)
                        .unwrap_or_else(|e| panic!("{src:?}: {e}"))
                        .clone();
                    let all = gaps(&tree, n);
                    let flat: Vec<String> = all.iter().flatten().cloned().collect();
                    assert_eq!(flat, expected, "{shape} {src:?}");

                    let mut t = tree.clone();
                    for i in 1..=n {
                        let name = format!("b{i}");
                        let p = [K(&name)];
                        let b = ast::trivia_before(&t, &p).unwrap().unwrap();
                        edit::set_trivia_before(&mut t, &p, &b).unwrap();
                        let a = ast::trivia_after(&t, &p).unwrap().unwrap();
                        edit::set_trivia_after(&mut t, &p, &a).unwrap();
                    }
                    if n == 0 {
                        let g = ast::trivia_inside(&t, &[]).unwrap().unwrap();
                        edit::set_trivia_inside(&mut t, &[], &g).unwrap();
                    }
                    assert_eq!(t.emit(), src, "{shape} identity");

                    let mut t = tree.clone();
                    for i in 2..=n {
                        let g = ast::trivia_after(&t, &[K(&format!("b{}", i - 1))])
                            .unwrap()
                            .unwrap();
                        edit::set_trivia_before(&mut t, &[K(&format!("b{i}"))], &g).unwrap();
                    }
                    assert_eq!(t.emit(), src, "{shape} identity via the other side");
                }
            }
        }
    }
}

#[test]
fn nested_items_have_gaps_in_their_own_body() {
    let src = "b {\n  # first\n  x = 1\n\n  y = 2\n  # last\n}\n";
    assert_eq!(before(src, &[K("b"), K("x")]).unwrap(), ["  # first"]);
    assert_eq!(after(src, &[K("b"), K("x")]).unwrap(), [""]);
    assert_eq!(after(src, &[K("b"), K("y")]).unwrap(), ["  # last"]);

    assert_eq!(before(src, &[K("b")]).unwrap(), Vec::<String>::new());
    assert_eq!(after(src, &[K("b")]).unwrap(), Vec::<String>::new());
    assert_eq!(
        set_after(src, &[K("b"), K("y")], &["", "  // done"]).unwrap(),
        "b {\n  # first\n  x = 1\n\n  y = 2\n\n  // done\n}\n"
    );
}

#[test]
fn empty_list_is_no_trivia_at_all() {
    let src = "a = 1\n\n# c\n\nb = 2\n";
    assert_eq!(set_before(src, &[K("b")], &[]).unwrap(), "a = 1\nb = 2\n");
    assert_eq!(set_after(src, &[K("a")], &[]).unwrap(), "a = 1\nb = 2\n");
}

#[test]
fn one_blank_line_and_only_blank_lines() {
    let src = "a = 1\nb = 2\n";
    assert_eq!(
        set_before(src, &[K("b")], &[""]).unwrap(),
        "a = 1\n\nb = 2\n"
    );
    assert_eq!(
        set_before(src, &[K("b")], &["", "  ", ""]).unwrap(),
        "a = 1\n\n  \n\nb = 2\n"
    );

    assert_eq!(before("a = 1\n \t\nb = 2\n", &[K("b")]).unwrap(), [" \t"]);
}

#[test]
fn a_line_break_in_a_line_is_refused() {
    for bad in ["# a\n# b", "# a\r", "x\r\ny"] {
        let e = set_before("a = 1\nb = 2\n", &[K("b")], &[bad]).unwrap_err();
        assert_eq!(kind(&e), TriviaErrorKind::LineBreak, "{bad:?}");
    }
}

#[test]
fn all_three_comment_forms_are_trivia() {
    let l = [
        "# hash",
        "// slash",
        "/* block */",
        "\t/* multi",
        "   line */",
        "",
    ];
    let out = set_before("a = 1\nb = 2\n", &[K("b")], &l).unwrap();
    assert_eq!(
        out,
        "a = 1\n# hash\n// slash\n/* block */\n\t/* multi\n   line */\n\nb = 2\n"
    );
    assert_eq!(before(&out, &[K("b")]).unwrap(), l);
}

#[test]
fn not_trivia_is_refused_with_the_position() {
    let e = set_before("a = 1\nb = 2\n", &[K("b")], &["# ok", "  x = 1"]).unwrap_err();
    let TriviaErrorKind::NotTrivia { line, col, found } = kind(&e) else {
        panic!("{e:?}")
    };
    assert_eq!((line, col), (2, 3));
    assert!(found.starts_with('x'), "{found}");

    let e = set_before("a = 1\nb = 2\n", &[K("b")], &["/* c */ x"]).unwrap_err();
    assert!(matches!(
        kind(&e),
        TriviaErrorKind::NotTrivia { col: 9, .. }
    ));

    for bad in ["\u{FEFF}", "*/", "}", "<<EOT", "\"s\""] {
        let e = set_before("a = 1\nb = 2\n", &[K("b")], &[bad]).unwrap_err();
        assert!(
            matches!(kind(&e), TriviaErrorKind::NotTrivia { .. }),
            "{bad:?}"
        );
    }
}

#[test]
fn an_unterminated_block_comment_is_not_trivia() {
    for l in [
        &["/* open"][..],
        &["# a", "/* open", "still"],
        &["/*"],
        &["/*/"],
    ] {
        let e = set_before("a = 1\nb = 2\n", &[K("b")], l).unwrap_err();
        assert!(
            matches!(kind(&e), TriviaErrorKind::NotTrivia { .. }),
            "{l:?}"
        );
    }

    set_before("a = 1\nb = 2\n", &[K("b")], &["/* open", "  close */"]).unwrap();
    let e = set_before("a = 1\nb = 2\n", &[K("b")], &["/* open", "  */ x"]).unwrap_err();
    assert!(matches!(
        kind(&e),
        TriviaErrorKind::NotTrivia { line: 2, .. }
    ));
}

#[test]
fn an_inline_block_comment_before_a_token_is_the_items_own_line() {
    let src = "a = 1\n/* c */ b = 2\n";

    assert_eq!(before(src, &[K("b")]).unwrap(), Vec::<String>::new());
    assert_eq!(
        set_before(src, &[K("b")], &["# above"]).unwrap(),
        "a = 1\n# above\n/* c */ b = 2\n"
    );

    let src = "a = 1\n/* x\n y */ b = 2\n";
    assert_eq!(before(src, &[K("b")]), None);
    assert_eq!(after(src, &[K("a")]), None);
    let e = set_before(src, &[K("b")], &[]).unwrap_err();
    assert_eq!(kind(&e), TriviaErrorKind::NoGap);

    let src = "a = 1 /* x\n y */\nb = 2\n";
    assert_eq!(after(src, &[K("a")]), None);
}

#[test]
fn same_line_comments_are_not_trivia() {
    let src = "a = 1 # trailing\n# gap\nb { # key\n  x = 1\n}\n";
    assert_eq!(after(src, &[K("a")]).unwrap(), ["# gap"]);
    assert_eq!(
        before(src, &[K("b"), K("x")]).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        set_after(src, &[K("a")], &[]).unwrap(),
        "a = 1 # trailing\nb { # key\n  x = 1\n}\n"
    );
    assert_eq!(
        set_before(src, &[K("b"), K("x")], &["  # in"]).unwrap(),
        "a = 1 # trailing\n# gap\nb { # key\n  # in\n  x = 1\n}\n"
    );
}

#[test]
fn heredoc_content_is_never_a_gap() {
    let src = "d = <<EOT\n# not a comment\n\nEOT\nb = 1\n";
    assert_eq!(after(src, &[K("d")]).unwrap(), Vec::<String>::new());
    assert_eq!(inside(src, &[K("d")]), None);
    let e = set_inside(src, &[K("d")], &["# x"]).unwrap_err();
    assert_eq!(kind(&e), TriviaErrorKind::NoGap);

    let out = set_after(src, &[K("d")], &["# x"]).unwrap();
    assert_eq!(out, "d = <<EOT\n# not a comment\n\nEOT\n# x\nb = 1\n");
    assert_eq!(
        crate::Value::parse(src).unwrap(),
        crate::Value::parse(&out).unwrap()
    );
}

#[test]
fn a_gap_inside_a_value_is_no_gap() {
    let src = "a = (\n  1 +\n  2\n)\nt = [\n  1,\n  2,\n]\no = {\n  k = 1\n}\nb = 2\n";
    assert_eq!(before(src, &[K("b")]).unwrap(), Vec::<String>::new());
    for p in [
        vec![K("a")],
        vec![K("t")],
        vec![K("o")],
        vec![K("t"), Seg::Index(0)],
        vec![K("o"), K("k")],
    ] {
        assert_eq!(inside(src, &p), None, "{p:?}");
        let e = set_inside(src, &p, &["# c"]).unwrap_err();
        assert_eq!(kind(&e), TriviaErrorKind::NoGap, "{p:?}");
    }
    for p in [vec![K("t"), Seg::Index(1)], vec![K("o"), K("k")]] {
        assert_eq!(before(src, &p), None, "{p:?}");
        let e = set_before(src, &p, &["# c"]).unwrap_err();
        assert_eq!(kind(&e), TriviaErrorKind::NoGap, "{p:?}");
    }
}

#[test]
fn between_attributes_and_around_nested_blocks() {
    let src = "a = 1\nouter {\n  inner {\n    x = 1\n  }\n}\nz = 2\n";
    assert_eq!(
        set_before(src, &[K("outer")], &["", "# about outer"]).unwrap(),
        "a = 1\n\n# about outer\nouter {\n  inner {\n    x = 1\n  }\n}\nz = 2\n"
    );
    assert_eq!(
        set_after(src, &[K("outer"), K("inner")], &["  # after inner"]).unwrap(),
        "a = 1\nouter {\n  inner {\n    x = 1\n  }\n  # after inner\n}\nz = 2\n"
    );
    assert_eq!(
        set_before(src, &[K("outer"), K("inner")], &["  # before inner"]).unwrap(),
        "a = 1\nouter {\n  # before inner\n  inner {\n    x = 1\n  }\n}\nz = 2\n"
    );
    assert_eq!(
        set_after(src, &[K("outer")], &["", "// before z"]).unwrap(),
        "a = 1\nouter {\n  inner {\n    x = 1\n  }\n}\n\n// before z\nz = 2\n"
    );
}

#[test]
fn an_empty_body_has_a_gap_inside() {
    let src = "b {\n}\nc {\n  # nothing\n\n}\nd {}\ne { }\n";
    assert_eq!(inside(src, &[K("b")]).unwrap(), Vec::<String>::new());
    assert_eq!(inside(src, &[K("c")]).unwrap(), ["  # nothing", ""]);

    assert_eq!(inside(src, &[K("d")]), None);
    assert_eq!(inside(src, &[K("e")]), None);
    assert_eq!(
        set_inside(src, &[K("b")], &["  # todo"]).unwrap(),
        "b {\n  # todo\n}\nc {\n  # nothing\n\n}\nd {}\ne { }\n"
    );
    assert_eq!(
        set_inside(src, &[K("c")], &[]).unwrap(),
        "b {\n}\nc {\n}\nd {}\ne { }\n"
    );
    let e = set_inside(src, &[K("d")], &["# x"]).unwrap_err();
    assert_eq!(kind(&e), TriviaErrorKind::NoGap);

    let e = set_inside("b {\n  x = 1\n}\n", &[K("b")], &["# x"]).unwrap_err();
    assert_eq!(kind(&e), TriviaErrorKind::NoGap);

    assert_eq!(before("r { a = 1 }\n", &[K("r"), K("a")]), None);
    assert_eq!(after("r { a = 1 }\n", &[K("r"), K("a")]), None);
}

#[test]
fn a_comment_only_file() {
    let src = "# one\n\n// two\n/* three */\n";
    assert_eq!(
        inside(src, &[]).unwrap(),
        ["# one", "", "// two", "/* three */"]
    );
    assert_eq!(set_inside(src, &[], &["# new"]).unwrap(), "# new\n");
    assert_eq!(set_inside(src, &[], &[]).unwrap(), "");
    assert_eq!(set_inside("", &[], &["# x", ""]).unwrap(), "# x\n\n");

    assert_eq!(inside("# only", &[]).unwrap(), ["# only"]);
    assert_eq!(inside("", &[]).unwrap(), Vec::<String>::new());

    assert_eq!(inside("a = 1\n", &[]), None);
    let e = set_inside("a = 1\n", &[], &["# x"]).unwrap_err();
    assert_eq!(kind(&e), TriviaErrorKind::NoGap);
}

#[test]
fn header_and_footer() {
    let src = "# header\n\na = 1\nb = 2\n\n# footer\n";
    assert_eq!(before(src, &[K("a")]).unwrap(), ["# header", ""]);
    assert_eq!(after(src, &[K("b")]).unwrap(), ["", "# footer"]);
    assert_eq!(
        set_before(src, &[K("a")], &[]).unwrap(),
        "a = 1\nb = 2\n\n# footer\n"
    );
    assert_eq!(
        set_after(src, &[K("b")], &[]).unwrap(),
        "# header\n\na = 1\nb = 2\n"
    );

    assert_eq!(
        set_after("a = 1 # t", &[K("a")], &["# f"]).unwrap(),
        "a = 1 # t\n# f\n"
    );
    assert_eq!(after("a = 1 # t", &[K("a")]).unwrap(), Vec::<String>::new());
    assert_eq!(after("a = 1\n# f", &[K("a")]).unwrap(), ["# f"]);
}

#[test]
fn crlf_documents_stay_crlf() {
    let src = "a = 1\r\n\r\n# c\r\nb = 2\r\n";
    assert_eq!(before(src, &[K("b")]).unwrap(), ["", "# c"]);
    assert_eq!(
        set_before(src, &[K("b")], &["/* x", " y */", ""]).unwrap(),
        "a = 1\r\n/* x\r\n y */\r\n\r\nb = 2\r\n"
    );
    let out = set_after("a = 1\r\n", &[K("a")], &["# f"]).unwrap();
    assert_eq!(out, "a = 1\r\n# f\r\n");

    assert_eq!(
        before("a = 1\r\n/* x\r\n y */\r\nb = 2\r\n", &[K("b")]).unwrap(),
        ["/* x", " y */"]
    );
}

#[test]
fn a_bom_stays_first() {
    let src = "\u{FEFF}# h\na = 1\n";
    assert_eq!(before(src, &[K("a")]).unwrap(), ["# h"]);
    assert_eq!(
        set_before(src, &[K("a")], &["# new", ""]).unwrap(),
        "\u{FEFF}# new\n\na = 1\n"
    );
    assert_eq!(set_before(src, &[K("a")], &[]).unwrap(), "\u{FEFF}a = 1\n");
    assert_eq!(inside("\u{FEFF}# only\n", &[]).unwrap(), ["# only"]);
    assert_eq!(
        set_inside("\u{FEFF}", &[], &["# x"]).unwrap(),
        "\u{FEFF}# x\n"
    );
}

#[test]
fn paths_are_checked_like_every_edit() {
    let e = set_before("a = 1\n", &[K("zz")], &[]).unwrap_err();
    assert!(matches!(e, EditError::NotFound(_)), "{e:?}");
    let e = set_before("a = 1\na = 2\n", &[K("a")], &[]).unwrap_err();
    assert!(matches!(e, EditError::AmbiguousKey(_)), "{e:?}");

    assert_eq!(
        set_before("a = 1\na = 2\n", &[Seg::Index(1)], &["# two"]).unwrap(),
        "a = 1\n# two\na = 2\n"
    );
    assert!(ast::trivia_before(&parse_recover("a = 1\n").0, &[K("zz")]).is_err());

    let e = set_before("a = 1\n", &[], &[]).unwrap_err();
    assert_eq!(kind(&e), TriviaErrorKind::NoGap);
    use crate::Classify;
    assert_eq!(e.class(), crate::ErrorClass::Unrepresentable);
    let e = set_before("a = 1\n", &[K("a")], &["x"]).unwrap_err();
    assert_eq!(e.class(), crate::ErrorClass::InvalidInput);
}

#[test]
fn the_document_has_the_same_operations() {
    let mut d = doc("a = 1\nb = 2\n");
    d.set_trivia_before(&[K("b")], &lines(&["# x"])).unwrap();
    assert_eq!(d.text(), "a = 1\n# x\nb = 2\n");
    assert_eq!(d.trivia_after(&[K("a")]).unwrap().unwrap(), ["# x"]);
    d.set_trivia_after(&[K("b")], &lines(&["# end"])).unwrap();
    assert_eq!(d.trivia_after(&[K("b")]).unwrap().unwrap(), ["# end"]);
    assert!(d.set_trivia_inside(&[], &lines(&["# x"])).is_err());
    assert_eq!(d.text(), "a = 1\n# x\nb = 2\n# end\n");
}

#[test]
fn a_broken_document_keeps_its_errors_and_gets_no_new_one() {
    let src = "a = 1\nb = (\nc = 2\n";
    let before = parse_recover(src).1;
    assert_eq!(before.len(), 1, "fixture should have exactly one error");
    let out = set_before(src, &[K("a")], &["# x"]).unwrap();
    assert_eq!(out, "# x\na = 1\nb = (\nc = 2\n");
    let after = parse_recover(&out).1;
    assert_eq!(after.len(), before.len(), "no new error: {after:?}");
    assert_eq!(after[0].kind, before[0].kind);
    assert_eq!(after[0].message, before[0].message);
    assert_eq!(
        usize::from(after[0].offset),
        usize::from(before[0].offset) + "# x\n".len()
    );
}

fn spec(s: &str) -> String {
    s.split_whitespace()
        .map(|t| match t {
            "b" => "\n".to_string(),
            t if t.starts_with('#') => format!("{t}\n"),
            t => format!("{} = 1\n", t.to_lowercase()),
        })
        .collect()
}

fn removed(before: &str, opts: &RemoveOptions) -> String {
    let mut d = doc(&spec(before));
    d.remove_with(&[K("b")], opts).unwrap();
    d.text().to_string()
}

#[test]
fn the_remove_table_of_the_plan() {
    let d = RemoveOptions::default();
    let cases: &[(&str, RemoveOptions, &str)] = &[
        ("A b B b C", d, "A b C"),
        ("A b b B b b C", d, "A b C"),
        ("A b #B B b C", d, "A b C"),
        ("#h b #B B C", d, "#h b C"),
        (
            "A b b B b b C",
            RemoveOptions {
                blank_before: BlankPolicy::Remove,
                ..d
            },
            "A b C",
        ),
        (
            "A b b B b b C",
            RemoveOptions {
                blank_before: BlankPolicy::Remove,
                blank_after: BlankPolicy::Remove,
                ..d
            },
            "A C",
        ),
        (
            "A b #B B b C",
            RemoveOptions {
                comment: false,
                ..d
            },
            "A b #B b C",
        ),
        ("A b B", d, "A"),
        ("A b B b", d, "A b"),
        ("B b C", d, "C"),
        ("b B b C", d, "b C"),
    ];
    for (src, opts, want) in cases {
        let _ = (src, want);
        let got = removed(src, opts);

        assert_eq!(got, spec(want), "{src} with {opts:?}");
    }
}

#[test]
fn keep_leaves_a_side_alone_and_remove_can_attach() {
    let d = RemoveOptions::default();
    let keep_before = RemoveOptions {
        blank_before: BlankPolicy::Keep,
        ..d
    };
    assert_eq!(removed("A b b B b b C", &keep_before), spec("A b b b C"));
    let keep_after = RemoveOptions {
        blank_after: BlankPolicy::Keep,
        ..d
    };
    assert_eq!(removed("A b b B b b C", &keep_after), spec("A b b b C"));
    assert_eq!(
        removed("A b b B b b C", &RemoveOptions::ITEM_ONLY),
        spec("A b b b b C")
    );

    let both = RemoveOptions {
        blank_before: BlankPolicy::Remove,
        blank_after: BlankPolicy::Remove,
        ..d
    };
    assert_eq!(removed("A b #x b B b C", &d), spec("A b #x b C"));
    assert_eq!(removed("A b #x b B b C", &both), spec("A b #x C"));
}

#[test]
fn remove_works_in_blocks_and_keeps_the_rest() {
    let src = "r {\n  a = 1\n\n  # about b\n  b = 2 # why\n\n  c = 3\n}\n";
    let mut d = doc(src);
    d.remove(&[K("r"), K("b")]).unwrap();
    assert_eq!(d.text(), "r {\n  a = 1\n\n  c = 3\n}\n");

    let mut d = doc("r {\n  a = 1\n\n  b = 2\n}\n");
    d.remove(&[K("r"), K("b")]).unwrap();
    assert_eq!(d.text(), "r {\n  a = 1\n}\n");

    let mut d = doc("r {\n  # c\n  a = 1\n}\n");
    d.remove(&[K("r"), K("a")]).unwrap();
    assert_eq!(d.text(), "r {\n}\n");
}

#[test]
fn remove_crlf_footer_and_no_final_line_break() {
    let mut d = doc("a = 1\r\n\r\n# c\r\nb = 2\r\n\r\nc = 3\r\n");
    d.remove(&[K("b")]).unwrap();
    assert_eq!(d.text(), "a = 1\r\n\r\nc = 3\r\n");
    let mut d = doc("a = 1\nb = 2\n# footer");
    d.remove(&[K("a")]).unwrap();
    assert_eq!(d.text(), "b = 2\n# footer");
    let mut d = doc("a = 1\nb = 2\n\n# footer");
    d.remove(&[K("b")]).unwrap();
    assert_eq!(d.text(), "a = 1\n\n# footer");
}

#[test]
fn a_multi_line_block_comment_above_does_not_attach() {
    let mut d = doc("a = 1\n/* x\n y */\nb = 2\nc = 3\n");
    d.remove(&[K("b")]).unwrap();
    assert_eq!(d.text(), "a = 1\n/* x\n y */\nc = 3\n");
    let mut d = doc("a = 1\n/* x */\nb = 2\nc = 3\n");
    d.remove(&[K("b")]).unwrap();
    assert_eq!(d.text(), "a = 1\nc = 3\n");
}

const POOL: &[&str] = &[
    "",
    "  ",
    "\t",
    "# c",
    "  // c",
    "/* c */",
    "/* open",
    "close */",
    "*/",
    "x = 1",
    "}",
    "{",
    "<<EOT",
    "\"s",
    "a\nb",
    "\r",
    "/* a */ b",
    "# x /* y",
    "\u{FEFF}",
    "${x}",
];

fn random_doc(rng: &mut Rng) -> String {
    let nl = if rng.below(3) == 0 { "\r\n" } else { "\n" };
    let mut out = String::new();
    if rng.below(5) == 0 {
        out.push('\u{FEFF}');
    }
    for i in 0..1 + rng.below(4) {
        for _ in 0..rng.below(3) {
            out.push_str(["", "# gap", "// gap", "/* gap */", "/* two", " lines */"][rng.below(6)]);
            out.push_str(nl);
        }
        match rng.below(4) {
            0 => out.push_str(&format!("a{i} = 1 # t{nl}")),
            1 => out.push_str(&format!("a{i} = <<EOT{nl}# h{nl}EOT{nl}")),
            2 => out.push_str(&format!("e{i} {{{nl}  # in{nl}}}{nl}")),
            _ => out.push_str(&format!(
                "b{i} {{{nl}  x = 1{nl}  y = [{nl}    1,{nl}  ]{nl}}}{nl}"
            )),
        }
    }
    for _ in 0..rng.below(3) {
        out.push_str(["", "# end", "/* e */"][rng.below(3)]);
        out.push_str(nl);
    }
    out
}

fn probes(src: &str) -> Vec<(u8, Vec<String>)> {
    let mut v = Vec::new();
    for i in 0..5 {
        for name in [format!("a{i}"), format!("b{i}"), format!("e{i}")] {
            for slot in 0..2 {
                v.push((slot, vec![name.clone()]));
            }
            v.push((2, vec![name.clone()]));
            v.push((0, vec![name.clone(), "x".into()]));
            v.push((1, vec![name.clone(), "y".into()]));
        }
    }
    v.push((2, vec![]));
    let _ = src;
    v
}

#[test]
fn random_trivia_never_changes_the_value_and_refusals_change_nothing() {
    let mut rng = Rng(0x7121_71A5);
    let (mut accepted, mut refused) = (0, 0);
    for _ in 0..400 {
        let src = random_doc(&mut rng);
        let Ok(want) = crate::Value::parse(&src) else {
            continue;
        };
        for (slot, keys) in probes(&src) {
            let path: Vec<Seg<'_>> = keys.iter().map(|k| K(k)).collect();
            let n = rng.below(4);
            let l: Vec<String> = (0..n)
                .map(|_| POOL[rng.below(POOL.len())].to_string())
                .collect();
            let mut t = parse_recover(&src).0;
            let read = |t: &crate::SyntaxTree| {
                match slot {
                    0 => ast::trivia_before(t, &path),
                    1 => ast::trivia_after(t, &path),
                    _ => ast::trivia_inside(t, &path),
                }
                .ok()
                .flatten()
            };
            let had = read(&t);
            let r = match slot {
                0 => edit::set_trivia_before(&mut t, &path, &l),
                1 => edit::set_trivia_after(&mut t, &path, &l),
                _ => edit::set_trivia_inside(&mut t, &path, &l),
            };
            match r {
                Ok(()) => {
                    accepted += 1;
                    let out = t.emit();
                    let ctx = format!("{src:?} slot {slot} {keys:?} lines {l:?} -> {out:?}");
                    assert!(crate::diagnostics(&t).is_empty(), "{ctx}");
                    assert_eq!(crate::Value::parse(&out).unwrap(), want, "{ctx}");
                    assert_eq!(read(&t).as_ref(), Some(&l), "reads back: {ctx}");

                    let again = t.emit();
                    match slot {
                        0 => edit::set_trivia_before(&mut t, &path, &l).unwrap(),
                        1 => edit::set_trivia_after(&mut t, &path, &l).unwrap(),
                        _ => edit::set_trivia_inside(&mut t, &path, &l).unwrap(),
                    }
                    assert_eq!(t.emit(), again, "{ctx}");
                    if had.is_none() {
                        panic!("accepted where there was no gap: {ctx}");
                    }
                }
                Err(e) => {
                    refused += 1;
                    assert!(
                        !matches!(e, EditError::Internal(_)),
                        "{src:?} {keys:?} {l:?}: {e}"
                    );
                    assert_eq!(t.emit(), src, "refused but changed: {e}");
                }
            }
        }
    }
    assert!(
        accepted > 300 && refused > 1000,
        "{accepted} accepted, {refused} refused"
    );
}

#[test]
fn reading_and_writing_trivia_on_the_corpus_never_panics() {
    for src in crate::tests::common::corpus() {
        let (tree, _) = parse_recover(&src);
        for p in [
            vec![],
            vec![K("a")],
            vec![K("resource")],
            vec![Seg::Index(0)],
        ] {
            let _ = ast::trivia_before(&tree, &p);
            let _ = ast::trivia_after(&tree, &p);
            let _ = ast::trivia_inside(&tree, &p);
            for (i, l) in [vec![], vec!["# x".to_string()]].iter().enumerate() {
                let mut t = tree.clone();
                let _ = edit::set_trivia_before(&mut t, &p, l);
                let _ = edit::set_trivia_after(&mut t, &p, l);
                let _ = edit::set_trivia_inside(&mut t, &p, l);
                let _ = i;
            }
        }
    }
}

#[test]
fn a_read_has_three_outcomes_like_get() {
    let (tree, _) = parse_recover("a = 1\na = 2\nb {\n  x = 1\n}\ne {\n}\n");

    assert!(matches!(
        ast::trivia_before(&tree, &[K("a")]),
        Err(crate::KeyError::Ambiguous(_))
    ));
    assert!(ast::trivia_after(&tree, &[K("a")]).is_err());
    assert!(ast::trivia_inside(&tree, &[K("a")]).is_err());

    assert!(matches!(
        ast::trivia_before(&tree, &[Seg::Document(0)]),
        Err(crate::KeyError::InvalidPath(_))
    ));

    assert_eq!(ast::trivia_inside(&tree, &[K("b")]), Ok(None));

    assert_eq!(ast::trivia_before(&tree, &[K("b")]), Ok(Some(vec![])));

    let d = doc("a = 1\n");
    assert!(d.trivia_before(&[K("zz")]).unwrap_err().is_not_found());
    assert_eq!(d.trivia_after(&[K("a")]), Ok(Some(vec![])));
}

#[test]
fn a_missing_item_is_an_error_with_the_stop_position() {
    let (tree, _) = parse_recover("a = 1\nb {\n  x = 1\n}\n");
    for read in [ast::trivia_before, ast::trivia_after, ast::trivia_inside] {
        let e = read(&tree, &[K("zz")]).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");
        let e = read(&tree, &[K("b"), K("y")]).unwrap_err();
        assert_eq!(e.to_string(), "nothing at $.\"b\".\"y\"");
    }
}

#[test]
fn a_step_through_a_scalar_is_an_error() {
    let (tree, _) = parse_recover("a = 1\n");
    let e = ast::trivia_before(&tree, &[K("a"), K("x")]).unwrap_err();
    assert!(e.is_not_found(), "{e:?}");
}

#[test]
fn an_index_past_the_end_is_an_error() {
    let (tree, _) = parse_recover("a = 1\nt = [1, 2]\n");
    let e = ast::trivia_after(&tree, &[Seg::Index(9)]).unwrap_err();
    assert!(e.is_not_found(), "{e:?}");
    let e = ast::trivia_after(&tree, &[K("t"), Seg::Index(9)]).unwrap_err();
    assert!(e.is_not_found(), "{e:?}");
}

#[test]
fn an_ambiguous_key_is_an_error_but_not_a_missing_item() {
    let (tree, _) = parse_recover("a = 1\na = 2\n");
    let e = ast::trivia_before(&tree, &[K("a")]).unwrap_err();
    assert!(!e.is_not_found());
}

#[test]
fn a_resolved_item_without_a_gap_is_ok_none_and_an_empty_gap_is_some_empty() {
    let (tree, _) = parse_recover("a = 1\nb {\n  x = 1\n}\ne {\n}\n");
    assert_eq!(ast::trivia_before(&tree, &[K("b")]), Ok(Some(vec![])));
    assert_eq!(ast::trivia_inside(&tree, &[K("e")]), Ok(Some(vec![])));

    assert_eq!(ast::trivia_inside(&tree, &[K("b")]), Ok(None));
}
