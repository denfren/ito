use crate::{
    BlankPolicy, Classify, DecodeOptions, DuplicateKeys, EditError, ErrorClass, RemoveOptions, Seg,
    SyntaxTree, TriviaErrorKind, Value, ast, edit, parse,
};
use ito_testkit::Rng;

fn t(s: &str) -> SyntaxTree {
    parse(s).unwrap()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn path<'a>(p: &[&'a str]) -> Vec<Seg<'a>> {
    p.iter()
        .map(|x| match x.parse::<usize>() {
            Ok(i) => Seg::Index(i),
            Err(_) => Seg::from(*x),
        })
        .collect()
}

fn before(src: &str, p: &[&str]) -> Vec<String> {
    ast::trivia_before(&t(src), &path(p)).unwrap().unwrap()
}

fn after(src: &str, p: &[&str]) -> Vec<String> {
    ast::trivia_after(&t(src), &path(p)).unwrap().unwrap()
}

fn inside(src: &str, p: &[&str]) -> Vec<String> {
    ast::trivia_inside(&t(src), &path(p)).unwrap().unwrap()
}

fn kind(e: EditError) -> TriviaErrorKind {
    match e {
        EditError::Trivia(e) => e.kind,
        other => panic!("not a trivia error: {other:?}"),
    }
}

fn set_before(src: &str, p: &[&str], lines: &[&str]) -> String {
    let mut tree = t(src);
    edit::set_trivia_before(&mut tree, &path(p), &s(lines)).unwrap();
    parse(&tree.emit()).unwrap();
    tree.emit()
}

fn set_after(src: &str, p: &[&str], lines: &[&str]) -> String {
    let mut tree = t(src);
    edit::set_trivia_after(&mut tree, &path(p), &s(lines)).unwrap();
    parse(&tree.emit()).unwrap();
    tree.emit()
}

fn set_inside(src: &str, p: &[&str], lines: &[&str]) -> String {
    let mut tree = t(src);
    edit::set_trivia_inside(&mut tree, &path(p), &s(lines)).unwrap();
    parse(&tree.emit()).unwrap();
    tree.emit()
}

fn refused_before(src: &str, p: &[&str], lines: &[&str]) -> TriviaErrorKind {
    let mut tree = t(src);
    let e = edit::set_trivia_before(&mut tree, &path(p), &s(lines)).unwrap_err();
    assert_eq!(tree.emit(), src, "a refused write leaves the tree alone");
    assert_ne!(e.class(), ErrorClass::Internal);
    kind(e)
}

fn rm(src: &str, p: &[&str], o: &RemoveOptions) -> String {
    let mut tree = t(src);
    edit::remove_with(&mut tree, &path(p), o).unwrap();
    parse(&tree.emit()).unwrap();
    tree.emit()
}

fn value(tree: &SyntaxTree) -> Result<Value, crate::ValueError> {
    Value::from_tree_with(
        tree,
        &DecodeOptions::default().with_duplicate_keys(DuplicateKeys::Last),
    )
}

const SHAPES: [&str; 17] = [
    "C", "CB", "C_B", "BC", "B_C", "CBC", "C_B_C", "BCB", "B_CB", "B_C_B", "B_C_CB", "B_C_C_B",
    "CCB", "C_CB", "CC_B", "BC_C", "B_C_C",
];

fn shape(shape: &str) -> (String, usize) {
    let (mut out, mut nb, mut nc) = (String::new(), 0, 0);
    for ch in shape.chars() {
        match ch {
            'B' => {
                nb += 1;
                out += &format!("[b{nb}]\nx = 1\n");
            }
            'C' => {
                nc += 1;
                out += &format!("# c{nc}\n");
            }
            _ => out += "\n",
        }
    }
    (out, nb)
}

fn gaps(tree: &SyntaxTree, nb: usize) -> Vec<(Vec<&'static str>, &'static str)> {
    let mut out = vec![(vec![], "inside")];
    let names = ["b1", "b2", "b3", "b4", "b5"];
    for n in &names[..nb] {
        for p in [vec![*n], vec![*n, "x"]] {
            for side in ["before", "after", "inside"] {
                out.push((p.clone(), side));
            }
        }
    }
    let _ = tree;
    out
}

fn read(
    tree: &SyntaxTree,
    p: &[&str],
    side: &str,
) -> Result<Option<Vec<String>>, crate::ast::KeyError> {
    let p = path(p);
    match side {
        "before" => ast::trivia_before(tree, &p),
        "after" => ast::trivia_after(tree, &p),
        _ => ast::trivia_inside(tree, &p),
    }
}

fn write(tree: &mut SyntaxTree, p: &[&str], side: &str, l: &[String]) -> Result<(), EditError> {
    let p = path(p);
    match side {
        "before" => edit::set_trivia_before(tree, &p, l),
        "after" => edit::set_trivia_after(tree, &p, l),
        _ => edit::set_trivia_inside(tree, &p, l),
    }
}

#[test]
fn identity_on_every_gap_of_the_17_shapes() {
    for sh in SHAPES {
        let (src, nb) = shape(sh);
        let tree = t(&src);
        for (p, side) in gaps(&tree, nb) {
            let Ok(Some(lines)) = read(&tree, &p, side) else {
                continue;
            };
            let mut copy = t(&src);
            write(&mut copy, &p, side, &lines).unwrap_or_else(|e| panic!("{sh} {p:?} {side}: {e}"));
            assert_eq!(copy.emit(), src, "{sh} {p:?} {side}");
        }
    }
}

#[test]
fn every_comment_and_blank_of_the_17_shapes_is_in_a_gap() {
    for sh in SHAPES {
        let (src, nb) = shape(sh);
        let tree = t(&src);

        let mut seen: Vec<String> = Vec::new();
        if nb == 0 {
            seen.extend(inside(&src, &[]));
        } else {
            seen.extend(before(&src, &["b1"]));
            for i in 1..=nb {
                let b = format!("b{i}");

                seen.extend(ast::trivia_after(&tree, &path(&[&b])).unwrap().unwrap());
            }
        }
        let wanted: Vec<String> = src
            .lines()
            .filter(|l| l.is_empty() || l.starts_with('#'))
            .map(String::from)
            .collect();
        assert_eq!(seen, wanted, "{sh}: {src:?}");
    }
}

#[test]
fn after_and_before_name_the_same_gap() {
    for sh in SHAPES {
        let (src, nb) = shape(sh);
        for i in 1..nb {
            let (a, b) = (format!("b{i}"), format!("b{}", i + 1));
            assert_eq!(after(&src, &[&a]), before(&src, &[&b]), "{sh}");

            let w = set_after(&src, &[&a], &["# new", ""]);
            assert_eq!(before(&w, &[&b]), s(&["# new", ""]), "{sh}");
        }
    }
}

#[test]
fn gap_before_table_and_array_of_tables() {
    let src = "a = 1\n\n# about t\n[t]\nx = 1\n\n# about u\n[[u]]\ny = 1\n";
    assert_eq!(before(src, &["t"]), ["", "# about t"]);
    assert_eq!(before(src, &["u", "0"]), ["", "# about u"]);
    assert_eq!(after(src, &["a"]), ["", "# about t"]);
    assert_eq!(
        set_before(src, &["t"], &["# only"]),
        "a = 1\n# only\n[t]\nx = 1\n\n# about u\n[[u]]\ny = 1\n"
    );
    assert_eq!(
        set_before(src, &["u", "0"], &[]),
        "a = 1\n\n# about t\n[t]\nx = 1\n[[u]]\ny = 1\n"
    );

    let mut tree = t(src);
    let e = edit::set_trivia_before(&mut tree, &path(&["u"]), &[]).unwrap_err();
    assert_eq!(kind(e), TriviaErrorKind::NoGap);
}

#[test]
fn gap_after_the_last_table_is_the_footer() {
    let src = "[t]\nx = 1\n\n# the end\n";
    assert_eq!(after(src, &["t"]), ["", "# the end"]);
    assert_eq!(after(src, &["t", "x"]), ["", "# the end"]);
    assert_eq!(set_after(src, &["t"], &["# bye"]), "[t]\nx = 1\n# bye\n");
    assert_eq!(set_after(src, &["t", "x"], &[]), "[t]\nx = 1\n");
}

#[test]
fn comment_between_header_and_first_key_belongs_to_the_key() {
    let src = "[t]\n# about x\nx = 1\n";
    assert_eq!(before(src, &["t", "x"]), ["# about x"]);

    assert_eq!(after(src, &["t"]), Vec::<String>::new());
    assert_eq!(
        set_before(src, &["t", "x"], &["", "# changed"]),
        "[t]\n\n# changed\nx = 1\n"
    );

    let e = "[t]\n# lonely\n\n[u]\n";
    assert_eq!(inside(e, &["t"]), ["# lonely", ""]);
    assert_eq!(after(e, &["t"]), ["# lonely", ""]);
    assert_eq!(before(e, &["u"]), ["# lonely", ""]);
    assert_eq!(set_inside(e, &["t"], &["# x"]), "[t]\n# x\n[u]\n");
}

#[test]
fn array_interior_gaps() {
    let src = "k = [ # open\n  1,\n\n  # two\n  2, # t\n  # tail\n]\n";
    assert_eq!(before(src, &["k", "0"]), Vec::<String>::new());
    assert_eq!(after(src, &["k", "0"]), ["", "  # two"]);
    assert_eq!(before(src, &["k", "1"]), ["", "  # two"]);
    assert_eq!(after(src, &["k", "1"]), ["  # tail"]);
    assert_eq!(
        set_after(src, &["k", "1"], &["  # last", "  # words"]),
        "k = [ # open\n  1,\n\n  # two\n  2, # t\n  # last\n  # words\n]\n"
    );
    assert_eq!(
        set_before(src, &["k", "1"], &[]),
        "k = [ # open\n  1,\n  2, # t\n  # tail\n]\n"
    );

    assert_eq!(
        set_before(src, &["k", "0"], &["  # first"]),
        "k = [ # open\n  # first\n  1,\n\n  # two\n  2, # t\n  # tail\n]\n"
    );

    let e = "k = [\n]\n";
    assert_eq!(set_inside(e, &["k"], &["# none"]), "k = [\n# none\n]\n");

    let one = "k = [1, 2]\n";
    assert_eq!(after(one, &["k", "0"]), Vec::<String>::new());
    assert_eq!(
        refused_before(one, &["k", "1"], &["# c"]),
        TriviaErrorKind::NoGap
    );
    assert_eq!(inside("k = []\n", &["k"]), Vec::<String>::new());
    assert_eq!(
        {
            let mut tree = t("k = []\n");
            kind(edit::set_trivia_inside(&mut tree, &path(&["k"]), &s(&["# c"])).unwrap_err())
        },
        TriviaErrorKind::NoGap
    );
}

#[test]
fn inside_a_container_with_items_is_no_gap() {
    for (src, p) in [
        ("a = 1\n", vec![]),
        ("[t]\nx = 1\n", vec!["t"]),
        ("k = [1]\n", vec!["k"]),
        ("k = {a = 1}\n", vec!["k"]),
        ("k = 1\n", vec!["k"]),
    ] {
        assert_eq!(
            ast::trivia_inside(&t(src), &path(&p)).unwrap(),
            None,
            "{src:?}"
        );

        let e = edit::set_trivia_inside(&mut t(src), &path(&p), &[]).unwrap_err();
        assert_eq!(kind(e), TriviaErrorKind::NoGap, "{src:?}");
    }
}

#[test]
fn inline_table_interior() {
    let one = "k = { a = 1, b = 2 }\n";
    assert_eq!(before(one, &["k", "b"]), Vec::<String>::new());
    assert_eq!(
        refused_before(one, &["k", "b"], &["# c"]),
        TriviaErrorKind::NoGap
    );
    assert_eq!(
        refused_before(one, &["k", "b"], &[""]),
        TriviaErrorKind::NoGap
    );
    let mut tree = t("k = {}\n");
    let e = edit::set_trivia_inside(&mut tree, &path(&["k"]), &s(&["# c"])).unwrap_err();
    assert_eq!(kind(e), TriviaErrorKind::NoGap);

    let multi = "k = {\n  a = 1,\n  # about b\n  b = 2,\n}\n";
    assert_eq!(before(multi, &["k", "b"]), ["  # about b"]);
    assert_eq!(
        set_before(multi, &["k", "b"], &[]),
        "k = {\n  a = 1,\n  b = 2,\n}\n"
    );
    assert_eq!(
        set_after(multi, &["k", "b"], &["  # end"]),
        "k = {\n  a = 1,\n  # about b\n  b = 2,\n  # end\n}\n"
    );
}

#[test]
fn multi_line_string_content_is_never_a_gap() {
    let src = "a = \"\"\"\nx\n\n# not a comment\n\"\"\"\nb = 1\n";
    assert_eq!(after(src, &["a"]), Vec::<String>::new());
    assert_eq!(before(src, &["b"]), Vec::<String>::new());
    assert_eq!(ast::trivia_inside(&t(src), &path(&["a"])).unwrap(), None);
    let w = set_before(src, &["b"], &["# c"]);
    assert_eq!(w, "a = \"\"\"\nx\n\n# not a comment\n\"\"\"\n# c\nb = 1\n");
    assert_eq!(
        value(&t(&w)).unwrap().get("a").and_then(Value::as_str),
        Some("x\n\n# not a comment\n")
    );

    let arr = "k = [\n  '''\n# s\n''',\n  2,\n]\n";
    assert_eq!(before(arr, &["k", "1"]), Vec::<String>::new());
}

#[test]
fn dotted_keys() {
    let src = "a.b = 1\n# about c\na.c = 2\n";
    assert_eq!(before(src, &["a", "c"]), ["# about c"]);
    assert_eq!(after(src, &["a", "b"]), ["# about c"]);

    assert_eq!(ast::trivia_before(&t(src), &path(&["a"])).unwrap(), None);
    let e = edit::set_trivia_before(&mut t(src), &path(&["a"]), &[]).unwrap_err();
    assert_eq!(kind(e), TriviaErrorKind::NoGap);

    let e = ast::trivia_before(&t(src), &path(&["zzz"])).unwrap_err();
    assert!(e.is_not_found());
    let e = edit::set_trivia_before(&mut t(src), &path(&["zzz"]), &[]).unwrap_err();
    assert!(matches!(e, EditError::NotFound(_)));
}

#[test]
fn comment_only_and_empty_files() {
    assert_eq!(inside("", &[]), Vec::<String>::new());
    assert_eq!(inside("# only\n\n# two\n", &[]), ["# only", "", "# two"]);
    assert_eq!(set_inside("", &[], &["# a", "", "# b"]), "# a\n\n# b\n");
    assert_eq!(set_inside("# only\n", &[], &[]), "");
    assert_eq!(set_inside("# only\n", &[], &["# new"]), "# new\n");

    assert_eq!(inside("# only", &[]), ["# only"]);
    assert_eq!(set_inside("# only", &[], &["# a", "# b"]), "# a\n# b");

    assert_eq!(ast::trivia_before(&t("# c\n"), &[]).unwrap(), None);
    let e = edit::set_trivia_before(&mut t("# c\n"), &[], &[]).unwrap_err();
    assert_eq!(kind(e), TriviaErrorKind::NoGap);
}

#[test]
fn header_and_footer_of_a_document() {
    let src = "# top\n\na = 1\nb = 2\n\n# bottom\n";
    assert_eq!(before(src, &["a"]), ["# top", ""]);
    assert_eq!(after(src, &["b"]), ["", "# bottom"]);
    assert_eq!(
        set_before(src, &["a"], &["# new top"]),
        "# new top\na = 1\nb = 2\n\n# bottom\n"
    );

    assert_eq!(set_after("a = 1", &["a"], &["# end"]), "a = 1\n# end\n");
    assert_eq!(after("a = 1\n# end", &["a"]), ["# end"]);
    assert_eq!(
        set_after("a = 1\n# end", &["a"], &["# x", "# y"]),
        "a = 1\n# x\n# y"
    );
    assert_eq!(set_after("a = 1\n# end", &["a"], &[]), "a = 1\n");
}

#[test]
fn crlf_documents_get_crlf() {
    let src = "a = 1\r\n\r\n# c\r\nb = 2\r\n";
    assert_eq!(before(src, &["b"]), ["", "# c"]);
    assert_eq!(
        set_before(src, &["b"], &["# x", "", "# y"]),
        "a = 1\r\n# x\r\n\r\n# y\r\nb = 2\r\n"
    );
    assert_eq!(set_before(src, &["b"], &["", "# c"]), src);
    assert_eq!(set_inside("", &[], &["# a"]), "# a\n");
}

#[test]
fn byte_order_mark_is_not_trivia() {
    let src = "\u{feff}# top\na = 1\n";
    assert_eq!(before(src, &["a"]), ["# top"]);
    assert_eq!(
        set_before(src, &["a"], &["# new"]),
        "\u{feff}# new\na = 1\n"
    );
    assert_eq!(set_before(src, &["a"], &[]), "\u{feff}a = 1\n");
    assert_eq!(inside("\u{feff}", &[]), Vec::<String>::new());
    assert_eq!(set_inside("\u{feff}", &[], &["# c"]), "\u{feff}# c\n");
}

#[test]
fn lines_are_verbatim_cosmetic_indent_included() {
    let src = "a = 1\n  # indented\n\t\n\nb = 2\n";
    assert_eq!(before(src, &["b"]), ["  # indented", "\t", ""]);
    assert_eq!(
        set_before(src, &["b"], &["#no-indent", "   "]),
        "a = 1\n#no-indent\n   \nb = 2\n"
    );

    let ind = "[t]\n  x = 1\n  # c\n  y = 2\n";
    assert_eq!(before(ind, &["t", "y"]), ["  # c"]);
}

#[test]
fn refusals_leave_the_text_alone() {
    let src = "a = 1\nb = 2\n";
    let bad = |lines: &[&str]| refused_before(src, &["b"], lines);
    assert_eq!(
        bad(&["c = 3"]),
        TriviaErrorKind::NotTrivia {
            line: 1,
            col: 1,
            found: "c = 3".into()
        }
    );
    assert_eq!(
        bad(&["# ok", "  [t]"]),
        TriviaErrorKind::NotTrivia {
            line: 2,
            col: 3,
            found: "[t]".into()
        }
    );

    assert_eq!(
        bad(&["c = 123456789012345678901234567890"]),
        TriviaErrorKind::NotTrivia {
            line: 1,
            col: 1,
            found: "c = 123456789012…".into()
        }
    );
    assert_eq!(bad(&["# a\nb = 1"]), TriviaErrorKind::LineBreak);
    assert_eq!(bad(&["# a\r"]), TriviaErrorKind::LineBreak);
    assert!(matches!(
        bad(&["# ctrl \u{1} here"]),
        TriviaErrorKind::NotTrivia {
            line: 1,
            col: 8,
            ..
        }
    ));
    assert!(matches!(
        bad(&["\u{a0}"]),
        TriviaErrorKind::NotTrivia {
            line: 1,
            col: 1,
            ..
        }
    ));

    set_before(src, &["b"], &["# a\tb", "\t"]);

    let mut tree = t(src);
    let e = edit::set_trivia_before(&mut tree, &path(&["b"]), &s(&["x"])).unwrap_err();
    assert_eq!(e.class(), ErrorClass::InvalidInput);
    assert!(e.to_string().starts_with("cannot set trivia:"), "{e}");
}

#[test]
fn stale_paths_and_bad_paths() {
    let mut tree = t("a = 1\n");
    let e = edit::set_trivia_before(&mut tree, &path(&["nope"]), &[]).unwrap_err();
    assert!(matches!(e, EditError::NotFound(_)));
    let e = ast::trivia_after(&tree, &[Seg::Document(0)]).unwrap_err();
    assert!(matches!(e, crate::ast::KeyError::InvalidPath(_)));
}

#[test]
fn a_comma_on_its_own_line_is_not_a_gap() {
    let src = "k = [\n  1\n  ,\n  2\n]\n";
    assert_eq!(
        ast::trivia_after(&t(src), &path(&["k", "0"])).unwrap(),
        None
    );
    let e = edit::set_trivia_after(&mut t(src), &path(&["k", "0"]), &[]).unwrap_err();
    assert_eq!(kind(e), TriviaErrorKind::NoGap);
}

const D: RemoveOptions = RemoveOptions {
    comment: true,
    blank_before: BlankPolicy::Collapse,
    blank_after: BlankPolicy::Collapse,
};

fn opts(comment: bool, before: BlankPolicy, after: BlankPolicy) -> RemoveOptions {
    RemoveOptions {
        comment,
        blank_before: before,
        blank_after: after,
    }
}

#[test]
fn removal_table_of_the_plan() {
    use BlankPolicy::*;

    let rm_b = |src: &str, o: &RemoveOptions| rm(src, &["b"], o);
    assert_eq!(rm_b("a = 1\n\nb = 2\n\nc = 3\n", &D), "a = 1\n\nc = 3\n");
    assert_eq!(
        rm_b("a = 1\n\n\nb = 2\n\n\nc = 3\n", &D),
        "a = 1\n\nc = 3\n"
    );
    assert_eq!(
        rm_b("a = 1\n\n# b\nb = 2\n\nc = 3\n", &D),
        "a = 1\n\nc = 3\n"
    );

    assert_eq!(rm_b("# h\n\n# b\nb = 2\nc = 3\n", &D), "# h\n\nc = 3\n");
    assert_eq!(
        rm_b(
            "a = 1\n\n\nb = 2\n\n\nc = 3\n",
            &opts(true, Remove, Collapse)
        ),
        "a = 1\n\nc = 3\n"
    );
    assert_eq!(
        rm_b("a = 1\n\n\nb = 2\n\n\nc = 3\n", &opts(true, Remove, Remove)),
        "a = 1\nc = 3\n"
    );
    assert_eq!(
        rm_b(
            "a = 1\n\n# b\nb = 2\n\nc = 3\n",
            &opts(false, Collapse, Collapse)
        ),
        "a = 1\n\n# b\n\nc = 3\n"
    );

    assert_eq!(
        rm_b("a = 1\n\n\nb = 2\n\n\nc = 3\n", &opts(true, Keep, Collapse)),
        "a = 1\n\n\n\nc = 3\n"
    );
    assert_eq!(
        rm_b("a = 1\n\n# b\nb = 2\n\nc = 3\n", &RemoveOptions::ITEM_ONLY),
        "a = 1\n\n# b\n\nc = 3\n"
    );

    assert_eq!(rm("a = 1\n\nb = 2\n", &["b"], &D), "a = 1\n");

    assert_eq!(rm("a = 1\n\nb = 2\n\n", &["b"], &D), "a = 1\n\n");

    assert_eq!(rm("b = 2\n\nc = 3\n", &["b"], &D), "c = 3\n");
    assert_eq!(rm("\nb = 2\n\nc = 3\n", &["b"], &D), "\nc = 3\n");
}

#[test]
fn removal_of_sections() {
    let src = "a = 1\n\n# the t\n[t]\nx = 1\n\n[u]\ny = 1\n\n[v]\nz = 1\n";
    assert_eq!(rm(src, &["t"], &D), "a = 1\n\n[u]\ny = 1\n\n[v]\nz = 1\n");
    assert_eq!(
        rm(src, &["v"], &D),
        "a = 1\n\n# the t\n[t]\nx = 1\n\n[u]\ny = 1\n"
    );
    assert_eq!(
        rm(
            src,
            &["t"],
            &opts(false, BlankPolicy::Collapse, BlankPolicy::Collapse)
        ),
        "a = 1\n\n# the t\n\n[u]\ny = 1\n\n[v]\nz = 1\n"
    );

    assert_eq!(rm("[t]\nx = 1\n\ny = 2\n", &["t", "x"], &D), "[t]\ny = 2\n");

    assert_eq!(
        rm("[t]\nx = 1\ny = 2\n\n[u]\n", &["t", "y"], &D),
        "[t]\nx = 1\n\n[u]\n"
    );

    assert_eq!(
        rm("a = 1\n\n[[u]]\nx = 1\n\n[[u]]\nx = 2\n", &["u"], &D),
        "a = 1\n"
    );
    assert_eq!(
        rm("[[u]]\nx = 1\n\n[[u]]\nx = 2\n", &["u", "0"], &D),
        "[[u]]\nx = 2\n"
    );
}

#[test]
fn removal_in_arrays() {
    let src = "k = [\n  1,\n\n  # two\n  2,\n\n  3,\n]\n";
    assert_eq!(rm(src, &["k", "1"], &D), "k = [\n  1,\n\n  3,\n]\n");
    assert_eq!(
        rm(src, &["k", "1"], &RemoveOptions::ITEM_ONLY),
        "k = [\n  1,\n\n  # two\n\n  3,\n]\n"
    );
    assert_eq!(
        rm(src, &["k", "0"], &D),
        "k = [
  # two
  2,

  3,
]
"
    );

    assert_eq!(rm("k = [1, 2, 3]\n", &["k", "1"], &D), "k = [1, 3]\n");
}

#[test]
fn default_remove_takes_the_comment_and_collapses() {
    let mut tree = t("a = 1\n\n# b\nb = 2 # tail\n\n\nc = 3\n");
    edit::remove(&mut tree, &path(&["b"])).unwrap();
    assert_eq!(tree.emit(), "a = 1\n\nc = 3\n");
}

const LINES: &[&str] = &[
    "",
    "  ",
    "\t",
    "# c",
    "#",
    "  # indented",
    "# a = 1",
    "# \"quoted\" '''",
    "# \\",
    "a = 1",
    "[t]",
    "\"s\"",
    "'''",
    "# ctrl \u{7}",
    "x\ny",
    "# a\r",
    "\u{a0}",
    "]",
    ",",
    "}",
];

fn all_paths(v: &Value, at: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    out.push(at.clone());
    match v {
        Value::Table(t) => {
            for (k, v) in t.iter() {
                at.push(k.to_string());
                all_paths(v, at, out);
                at.pop();
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                at.push(i.to_string());
                all_paths(v, at, out);
                at.pop();
            }
        }
        _ => {}
    }
}

const DOCS: &[&str] = &[
    "",
    "# only\n",
    "a = 1\nb = 2\n",
    "# top\n\na = 1 # t\n\n# b\nb = [1, 2]\n\n# end\n",
    "[t]\nx = 1\n\n# u\n[u]\ny = [\n  1, # one\n\n  # two\n  2,\n]\n\n[[v]]\nz = 1\n\n[[v]]\nz = 2\n",
    "a.b = 1\n# c\na.c = 2\n[t]\n# first\nk = { m = 1, n = 2 }\n",
    "s = \"\"\"\nx\n# no\n\n\"\"\"\nt = '''\n[t]\n'''\n[e]\n[f]\n",
    "k = {\n  a = 1,\n  # b\n  b = [\n    1,\n    # c\n  ],\n}\n",
    "\u{feff}# bom\r\na = 1\r\n\r\n[t]\r\nb = 2",
    "a = 1\nb = 2",
];

#[test]
fn sweep_accepted_trivia_never_changes_the_value_and_refusals_change_nothing() {
    let iters: usize = std::env::var("TOMLITO_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let mut rng = Rng(0x0072_171A);
    let (mut accepted, mut refused) = (0, 0);
    for src in DOCS {
        let base = t(src);
        let want = value(&base).unwrap();
        let mut paths = Vec::new();
        all_paths(&want, &mut Vec::new(), &mut paths);
        for p in &paths {
            let segs: Vec<Seg<'_>> = p
                .iter()
                .map(|x| match x.parse::<usize>() {
                    Ok(i) => Seg::Index(i),
                    Err(_) => Seg::from(x),
                })
                .collect();
            for side in ["before", "after", "inside"] {
                for _ in 0..iters {
                    let n = rng.below(4);
                    let lines: Vec<String> = (0..n)
                        .map(|_| LINES[rng.below(LINES.len())].to_string())
                        .collect();
                    let mut tree = t(src);
                    let res = match side {
                        "before" => edit::set_trivia_before(&mut tree, &segs, &lines),
                        "after" => edit::set_trivia_after(&mut tree, &segs, &lines),
                        _ => edit::set_trivia_inside(&mut tree, &segs, &lines),
                    };
                    match res {
                        Ok(()) => {
                            accepted += 1;
                            let text = tree.emit();
                            let re = parse(&text).unwrap_or_else(|e| {
                                panic!("{src:?} {p:?} {side} {lines:?}: {e}\n{text:?}")
                            });
                            assert_eq!(value(&re).unwrap(), want, "{src:?} {p:?} {side} {lines:?}");

                            let back =
                                read(&re, &p.iter().map(String::as_str).collect::<Vec<_>>(), side)
                                    .unwrap()
                                    .unwrap();
                            assert_eq!(back, lines, "{src:?} {p:?} {side}");
                        }
                        Err(_) => {
                            refused += 1;
                            assert_eq!(tree.emit(), *src, "{p:?} {side} {lines:?}");
                        }
                    }
                }
            }
        }
    }
    assert!(accepted > 100 && refused > 100, "{accepted} {refused}");
}

#[test]
fn sweep_removal_keeps_the_rest_valid() {
    let mut rng = Rng(0x000F_EED5);
    let policies = [
        BlankPolicy::Keep,
        BlankPolicy::Collapse,
        BlankPolicy::Remove,
    ];
    for src in DOCS {
        let want = value(&t(src)).unwrap();
        let mut paths = Vec::new();
        all_paths(&want, &mut Vec::new(), &mut paths);
        for p in paths.iter().filter(|p| !p.is_empty()) {
            let segs: Vec<Seg<'_>> = p
                .iter()
                .map(|x| match x.parse::<usize>() {
                    Ok(i) => Seg::Index(i),
                    Err(_) => Seg::from(x),
                })
                .collect();
            for _ in 0..6 {
                let o = RemoveOptions {
                    comment: rng.below(2) == 0,
                    blank_before: policies[rng.below(3)],
                    blank_after: policies[rng.below(3)],
                };
                let mut tree = t(src);
                if edit::remove_with(&mut tree, &segs, &o).is_ok() {
                    let re = parse(&tree.emit()).unwrap();
                    let mut expected = want.clone();
                    remove_path(&mut expected, p);
                    assert_eq!(value(&re).unwrap(), expected, "{src:?} {p:?} {o:?}");
                }
            }
        }
    }
}

fn remove_path(v: &mut Value, p: &[String]) {
    let (last, parent) = p.split_last().unwrap();
    let mut cur = v;
    for k in parent {
        cur = match k.parse::<usize>() {
            Ok(i) if matches!(cur, Value::Array(_)) => cur.get_index_mut(i).unwrap(),
            _ => cur.get_mut(k).unwrap(),
        };
    }
    match cur {
        Value::Table(t) => {
            t.remove(last);
        }
        Value::Array(a) => {
            a.remove(last.parse().unwrap());
        }
        _ => unreachable!(),
    }
}

#[test]
fn a_read_has_three_outcomes_like_get() {
    let tree = t("a = 1\n[t]\nx = 1\nx = 2\n[e]\n");

    assert!(matches!(
        ast::trivia_before(&tree, &path(&["t", "x"])),
        Err(crate::ast::KeyError::Ambiguous(_))
    ));
    assert!(ast::trivia_after(&tree, &path(&["t", "x"])).is_err());
    assert!(matches!(
        ast::trivia_before(&tree, &[Seg::Document(0)]),
        Err(crate::ast::KeyError::InvalidPath(_))
    ));

    assert_eq!(ast::trivia_inside(&tree, &path(&["t"])).unwrap(), None);

    assert_eq!(
        ast::trivia_before(&tree, &path(&["a"])).unwrap(),
        Some(vec![])
    );
    assert_eq!(
        ast::trivia_inside(&tree, &path(&["e"])).unwrap(),
        Some(vec![])
    );
}

#[test]
fn a_missing_item_is_an_error_with_the_stop_position() {
    let tree = t("a = 1\n[t]\nx = 1\n");
    for read in [ast::trivia_before, ast::trivia_after, ast::trivia_inside] {
        let e = read(&tree, &path(&["zz"])).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");
        let e = read(&tree, &path(&["t", "y"])).unwrap_err();
        assert_eq!(e.to_string(), "nothing at $.\"t\".\"y\"");
    }
}

#[test]
fn a_step_through_a_scalar_is_an_error() {
    let tree = t("a = 1\n");
    let e = ast::trivia_before(&tree, &path(&["a", "x"])).unwrap_err();
    assert!(e.is_not_found());
    assert!(matches!(e, crate::ast::KeyError::WrongKind(_)));
}

#[test]
fn an_index_past_the_end_is_an_error() {
    let tree = t("a = [1, 2]\n[[o]]\n");
    let e = ast::trivia_after(&tree, &path(&["a", "5"])).unwrap_err();
    assert!(e.is_not_found());
    let e = ast::trivia_after(&tree, &path(&["o", "3"])).unwrap_err();
    assert!(e.is_not_found());
}

#[test]
fn an_ambiguous_key_is_an_error_but_not_a_missing_item() {
    let tree = t("[t]\nx = 1\nx = 2\n");
    let e = ast::trivia_before(&tree, &path(&["t", "x"])).unwrap_err();
    assert!(!e.is_not_found());
    assert!(matches!(e, crate::ast::KeyError::Ambiguous(_)));
}

#[test]
fn a_resolved_item_without_a_gap_is_ok_none_and_an_empty_gap_is_some_empty() {
    let tree = t("a = 1\n[t]\nx = 1\n[e]\n");
    assert_eq!(
        ast::trivia_before(&tree, &path(&["a"])).unwrap(),
        Some(vec![])
    );
    assert_eq!(
        ast::trivia_inside(&tree, &path(&["e"])).unwrap(),
        Some(vec![])
    );
    assert_eq!(ast::trivia_inside(&tree, &path(&["t"])).unwrap(), None);
    assert_eq!(ast::trivia_inside(&tree, &path(&["a"])).unwrap(), None);
}
