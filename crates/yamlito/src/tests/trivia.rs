use crate::edit::{self, EditError};
use crate::{BlankPolicy, RemoveOptions, Seg, SyntaxTree, TriviaErrorKind, ast};

fn tree(src: &str) -> SyntaxTree {
    crate::parse(src).unwrap()
}

fn k(key: &str) -> Seg<'_> {
    Seg::key(key)
}

fn l(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|s| s.to_string()).collect()
}

fn before(src: &str, path: &[Seg<'_>]) -> Vec<String> {
    ast::trivia_before(&tree(src), path).unwrap().unwrap()
}

fn after(src: &str, path: &[Seg<'_>]) -> Vec<String> {
    ast::trivia_after(&tree(src), path).unwrap().unwrap()
}

fn inside(src: &str, path: &[Seg<'_>]) -> Vec<String> {
    ast::trivia_inside(&tree(src), path).unwrap().unwrap()
}

#[derive(Clone, Copy, Debug)]
enum Slot {
    Before,
    After,
    Inside,
}

fn write(
    t: &mut SyntaxTree,
    slot: Slot,
    path: &[Seg<'_>],
    lines: &[&str],
) -> Result<(), EditError> {
    let lines = l(lines);
    match slot {
        Slot::Before => edit::set_trivia_before(t, path, &lines),
        Slot::After => edit::set_trivia_after(t, path, &lines),
        Slot::Inside => edit::set_trivia_inside(t, path, &lines),
    }
}

fn set(src: &str, slot: Slot, path: &[Seg<'_>], lines: &[&str]) -> Result<String, EditError> {
    let mut t = tree(src);
    write(&mut t, slot, path, lines)?;

    let out = t.emit();
    assert_eq!(
        crate::debug::cst_string(&t),
        crate::debug::cst_string(&tree(&out)),
        "{src:?} -> {out:?}"
    );
    Ok(out)
}

fn ok(src: &str, slot: Slot, path: &[Seg<'_>], lines: &[&str]) -> String {
    set(src, slot, path, lines).unwrap_or_else(|e| panic!("{src:?} {slot:?} {lines:?}: {e}"))
}

fn refused(src: &str, slot: Slot, path: &[Seg<'_>], lines: &[&str]) -> TriviaErrorKind {
    let mut t = tree(src);
    let err = write(&mut t, slot, path, lines).unwrap_err();
    assert_eq!(t.emit(), src, "a refused write leaves the tree alone");
    match err {
        EditError::Trivia(e) => e.kind,
        other => panic!("{src:?} {lines:?}: not a trivia error: {other}"),
    }
}

fn changes_value(kind: TriviaErrorKind) -> String {
    match kind {
        TriviaErrorKind::ChangesValue { detail } => detail,
        other => panic!("expected ChangesValue, got {other:?}"),
    }
}

#[test]
fn a_gap_is_the_whole_lines_between_two_items() {
    let src = "# top\na: 1 # t\n\n# b\nb: 2\n\n# end\n";
    assert_eq!(before(src, &[k("a")]), ["# top"]);
    assert_eq!(after(src, &[k("a")]), ["", "# b"]);
    assert_eq!(before(src, &[k("b")]), ["", "# b"]);
    assert_eq!(after(src, &[k("b")]), ["", "# end"]);
}

#[test]
fn after_and_before_name_the_same_gap() {
    let src = "a: 1\n\n  \n# c\nb: 2\n";
    assert_eq!(after(src, &[k("a")]), before(src, &[k("b")]));

    let out = ok(src, Slot::After, &[k("a")], &["# new"]);
    assert_eq!(out, "a: 1\n# new\nb: 2\n");
    assert_eq!(before(&out, &[k("b")]), ["# new"]);

    let src = "a:\n  x: 1\n  # c\nb: 2\n";
    assert_eq!(after(src, &[k("a"), k("x")]), ["# c"]);
    assert_eq!(after(src, &[k("a")]), ["  # c"]);
    assert_eq!(before(src, &[k("b")]), ["  # c"]);
}

#[test]
fn same_line_comments_are_not_trivia() {
    let src = "a: 1 # trailing\nb: # key comment\n  2\n";
    assert_eq!(after(src, &[k("a")]), Vec::<String>::new());
    assert_eq!(before(src, &[k("b")]), Vec::<String>::new());
    assert_eq!(inside(src, &[k("b")]), Vec::<String>::new());
}

#[test]
fn the_mandatory_indent_is_not_part_of_a_line() {
    let src = "a:\n  x: 1\n  # c\n    # deeper\n  y: 2\n";
    assert_eq!(before(src, &[k("a"), k("y")]), ["# c", "  # deeper"]);
    assert_eq!(
        ok(
            src,
            Slot::Before,
            &[k("a"), k("y")],
            &["", "# c", "  # deeper"]
        ),
        "a:\n  x: 1\n\n  # c\n    # deeper\n  y: 2\n"
    );

    let src = "- a: 1\n  # in\n  b: 2\n";
    assert_eq!(before(src, &[Seg::Index(0), k("b")]), ["# in"]);
}

#[test]
fn a_less_indented_comment_is_kept_as_it_is() {
    let src = "a:\n  x: 1\n# shallow\n  y: 2\n";
    assert_eq!(before(src, &[k("a"), k("y")]), ["# shallow"]);

    assert_eq!(
        ok(src, Slot::Before, &[k("a"), k("y")], &["# shallow"]),
        src
    );
}

#[test]
fn gap_between_a_key_and_its_first_nested_child() {
    let src = "a:\n  # about x\n  x: 1\n";
    assert_eq!(inside(src, &[k("a")]), ["# about x"]);
    assert_eq!(before(src, &[k("a"), k("x")]), ["# about x"]);
    assert_eq!(
        ok(src, Slot::Inside, &[k("a")], &["", "# new"]),
        "a:\n\n  # new\n  x: 1\n"
    );

    assert_eq!(
        ast::trivia_inside(&tree("a: 1\n"), &[k("a")]).unwrap(),
        None
    );
}

#[test]
fn gap_before_sequence_items() {
    let src = "- a\n# c\n- b\n\n- c\n";
    assert_eq!(before(src, &[Seg::Index(1)]), ["# c"]);
    assert_eq!(before(src, &[Seg::Index(2)]), [""]);
    assert_eq!(
        ok(src, Slot::Before, &[Seg::Index(1)], &["# d", "# e"]),
        "- a\n# d\n# e\n- b\n\n- c\n"
    );

    let src = "k:\n  - a\n  - b\n";
    assert_eq!(
        ok(src, Slot::Before, &[k("k"), Seg::Index(1)], &["# c"]),
        "k:\n  - a\n  # c\n  - b\n"
    );
}

#[test]
fn gap_around_document_markers() {
    let src = "---\n# c\na: 1\n";
    assert_eq!(before(src, &[k("a")]), ["# c"]);
    assert_eq!(inside(src, &[]), ["# c"]);
    assert_eq!(
        ok(src, Slot::Inside, &[], &["# d", ""]),
        "---\n# d\n\na: 1\n"
    );

    let src = "a: 1\n# x\n...\n# y\n---\nb: 2\n";
    assert_eq!(after(src, &[]), ["# y"]);
    assert_eq!(before(src, &[Seg::Document(1)]), ["# y"]);
    assert_eq!(before(src, &[]), Vec::<String>::new());
    let src = "a: 1\n# x\n---\nb: 2\n";
    assert_eq!(after(src, &[Seg::Document(0)]), ["# x"]);
    assert_eq!(
        ok(src, Slot::Before, &[Seg::Document(1)], &["# one", "# two"]),
        "a: 1\n# one\n# two\n---\nb: 2\n"
    );

    let src = "a: 1\n...\n# x\nb: 2\n";
    assert_eq!(before(src, &[Seg::Document(1), k("b")]), ["# x"]);
    assert_eq!(before(src, &[Seg::Document(1)]), ["# x"]);
}

#[test]
fn multi_document_gaps_are_addressed_by_document() {
    let src = "# c0\na: 1\n# end0\n---\n# top1\nb: 2\n# end1\n...\n# after\n";
    assert_eq!(before(src, &[]), ["# c0"]);
    assert_eq!(after(src, &[]), ["# end0"]);
    assert_eq!(before(src, &[Seg::Document(1)]), ["# end0"]);
    assert_eq!(inside(src, &[Seg::Document(1)]), ["# top1"]);
    assert_eq!(before(src, &[Seg::Document(1), k("b")]), ["# top1"]);
    assert_eq!(after(src, &[Seg::Document(1), k("b")]), ["# end1"]);
    assert_eq!(after(src, &[Seg::Document(1)]), ["# after"]);
    let out = ok(src, Slot::After, &[Seg::Document(1)], &[]);
    assert_eq!(out, "# c0\na: 1\n# end0\n---\n# top1\nb: 2\n# end1\n...\n");

    assert!(
        ast::trivia_before(&tree(src), &[Seg::Document(2)])
            .unwrap_err()
            .is_not_found()
    );
}

#[test]
fn anchor_and_tag_line_gap() {
    let src = "k: &a\n  # c\n  v\n";
    assert_eq!(inside(src, &[k("k")]), ["# c"]);
    assert_eq!(
        ok(src, Slot::Inside, &[k("k")], &["", "# d"]),
        "k: &a\n\n  # d\n  v\n"
    );
    let src = "k: !!str &a\n  # c\n  v\n- x\n";
    let (t, errors) = crate::parse_recover(src);
    assert!(
        !errors.is_empty(),
        "the sequence item after the mapping is an error"
    );
    assert_eq!(t.emit(), src, "recovery stays lossless");
    let src = "- !!str &a\n  # c\n  v\n";
    assert_eq!(inside(src, &[Seg::Index(0)]), ["# c"]);
}

#[test]
fn flow_collections_behave_like_json() {
    let src = "k: [ # c\n # d\n 1,\n\n # e\n 2 ] # t\n";
    let one = [k("k"), Seg::Index(0)];
    let two = [k("k"), Seg::Index(1)];

    assert_eq!(before(src, &one), [" # d"]);
    assert_eq!(after(src, &one), ["", " # e"]);
    assert_eq!(before(src, &two), ["", " # e"]);
    assert_eq!(after(src, &two), Vec::<String>::new());

    assert_eq!(
        ok(src, Slot::Before, &two, &["# new"]),
        "k: [ # c\n # d\n 1,\n# new\n 2 ] # t\n"
    );

    let src = "k: [1, 2]\n";
    assert_eq!(before(src, &two), Vec::<String>::new());
    assert!(matches!(
        refused(src, Slot::Before, &two, &["# c"]),
        TriviaErrorKind::NoGap
    ));
    assert_eq!(ok(src, Slot::Before, &two, &[]), src);

    let src = "k: {\n  # nothing\n}\n";
    assert_eq!(inside(src, &[k("k")]), ["  # nothing"]);
    assert_eq!(
        ok(src, Slot::Inside, &[k("k")], &["# x", "# y"]),
        "k: {\n# x\n# y\n}\n"
    );
    assert!(matches!(
        refused("k: {}\n", Slot::Inside, &[k("k")], &["# x"]),
        TriviaErrorKind::NoGap
    ));
    assert_eq!(ok("k: {}\n", Slot::Inside, &[k("k")], &[]), "k: {}\n");
}

#[test]
fn tab_indented_comment_line() {
    let src = "a:\n  b: 1\n\t# t\n  c: 2\n";
    assert_eq!(before(src, &[k("a"), k("c")]), ["\t# t"]);
    assert_eq!(ok(src, Slot::Before, &[k("a"), k("c")], &["\t# t"]), src);
    assert_eq!(
        ok(src, Slot::Before, &[k("a"), k("c")], &["\t# u"]),
        "a:\n  b: 1\n  \t# u\n  c: 2\n"
    );
}

#[test]
fn a_hash_after_a_value_is_not_a_comment() {
    let src = "a: 1#c\nb: 2\n";
    assert_eq!(after(src, &[k("a")]), Vec::<String>::new());

    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["#c"]),
        "a: 1#c\n#c\nb: 2\n"
    );
    match refused(src, Slot::Before, &[k("b")], &["x #c"]) {
        TriviaErrorKind::NotTrivia { line, col, found } => {
            assert_eq!((line, col), (1, 1));
            assert_eq!(found, "x #c");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_gap_never_holds_block_scalar_content() {
    let src = "a: |\n  x\n\n  # not a comment\n\nb: 1\n";
    assert_eq!(before(src, &[k("b")]), [""]);
    assert_eq!(after(src, &[k("a")]), [""]);
    let src = "a: |\n  x\n  # not a comment\nb: 1\n";
    assert_eq!(before(src, &[k("b")]), Vec::<String>::new());

    assert_eq!(ast::trivia_inside(&tree(src), &[k("a")]).unwrap(), None);
    assert!(matches!(
        refused(src, Slot::Inside, &[k("a")], &["# x"]),
        TriviaErrorKind::NoGap
    ));

    let src = "a: |-\n  x\n\n\nb: 1\n";
    assert_eq!(before(src, &[k("b")]), ["", ""]);

    let src = "a: |+\n  x\n\n\nb: 1\n";
    assert_eq!(before(src, &[k("b")]), Vec::<String>::new());
    let src = "a: >\n  x\n\n# c\nb: 1\n";
    assert_eq!(before(src, &[k("b")]), ["", "# c"]);
}

#[test]
fn footer_after_a_keep_block_scalar() {
    let src = "a: |+\n  x\n\nb: 1\n";

    let detail = changes_value(refused(src, Slot::Before, &[k("b")], &[""]));
    assert!(detail.contains("would change"), "{detail}");

    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["# c"]),
        "a: |+\n  x\n\n# c\nb: 1\n"
    );

    let src = "a: |+\n  x\n\n";
    changes_value(refused(src, Slot::After, &[k("a")], &["", ""]));
    assert_eq!(
        ok(src, Slot::After, &[k("a")], &["# end"]),
        "a: |+\n  x\n\n# end\n"
    );
}

#[test]
fn a_comment_as_deep_as_a_block_scalar_is_content() {
    let src = "a:\n  b: |\n    x\n  c: 1\n";
    let path = [k("a"), k("c")];
    let detail = changes_value(refused(src, Slot::Before, &path, &["  # deep"]));
    assert!(detail.contains("\"x\\n\""), "{detail}");

    assert_eq!(
        ok(src, Slot::Before, &path, &["# ok"]),
        "a:\n  b: |\n    x\n  # ok\n  c: 1\n"
    );

    assert_eq!(
        ok(src, Slot::Before, &path, &[""]),
        "a:\n  b: |\n    x\n\n  c: 1\n"
    );

    let src = "a: |\n  x\n\n\nb: 1\n";
    assert_eq!(ok(src, Slot::Before, &[k("b")], &[]), "a: |\n  x\nb: 1\n");
    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["", "# c"]),
        "a: |\n  x\n\n# c\nb: 1\n"
    );
}

#[test]
fn no_gap_inside_multi_line_scalars() {
    let src = "a: x\n  y\nb: \"p\n  q\"\n";

    assert_eq!(after(src, &[k("a")]), Vec::<String>::new());
    assert_eq!(before(src, &[k("b")]), Vec::<String>::new());
    assert_eq!(after(src, &[k("b")]), Vec::<String>::new());
    assert!(matches!(
        refused(src, Slot::Inside, &[k("a")], &["# c"]),
        TriviaErrorKind::NoGap
    ));
    assert!(matches!(
        refused(src, Slot::Inside, &[k("b")], &["# c"]),
        TriviaErrorKind::NoGap
    ));

    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["# c"]),
        "a: x\n  y\n# c\nb: \"p\n  q\"\n"
    );

    let src = "k:\n  x\n  y\n";
    assert_eq!(
        ok(src, Slot::Inside, &[k("k")], &["# c"]),
        "k:\n  # c\n  x\n  y\n"
    );
}

#[test]
fn not_trivia_lines() {
    let src = "a: 1\nb: 2\n";
    for (line, found) in [
        ("---", "---"),
        ("...", "..."),
        ("%YAML 1.2", "%YAML 1.2"),
        ("k: v", "k: v"),
        ("- x", "- x"),
        ("[", "["),
        ("\u{a0}", "\u{a0}"),
        ("  x # y", "x # y"),
    ] {
        match refused(src, Slot::Before, &[k("b")], &["# ok", line]) {
            TriviaErrorKind::NotTrivia {
                line,
                col,
                found: f,
            } => {
                assert_eq!(line, 2, "{found}");
                assert!(col >= 1);
                assert!(f.starts_with(found), "{f:?} vs {found:?}");
            }
            other => panic!("{line:?}: {other:?}"),
        }
    }

    for line in ["# a\u{1}b", "\u{0}"] {
        assert!(matches!(
            refused(src, Slot::Before, &[k("b")], &[line]),
            TriviaErrorKind::NotTrivia { .. }
        ));
    }
}

#[test]
fn line_breaks_in_a_line_are_refused() {
    for line in ["# a\n# b", "# a\r", "\n"] {
        assert_eq!(
            refused("a: 1\nb: 2\n", Slot::Before, &[k("b")], &[line]),
            TriviaErrorKind::LineBreak
        );
    }
}

#[test]
fn empty_list_one_blank_and_only_blanks() {
    let src = "a: 1\n\n# c\nb: 2\n";
    assert_eq!(ok(src, Slot::Before, &[k("b")], &[]), "a: 1\nb: 2\n");
    assert_eq!(ok(src, Slot::Before, &[k("b")], &[""]), "a: 1\n\nb: 2\n");
    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["", "", ""]),
        "a: 1\n\n\n\nb: 2\n"
    );

    assert_eq!(
        ok("a: 1\nb: 2\n", Slot::Before, &[k("b")], &["  "]),
        "a: 1\n  \nb: 2\n"
    );
}

#[test]
fn the_documents_own_line_ending_is_used() {
    let src = "a: 1\r\nb: 2\r\n";
    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["# c", ""]),
        "a: 1\r\n# c\r\n\r\nb: 2\r\n"
    );
    let src = "a: 1\rb: 2\r";
    assert_eq!(
        ok(src, Slot::Before, &[k("b")], &["# c"]),
        "a: 1\r# c\rb: 2\r"
    );
    let src = "a:\r\n  x: 1\r\n  # c\r\n  y: 2\r\n";
    assert_eq!(before(src, &[k("a"), k("y")]), ["# c"]);
    assert_eq!(
        ok(src, Slot::Before, &[k("a"), k("y")], &["# d", "# e"]),
        "a:\r\n  x: 1\r\n  # d\r\n  # e\r\n  y: 2\r\n"
    );
}

#[test]
fn a_text_without_a_final_line_break_keeps_ending_without_one() {
    assert_eq!(ok("a: 1", Slot::After, &[k("a")], &["# c"]), "a: 1\n# c");
    assert_eq!(
        ok("a: 1\n# c", Slot::After, &[k("a")], &["# d", "# e"]),
        "a: 1\n# d\n# e"
    );
    assert_eq!(ok("a: 1\n# c", Slot::After, &[k("a")], &[]), "a: 1\n");
    assert_eq!(before("a: 1\n# c", &[k("a")]), Vec::<String>::new());
    assert_eq!(after("a: 1\n# c", &[k("a")]), ["# c"]);
}

#[test]
fn duplicate_keys_are_addressed_by_position() {
    let src = "a: 1\n# two\na: 2\n";
    assert!(ast::trivia_before(&tree(src), &[k("a")]).is_err());
    assert!(matches!(
        set(src, Slot::Before, &[k("a")], &["# x"]),
        Err(EditError::AmbiguousKey(_))
    ));
    assert_eq!(before(src, &[Seg::Index(1)]), ["# two"]);
    assert_eq!(
        ok(src, Slot::Before, &[Seg::Index(1)], &["# three"]),
        "a: 1\n# three\na: 2\n"
    );
}

#[test]
fn header_and_footer_gaps() {
    let src = "# h\n\na: 1\nb: 2\n\n# f\n";
    assert_eq!(before(src, &[k("a")]), ["# h", ""]);
    assert_eq!(after(src, &[k("b")]), ["", "# f"]);
    assert_eq!(
        ok(src, Slot::Before, &[k("a")], &["# top"]),
        "# top\na: 1\nb: 2\n\n# f\n"
    );
    assert_eq!(ok(src, Slot::After, &[k("b")], &[]), "# h\n\na: 1\nb: 2\n");

    let src = "k:\n  - a\n  - b\n  # f\nz: 1\n";
    assert_eq!(after(src, &[k("k"), Seg::Index(1)]), ["# f"]);
    assert_eq!(after(src, &[k("k")]), ["  # f"]);
}

#[test]
fn empty_document_and_comment_only_files() {
    assert_eq!(inside("", &[]), Vec::<String>::new());
    assert_eq!(ok("", Slot::Inside, &[], &["# c"]), "# c\n");
    assert_eq!(
        ok("", Slot::Inside, &[], &["# c", "", "# d"]),
        "# c\n\n# d\n"
    );
    assert_eq!(inside("# c\n\n# d\n", &[]), ["# c", "", "# d"]);
    assert_eq!(
        inside("# c\n\n# d\n", &[Seg::Document(0)]),
        ["# c", "", "# d"]
    );
    assert_eq!(ok("# c\n\n# d\n", Slot::Inside, &[], &["# e"]), "# e\n");
    assert_eq!(ok("# c\n", Slot::Inside, &[], &[]), "");

    assert_eq!(ast::trivia_before(&tree("# c\n"), &[]).unwrap(), None);
    assert!(matches!(
        refused("# c\n", Slot::Before, &[], &["# d"]),
        TriviaErrorKind::NoGap
    ));

    assert_eq!(inside("---\n# c\n", &[]), ["# c"]);
    assert_eq!(
        ok("---\n# c\n", Slot::Inside, &[], &["# d", "# e"]),
        "---\n# d\n# e\n"
    );

    assert_eq!(ast::trivia_inside(&tree("a: 1\n"), &[]).unwrap(), None);
    assert!(matches!(
        refused("a: 1\n", Slot::Inside, &[], &["# d"]),
        TriviaErrorKind::NoGap
    ));

    let src = "a: 1\n---\n# c\n---\nb: 2\n";
    assert_eq!(inside(src, &[Seg::Document(1)]), ["# c"]);
    assert_eq!(
        ok(src, Slot::Inside, &[Seg::Document(1)], &["# d"]),
        "a: 1\n---\n# d\n---\nb: 2\n"
    );
}

#[test]
fn a_byte_order_mark_is_not_part_of_a_line() {
    let src = "\u{feff}# h\na: 1\n";
    assert_eq!(before(src, &[k("a")]), ["# h"]);
    assert_eq!(ok(src, Slot::Before, &[k("a")], &["# h"]), src);
    assert_eq!(
        ok(src, Slot::Before, &[k("a")], &["# new"]),
        "\u{feff}# new\na: 1\n"
    );
    assert_eq!(inside("\u{feff}# only\n", &[]), ["# only"]);
}

#[test]
fn a_path_that_names_nothing() {
    let t = tree("a: 1\n");
    assert!(
        ast::trivia_before(&t, &[k("zz")])
            .unwrap_err()
            .is_not_found()
    );
    assert!(
        ast::trivia_after(&t, &[Seg::Index(4)])
            .unwrap_err()
            .is_not_found()
    );
    assert!(matches!(
        set("a: 1\n", Slot::Before, &[k("zz")], &["# c"]),
        Err(EditError::NotFound(_))
    ));
    assert!(matches!(
        set("a: 1\n", Slot::Before, &[Seg::Index(4)], &["# c"]),
        Err(EditError::IndexOutOfRange(_))
    ));
}

#[test]
fn a_refused_write_leaves_the_tree_alone() {
    let src = "a: |+\n  x\n\nb: 1\n";
    let mut t = tree(src);
    let before_tree = crate::debug::cst_string(&t);
    assert!(edit::set_trivia_before(&mut t, &[k("b")], &l(&[""])).is_err());
    assert!(edit::set_trivia_before(&mut t, &[k("b")], &l(&["x: y"])).is_err());
    assert!(edit::set_trivia_before(&mut t, &[k("zz")], &l(&["# c"])).is_err());
    assert_eq!(t.emit(), src);
    assert_eq!(crate::debug::cst_string(&t), before_tree);
}

#[test]
fn errors_are_classified() {
    use crate::{Classify, ErrorClass};
    let mut t = tree("a: |+\n  x\n\nb: 1\n");
    let e = edit::set_trivia_before(&mut t, &[k("b")], &l(&[""])).unwrap_err();
    assert_eq!(e.class(), ErrorClass::Unrepresentable);
    let e = edit::set_trivia_before(&mut t, &[k("b")], &l(&["x"])).unwrap_err();
    assert_eq!(e.class(), ErrorClass::InvalidInput);
    assert!(e.to_string().starts_with("cannot set trivia:"), "{e}");
}

fn addresses(tree: &SyntaxTree) -> Vec<Vec<Seg<'static>>> {
    use crate::SyntaxKind::*;
    fn entries(node: &crate::SyntaxNode) -> Vec<crate::SyntaxNode> {
        node.children()
            .filter(|c| {
                matches!(
                    c.kind(),
                    BLOCK_MAPPING_ENTRY
                        | FLOW_MAPPING_ENTRY
                        | BLOCK_SEQUENCE_ENTRY
                        | FLOW_SEQUENCE_ENTRY
                )
            })
            .collect()
    }
    fn walk(
        node: &crate::SyntaxNode,
        prefix: &mut Vec<Seg<'static>>,
        out: &mut Vec<Vec<Seg<'static>>>,
    ) {
        let mut stack = vec![node.clone()];
        while let Some(n) = stack.pop() {
            for (i, e) in entries(&n).into_iter().enumerate() {
                prefix.push(Seg::Index(i));
                out.push(prefix.clone());
                for child in e.children() {
                    walk(&child, prefix, out);
                }
                prefix.pop();
            }
            for child in n.children() {
                if !matches!(
                    child.kind(),
                    BLOCK_MAPPING_ENTRY
                        | FLOW_MAPPING_ENTRY
                        | BLOCK_SEQUENCE_ENTRY
                        | FLOW_SEQUENCE_ENTRY
                ) {
                    stack.push(child);
                }
            }
        }
    }
    let mut out = vec![vec![]];
    for (d, doc) in tree
        .root()
        .children()
        .filter(|c| c.kind() == DOCUMENT)
        .enumerate()
    {
        let mut prefix = if d == 0 {
            vec![]
        } else {
            vec![Seg::Document(d)]
        };
        if d > 0 {
            out.push(prefix.clone());
        }
        walk(&doc, &mut prefix, &mut out);
    }
    out
}

fn identity(src: &str) -> usize {
    let t = tree(src);
    let mut checked = 0;
    for path in addresses(&t) {
        for slot in [Slot::Before, Slot::After, Slot::Inside] {
            let read = match slot {
                Slot::Before => ast::trivia_before(&t, &path),
                Slot::After => ast::trivia_after(&t, &path),
                Slot::Inside => ast::trivia_inside(&t, &path),
            };
            let Some(lines) = read.unwrap() else { continue };
            let mut copy = t.clone();
            let lines_ref: Vec<&str> = lines.iter().map(String::as_str).collect();
            write(&mut copy, slot, &path, &lines_ref)
                .unwrap_or_else(|e| panic!("{src:?} {path:?} {slot:?} {lines:?}: {e}"));
            assert_eq!(copy.emit(), src, "{path:?} {slot:?} {lines:?}");
            checked += 1;
        }
    }
    checked
}

#[test]
fn identity_on_the_17_shapes() {
    const SHAPES: [&str; 17] = [
        "C", "CB", "C_B", "BC", "B_C", "CBC", "C_B_C", "BCB", "B_CB", "B_C_B", "B_C_CB", "B_C_C_B",
        "CCB", "C_CB", "CC_B", "BC_C", "B_C_C",
    ];
    let (mut nested_parsed, mut seq_parsed) = (0usize, 0usize);
    for shape in SHAPES {
        let (mut nb, mut nc) = (0, 0);
        let mut src = String::new();
        for ch in shape.chars() {
            match ch {
                'B' => {
                    nb += 1;
                    src.push_str(&format!("b{nb}:\n  x: 1\n"));
                }
                'C' => {
                    nc += 1;
                    src.push_str(&format!("# c{nc}\n"));
                }
                _ => src.push('\n'),
            }
        }
        assert!(identity(&src) > 0, "{shape}");

        let nested: String = format!("top:\n{}", src.replace("\n#", "\n  #").replace("b", "  b"));
        if crate::parse(&nested).is_ok() {
            assert!(identity(&nested) > 0, "nested {shape}");
            nested_parsed += 1;
        }
        let seq = src
            .lines()
            .map(|l| {
                if l.starts_with('b') {
                    format!("- {l}")
                } else if l.starts_with(' ') {
                    format!("    {}", l.trim_start())
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        if crate::parse(&seq).is_ok() {
            assert!(identity(&seq) > 0, "sequence {shape}");
            seq_parsed += 1;
        }
    }
    assert_eq!(nested_parsed, 17, "all 17 nested shapes should be reached");
    assert_eq!(seq_parsed, 17, "all 17 sequence shapes should be reached");
}

#[test]
fn identity_on_documents_and_odd_layouts() {
    for src in [
        "# c1\n---\na: 1\n",
        "---\n# c1\na: 1\n",
        "a: 1\n# c1\n---\nb: 2\n",
        "a: 1\n---\n# c1\nb: 2\n",
        "a: 1\n# c1\n---\n# c2\nb: 2\n# c3\n",
        "# c1\na: 1\n\n# c2\n---\n# c3\n\nb: 2\n",
        "a: 1\n---\n# c1\n\nb: 2\n",
        "a: 1\n...\n# c1\n---\nb: 2\n",
        "a: 1 # c1\n---\nb: 2 # c2\n",
        "a: 1\n---\n# c1\n---\nb: 2\n",
        "a: 1\n---\n# c1\n",
        "a: 1\n--- # c1\nb: 2\n",
        "# c1\n\n# c2\na: 1\n",
        "%YAML 1.2\n---\n# c\na: 1\n...\n# d\n",
        "k: [ # c\n # d\n 1,\n\n # e\n 2 ] # t\n",
        "k: {\n  # e\n}\n",
        "k: &a\n  # c\n  v\n",
        "a: |\n  x\n\n  # n\n\nb: 1\n",
        "a: |+\n  x\n\n# c\nb: 1\n",
        "a: |-\n  x\n\n\n# c\n\nb: 1\n",
        "a: >\n  x\n\n",
        "a: x\n  y\n\n# c\nb: \"p\n  q\"\n",
        "a:\n  x: 1\n# shallow\n  y: 2\n\t# tab\n  z: 3\n",
        "- a\n\n# c\n- b\n  # c2\n  # c3\n\n- - x\n  # in\n  - y\n",
        "? a\n# k\n: 1\n# n\n? b\n: 2\n",
        "a: 1\r\n\r\n# c\r\nb: 2\r\n",
        "a: 1\n# c",
        "\u{feff}# h\n\na: 1\n",
        "a: 1\n  \n\t\nb: 2\n",
        "",
        "# only\n",
        "---\n",
        "---\n...\n",
        "k: [a,\n\n b,\n c]\n",
    ] {
        identity(src);
    }
}

fn remove(spec: &str, at: &str, opts: &RemoveOptions) -> String {
    let render = |spec: &str| -> String {
        spec.split_whitespace()
            .map(|t| match t {
                "b" => "\n".to_string(),
                t if t.starts_with('#') => format!("{t}\n"),
                t => format!("{}: 1\n", t.to_lowercase()),
            })
            .collect()
    };
    let mut t = tree(&render(spec));
    edit::remove_with(&mut t, &[k(&at.to_lowercase())], opts).unwrap();
    let out = t.emit();

    out.lines()
        .map(|l| {
            if l.is_empty() {
                "b".to_string()
            } else if l.starts_with('#') {
                l.to_string()
            } else {
                l.split(':').next().unwrap().to_uppercase()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn opts(comment: bool, before: BlankPolicy, after: BlankPolicy) -> RemoveOptions {
    RemoveOptions {
        comment,
        blank_before: before,
        blank_after: after,
    }
}

#[test]
fn the_plan_table_for_entries() {
    use BlankPolicy::*;
    let d = RemoveOptions::default();
    assert_eq!(remove("A b B b C", "B", &d), "A b C");
    assert_eq!(remove("A b b B b b C", "B", &d), "A b C");
    assert_eq!(remove("A b #B B b C", "B", &d), "A b C");
    assert_eq!(remove("#h b #B B C", "B", &d), "#h b C");
    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Remove, Collapse)),
        "A b C"
    );
    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Remove, Remove)),
        "A C"
    );
    assert_eq!(
        remove("A b #B B b C", "B", &opts(false, Collapse, Collapse)),
        "A b #B b C"
    );
    assert_eq!(remove("A b B", "B", &d), "A");
    assert_eq!(remove("A b B b", "B", &d), "A b");
    assert_eq!(remove("B b C", "B", &d), "C");
    assert_eq!(remove("b B b C", "B", &d), "b C");

    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Keep, Collapse)),
        "A b b b C"
    );
    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Collapse, Keep)),
        "A b b b C"
    );
    assert_eq!(
        remove("A b b B b b C", "B", &RemoveOptions::ITEM_ONLY),
        "A b b b b C"
    );
    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Keep, Remove)),
        "A b b C"
    );
    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Remove, Keep)),
        "A b b C"
    );

    assert_eq!(
        remove("A b b B b b C", "B", &opts(true, Collapse, Remove)),
        "A b C"
    );

    assert_eq!(remove("A #x b B b C", "B", &d), "A #x b C");
    assert_eq!(
        remove("A #x b B C", "B", &opts(true, Remove, Collapse)),
        "A #x C"
    );
    assert_eq!(remove("A #x b B b #y C", "B", &d), "A #x b #y C");

    assert_eq!(remove("A B C", "B", &d), "A C");
    assert_eq!(remove("A #B B C", "B", &d), "A C");

    assert_eq!(remove("A b B C", "B", &d), "A b C");
    assert_eq!(remove("A B b C", "B", &d), "A b C");
}

#[test]
fn the_plan_table_for_the_first_and_last_entry() {
    use BlankPolicy::*;
    let d = RemoveOptions::default();
    assert_eq!(remove("#h A b B", "B", &d), "#h A");
    assert_eq!(remove("A #x b #B B", "B", &d), "A #x");

    assert_eq!(remove("A B b b", "B", &d), "A b");
    assert_eq!(remove("b A b B", "A", &d), "b B");
    assert_eq!(remove("b b A b b B", "A", &d), "b B");
    assert_eq!(remove("#A A b B", "A", &d), "B");
    assert_eq!(remove("A b B", "A", &opts(true, Collapse, Remove)), "B");
    assert_eq!(remove("A b B", "A", &opts(true, Keep, Keep)), "b B");
    assert_eq!(remove("b A b B", "A", &opts(true, Keep, Remove)), "b B");
}

#[test]
fn removal_of_sequence_items_and_nested_entries() {
    let mut t = tree("- a\n\n# about b\n- b\n\n- c\n");
    edit::remove(&mut t, &[Seg::Index(1)]).unwrap();
    assert_eq!(t.emit(), "- a\n\n- c\n");

    let mut t = tree("k:\n  a: 1\n\n  # b\n  b: 2\n\nz: 3\n");
    edit::remove(&mut t, &[k("k"), k("b")]).unwrap();

    assert_eq!(t.emit(), "k:\n  a: 1\n\nz: 3\n");

    let mut t = tree("k:\n  a: 1\n\n  # b\n  b: 2\nz: 3\n");
    edit::remove(&mut t, &[k("k"), k("b")]).unwrap();
    assert_eq!(t.emit(), "k:\n  a: 1\nz: 3\n");

    let mut t = tree("k:\n  # a\n  a: 1\n\n  b: 2\n");
    edit::remove(&mut t, &[k("k"), k("a")]).unwrap();
    assert_eq!(t.emit(), "k:\n  b: 2\n");

    let mut t = tree("a: 1\r\n\r\n# b\r\nb: 2\r\n\r\nc: 3\r\n");
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "a: 1\r\n\r\nc: 3\r\n");

    let mut t = tree("a: 1\n\n# b\nb: 2");
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "a: 1");
    let mut t = tree("a: 1\n# keep\n\n# b\nb: 2");
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "a: 1\n# keep");

    let mut t = tree("a: |\n  t\n\nb: 2\n\nc: 3\n");
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "a: |\n  t\n\nc: 3\n");
    let mut t = tree("a: |\n  t\n\n\nb: 2\nc: 3\n");
    edit::remove(&mut t, &[k("a")]).unwrap();
    assert_eq!(t.emit(), "b: 2\nc: 3\n");
    let mut t = tree("a: |+\n  t\n\nb: 2\n");
    edit::remove(&mut t, &[k("b")]).unwrap();
    assert_eq!(t.emit(), "a: |+\n  t\n\n");

    let mut t = tree("---\n# h\n\na: 1\n\nb: 2\n");
    edit::remove(&mut t, &[k("a")]).unwrap();
    assert_eq!(t.emit(), "---\n# h\n\nb: 2\n");
}

#[test]
fn removal_leaves_what_it_does_not_govern() {
    let mut t = tree("# about\nk:\n  a: 1\n");
    edit::remove(&mut t, &[k("k"), k("a")]).unwrap();
    assert_eq!(t.emit(), "# about\nk: {}\n");
    let mut t = tree("- a: 1\n  # about b\n  b: 2\n");
    edit::remove(&mut t, &[Seg::Index(0), k("a")]).unwrap();
    assert_eq!(t.emit(), "- # about b\n  b: 2\n");
    let mut t = tree("k: [\n  # about a\n  a,\n\n  b\n]\n");
    edit::remove(&mut t, &[k("k"), Seg::Index(0)]).unwrap();
    assert_eq!(t.emit(), "k: [\n  # about a\n\n  b\n]\n");
}

#[test]
fn node_level_removal_takes_options_too() {
    use crate::edit::node;
    let mut t = tree("a: 1\n\n# b\nb: 2\n\nc: 3\n");
    let map = t
        .root()
        .descendants()
        .find(|n| n.kind() == crate::SyntaxKind::BLOCK_MAPPING)
        .unwrap();
    node::remove_member_with(&mut t, &map, 1, &RemoveOptions::ITEM_ONLY).unwrap();
    assert_eq!(t.emit(), "a: 1\n\n# b\n\nc: 3\n");
    let mut t = tree("a: 1\n\n# b\nb: 2\n\nc: 3\n");
    let map = t
        .root()
        .descendants()
        .find(|n| n.kind() == crate::SyntaxKind::BLOCK_MAPPING)
        .unwrap();
    node::remove_member(&mut t, &map, 1).unwrap();
    assert_eq!(t.emit(), "a: 1\n\nc: 3\n");
    let mut t = tree("- a\n\n# b\n- b\n\n- c\n");
    let seq = t
        .root()
        .descendants()
        .find(|n| n.kind() == crate::SyntaxKind::BLOCK_SEQUENCE)
        .unwrap();
    node::remove_element_with(&mut t, &seq, 1, &RemoveOptions::ITEM_ONLY).unwrap();
    assert_eq!(t.emit(), "- a\n\n# b\n\n- c\n");
}

#[test]
fn a_read_has_three_outcomes_like_get() {
    let t = tree("a: 1\na: 2\nb:\n  - 1\ne: {}\n");

    assert!(matches!(
        ast::trivia_before(&t, &[k("a")]),
        Err(crate::ast::PathError::AmbiguousKey(_))
    ));
    assert!(ast::trivia_after(&t, &[k("a")]).is_err());

    assert_eq!(
        ast::trivia_inside(&t, &[k("b"), Seg::Index(0)]).unwrap(),
        None
    );

    assert_eq!(ast::trivia_before(&t, &[k("b")]).unwrap(), Some(vec![]));
    assert_eq!(ast::trivia_inside(&t, &[k("e")]).unwrap(), Some(vec![]));
}

#[test]
fn a_missing_item_is_an_error_with_the_stop_position() {
    let t = tree("a: 1\nb:\n  c: 1\n");
    for read in [ast::trivia_before, ast::trivia_after, ast::trivia_inside] {
        let e = read(&t, &[k("zz")]).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");
        let e = read(&t, &[k("b"), k("y")]).unwrap_err();
        assert_eq!(e.to_string(), "nothing at $.\"b\".\"y\"");
    }
}

#[test]
fn a_step_through_a_scalar_is_an_error() {
    let t = tree("a: 1\n");
    let e = ast::trivia_before(&t, &[k("a"), k("x")]).unwrap_err();
    assert!(e.is_not_found(), "{e:?}");
}

#[test]
fn an_index_past_the_end_is_an_error() {
    let t = tree("b:\n  - 1\n");
    let e = ast::trivia_after(&t, &[k("b"), Seg::Index(9)]).unwrap_err();
    assert!(e.is_not_found(), "{e:?}");
    assert!(matches!(e, crate::ast::PathError::IndexOutOfRange(_)));
}

#[test]
fn an_ambiguous_key_is_an_error_but_not_a_missing_item() {
    let t = tree("a: 1\na: 2\n");
    let e = ast::trivia_before(&t, &[k("a")]).unwrap_err();
    assert!(!e.is_not_found());
}

#[test]
fn a_resolved_item_without_a_gap_is_ok_none_and_an_empty_gap_is_some_empty() {
    let t = tree("a: 1\nb:\n  - 1\ne: {}\n");
    assert_eq!(ast::trivia_before(&t, &[k("b")]).unwrap(), Some(vec![]));
    assert_eq!(ast::trivia_inside(&t, &[k("e")]).unwrap(), Some(vec![]));
    assert_eq!(
        ast::trivia_inside(&t, &[k("b"), Seg::Index(0)]).unwrap(),
        None
    );
}

#[test]
fn inside_of_a_nested_mapping_is_before_its_first_child() {
    let src = "a:\n  # about x\n\n  x: 1\n  y: 2\n";
    assert_eq!(inside(src, &[k("a")]), ["# about x", ""]);
    assert_eq!(before(src, &[k("a"), k("x")]), ["# about x", ""]);

    let out = ok(src, Slot::Inside, &[k("a")], &["# new"]);
    assert_eq!(out, "a:\n  # new\n  x: 1\n  y: 2\n");
    assert_eq!(before(&out, &[k("a"), k("x")]), ["# new"]);
    let out = ok(src, Slot::Before, &[k("a"), k("x")], &["# via before"]);
    assert_eq!(out, "a:\n  # via before\n  x: 1\n  y: 2\n");
    assert_eq!(inside(&out, &[k("a")]), ["# via before"]);

    let src = "a:\n  # first\n  - 1\n";
    assert_eq!(inside(src, &[k("a")]), ["# first"]);
    assert_eq!(before(src, &[k("a"), Seg::Index(0)]), ["# first"]);

    assert_eq!(inside("a:\n  x: 1\n", &[k("a")]), Vec::<String>::new());
}

#[test]
fn inside_of_a_scalar_entry_on_a_later_line() {
    let src = "a:\n  # about the value\n  1\nb: 2\n";
    assert_eq!(inside(src, &[k("a")]), ["# about the value"]);
    assert_eq!(
        ok(src, Slot::Inside, &[k("a")], &["# new", ""]),
        "a:\n  # new\n\n  1\nb: 2\n"
    );

    let src = "-\n  # c\n  x\n";
    assert_eq!(inside(src, &[Seg::Index(0)]), ["# c"]);
}

#[test]
fn inside_of_a_document_with_the_marker() {
    let src = "---\n# c\n\na: 1\n";
    assert_eq!(inside(src, &[]), ["# c", ""]);
    assert_eq!(inside(src, &[Seg::Document(0)]), ["# c", ""]);
    assert_eq!(before(src, &[k("a")]), ["# c", ""]);
    let src = "a: 1\n---\n# c\nb: 2\n";
    assert_eq!(inside(src, &[Seg::Document(1)]), ["# c"]);
}

#[test]
fn inside_of_a_bare_document_is_nil() {
    for src in ["a: 1\n", "- 1\n", "x\n", "a:\n  b: 1\n"] {
        assert_eq!(
            ast::trivia_inside(&tree(src), &[]).unwrap(),
            None,
            "{src:?}"
        );
        assert!(matches!(
            refused(src, Slot::Inside, &[], &["# d"]),
            TriviaErrorKind::NoGap
        ));
    }
}

#[test]
fn inside_of_a_scalar_on_the_keys_line_is_nil() {
    for (src, path) in [
        ("a: 1\n", vec![k("a")]),
        ("a: &x 1\n", vec![k("a")]),
        ("- 1\n", vec![Seg::Index(0)]),
        ("a: b # c\n", vec![k("a")]),
    ] {
        assert_eq!(
            ast::trivia_inside(&tree(src), &path).unwrap(),
            None,
            "{src:?}"
        );
        assert!(matches!(
            refused(src, Slot::Inside, &path, &["# d"]),
            TriviaErrorKind::NoGap
        ));
    }
}
