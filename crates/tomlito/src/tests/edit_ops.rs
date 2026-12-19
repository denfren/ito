use crate::edit::{self, TableStyle};
use crate::{EditError, LayoutOptions, Newline, Seg, Seg::Index, Table, Value, ast, parse};

fn apply(src: &str, f: impl FnOnce(&mut crate::SyntaxTree) -> Result<(), EditError>) -> String {
    let mut tree = parse(src).unwrap();
    f(&mut tree).unwrap_or_else(|e| panic!("edit failed: {e}"));
    let out = tree.emit();
    let again = parse(&out).unwrap_or_else(|e| panic!("edit left invalid TOML: {e}\n{out}"));
    Value::from_tree(&again)
        .unwrap_or_else(|e| panic!("edit left an invalid document: {e}\n{out}"));
    out
}

fn refused(
    src: &str,
    f: impl FnOnce(&mut crate::SyntaxTree) -> Result<(), EditError>,
) -> EditError {
    let mut tree = parse(src).unwrap();
    let before = tree.emit();
    let e = f(&mut tree).expect_err("edit should be refused");
    assert_eq!(tree.emit(), before, "a refused edit leaves the tree alone");
    e
}

fn table_k1() -> Value {
    let mut t = Table::new();
    t.insert("k", 1.into());
    Value::Table(t)
}

const DOC: &str = "# c\na = 1\nb = 2\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n";

#[test]
fn insert_member_at_positions() {
    let at = |at| {
        apply(DOC, |t| {
            edit::insert_member(t, &[], "z", "9", at, &Default::default())
        })
    };
    assert_eq!(
        at(Some(0)),
        "z = 9\n# c\na = 1\nb = 2\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n"
    );
    assert_eq!(
        at(Some(1)),
        "# c\na = 1\nz = 9\nb = 2\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n"
    );

    let last = "# c\na = 1\nb = 2\nz = 9\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n";
    assert_eq!(at(Some(2)), last);
    assert_eq!(at(None), last);
    let mut t = parse(DOC).unwrap();
    assert!(matches!(
        edit::insert_member(&mut t, &[], "z", "9", Some(99), &Default::default()),
        Err(EditError::IndexOutOfRange(crate::IndexOutOfRange {
            index: 99,
            len: 2,
            ..
        }))
    ));
    assert_eq!(t.emit(), DOC);
}

#[test]
fn insert_member_at_in_a_section_and_among_sections() {
    let out = apply(DOC, |t| {
        edit::insert_member(t, &[Seg::key("t")], "z", "9", Some(0), &Default::default())
    });
    assert_eq!(
        out,
        "# c\na = 1\nb = 2\n\n# t\n[t]\nz = 9\nx = 1\n\n[u]\ny = 1\n"
    );
    let v = table_k1();
    let out = apply(DOC, |t| {
        edit::insert_member(t, &[], "n", &v, Some(0), &Default::default())
    });
    assert_eq!(
        out,
        "# c\na = 1\nb = 2\n\n[n]\nk = 1\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n"
    );
    let out = apply(DOC, |t| {
        edit::insert_member(t, &[], "n", &v, Some(1), &Default::default())
    });
    assert_eq!(
        out,
        "# c\na = 1\nb = 2\n\n# t\n[t]\nx = 1\n\n[n]\nk = 1\n\n[u]\ny = 1\n"
    );
}

#[test]
fn insert_member_at_in_inline_table_and_dotted() {
    let out = apply("t = { a = 1, b = 2 }\n", |t| {
        edit::insert_member(t, &[Seg::key("t")], "z", "0", Some(1), &Default::default())
    });
    assert_eq!(out, "t = { a = 1, z = 0, b = 2 }\n");
    let out = apply("t = { a = 1, b = 2 }\n", |t| {
        edit::insert_member(t, &[Seg::key("t")], "z", "0", Some(0), &Default::default())
    });
    assert_eq!(out, "t = { z = 0, a = 1, b = 2 }\n");

    let out = apply("a.x = 1\na.y = 2\n", |t| {
        edit::insert_member(t, &[Seg::key("a")], "z", "0", Some(1), &Default::default())
    });
    assert_eq!(out, "a.x = 1\na.z = 0\na.y = 2\n");
}

#[test]
fn insert_member_with_value_and_layout() {
    let l = LayoutOptions::default()
        .with_indent(2)
        .with_blank_lines(false);
    let out = apply(DOC, |t| {
        edit::insert_member(t, &[], "v", &table_k1(), None, &l)
    });
    assert_eq!(
        out,
        "# c\na = 1\nb = 2\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n[v]\n  k = 1\n"
    );
    let out = apply("a = 1\n", |t| {
        edit::insert_member(
            t,
            &[],
            "b",
            "2",
            None,
            &LayoutOptions::default().with_indent(3),
        )
    });
    assert_eq!(out, "a = 1\n   b = 2\n");
}

#[test]
fn layout_newline_and_indent_apply_to_new_text() {
    let l = LayoutOptions::default().with_newline(Newline::CrLf);
    let out = apply("a = 1\n", |t| edit::set(t, &[Seg::key("b")], "2", &l));
    assert_eq!(out, "a = 1\n".to_string() + "b = 2\r\n");
    let l = LayoutOptions::default().with_indent(4);
    let out = apply("[t]\nx = 1\n", |t| {
        edit::set(t, &[Seg::key("t"), Seg::key("y")], "2", &l)
    });
    assert_eq!(out, "[t]\nx = 1\n    y = 2\n");
    let out = apply("a = 1\n", |t| {
        edit::set(t, &[Seg::key("s")], &table_k1(), &l)
    });
    assert_eq!(out, "a = 1\n\n[s]\n    k = 1\n");
    let out = apply("a = [1]\n", |t| {
        edit::insert_element(t, &[Seg::key("a")], "2", Some(1), &l)
    });
    assert_eq!(out, "a = [1, 2]\n");
    let out = apply("[[p]]\nn = 1\n", |t| {
        edit::insert_element(
            t,
            &[Seg::key("p")],
            &table_k1(),
            Some(1),
            &LayoutOptions::default().with_blank_lines(false),
        )
    });
    assert_eq!(out, "[[p]]\nn = 1\n[[p]]\nk = 1\n");
}

#[test]
fn set_replaces_a_table_in_place() {
    let out = apply(DOC, |t| {
        edit::set(t, &[Seg::key("t")], "5", &Default::default())
    });
    assert_eq!(out, "# c\na = 1\nb = 2\nt = 5\n\n[u]\ny = 1\n");

    let out = apply(DOC, |t| {
        edit::set(t, &[Seg::key("t")], &table_k1(), &Default::default())
    });
    assert_eq!(out, "# c\na = 1\nb = 2\n\n[t]\nk = 1\n\n[u]\ny = 1\n");
    let out = apply(DOC, |t| {
        edit::set(t, &[Seg::key("u")], &table_k1(), &Default::default())
    });
    assert_eq!(out, "# c\na = 1\nb = 2\n\n# t\n[t]\nx = 1\n\n[u]\nk = 1\n");

    let out = apply("[[p]]\nn = 1\n[[p]]\nn = 2\n", |t| {
        edit::set(t, &[Seg::key("p")], "[1, 2]", &Default::default())
    });
    assert_eq!(out, "p = [1, 2]\n");
    let out = apply("[[p]]\nn = 1\n[[p]]\nn = 2\n[[p]]\nn = 3\n", |t| {
        edit::set(
            t,
            &[Seg::key("p"), Index(1)],
            &table_k1(),
            &Default::default(),
        )
    });
    assert_eq!(out, "[[p]]\nn = 1\n[[p]]\nk = 1\n[[p]]\nn = 3\n");

    let out = apply("a.x = 1\na.y = 2\nb = 1\n", |t| {
        edit::set(t, &[Seg::key("a")], "{ z = 0 }", &Default::default())
    });
    assert_eq!(out, "a = { z = 0 }\nb = 1\n");

    assert!(matches!(
        refused(DOC, |t| edit::set(t, &[], "1", &Default::default())),
        EditError::WrongKind(_)
    ));

    refused("[t]\nx = 1\n", |t| {
        edit::set(t, &[Seg::key("t")], "1 2", &Default::default())
    });
}

#[test]
fn move_member_moves_entries_and_sections() {
    let out = apply(DOC, |t| edit::move_member(t, &[Seg::key("a")], 1));
    assert_eq!(out, "b = 2\n# c\na = 1\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n");
    let out = apply(DOC, |t| edit::move_member(t, &[Seg::key("u")], 0));
    assert_eq!(out, "# c\na = 1\nb = 2\n\n[u]\ny = 1\n\n# t\n[t]\nx = 1\n");

    assert!(matches!(
        refused(DOC, |t| edit::move_member(t, &[Seg::key("a")], 99)),
        EditError::IndexOutOfRange(crate::IndexOutOfRange {
            index: 99,
            len: 2,
            ..
        })
    ));

    let out = apply(DOC, |t| edit::move_member(t, &[Seg::key("a")], 1));
    assert_eq!(out, "b = 2\n# c\na = 1\n\n# t\n[t]\nx = 1\n\n[u]\ny = 1\n");

    let out = apply("t = { a = 1, b = 2, c = 3 }\n", |t| {
        edit::move_member(t, &[Seg::key("t"), Seg::key("c")], 0)
    });
    assert_eq!(out, "t = { c = 3, a = 1, b = 2 }\n");

    let out = apply("[t]\nx = 1\ny = 2\n", |t| {
        edit::move_member(t, &[Seg::key("t"), Seg::key("y")], 0)
    });
    assert_eq!(out, "[t]\ny = 2\nx = 1\n");
}

#[test]
fn move_member_refusals() {
    assert!(matches!(
        refused(DOC, |t| edit::move_member(t, &[Seg::key("nope")], 0)),
        EditError::NotFound(_)
    ));

    assert!(matches!(
        refused("a.x = 1\nb = 1\na.y = 2\n", |t| edit::move_member(
            t,
            &[Seg::key("a")],
            1
        )),
        EditError::Unrepresentable(_)
    ));
    assert!(matches!(
        refused("a = [1]\n", |t| edit::move_member(
            t,
            &[Seg::key("a"), Seg::key("x")],
            0
        )),
        EditError::WrongKind(_)
    ));
}

#[test]
fn move_element_in_arrays_and_arrays_of_tables() {
    let out = apply("a = [1, 2, 3]\n", |t| {
        edit::move_element(t, &[Seg::key("a"), Index(0)], 2)
    });
    assert_eq!(out, "a = [2, 3, 1]\n");
    let out = apply("a = [\n  1,\n  2, # two\n  3,\n]\n", |t| {
        edit::move_element(t, &[Seg::key("a"), Index(2)], 0)
    });

    assert_eq!(out, "a = [\n  3,\n  1,\n  2, # two\n]\n");
    let out = apply("[[a]]\nx = 1\n[a.b]\ny = 1\n\n[[a]]\nx = 2\n", |t| {
        edit::move_element(t, &[Seg::key("a"), Index(1)], 0)
    });
    assert_eq!(out, "[[a]]\nx = 2\n\n[[a]]\nx = 1\n[a.b]\ny = 1\n");
    assert!(matches!(
        refused("a = [1]\n", |t| edit::move_element(
            t,
            &[Seg::key("a"), Index(5)],
            0
        )),
        EditError::IndexOutOfRange(crate::IndexOutOfRange {
            index: 5,
            len: 1,
            ..
        })
    ));
    assert!(matches!(
        refused("[a]\nx = 1\n", |t| edit::move_element(
            t,
            &[Seg::key("a"), Index(0)],
            0
        )),
        EditError::WrongKind(_)
    ));
}

#[test]
fn sort_members_sorts_each_kind() {
    let out = apply("b = 1\n# about a\na = 2\n[z]\n[y]\n", |t| {
        edit::sort_members(t, &[], edit::SortOrder::Ascending)
    });
    assert_eq!(out, "# about a\na = 2\nb = 1\n[y]\n[z]\n");
    let out = apply("t = { b = 1, a = 2 }\n", |t| {
        edit::sort_members(t, &[Seg::key("t")], edit::SortOrder::Ascending)
    });
    assert_eq!(out, "t = { a = 2, b = 1 }\n");
    let out = apply("[t]\nb = 1\na = 2\n[t.z]\n[t.y]\n", |t| {
        edit::sort_members(t, &[Seg::key("t")], edit::SortOrder::Ascending)
    });
    assert_eq!(out, "[t]\na = 2\nb = 1\n[t.y]\n[t.z]\n");

    let src = "a = 1\nb = 2\n";
    assert_eq!(
        apply(src, |t| edit::sort_members(
            t,
            &[],
            edit::SortOrder::Ascending
        )),
        src
    );
}

#[test]
fn sort_members_descending_is_exact() {
    let out = apply("b = 1\n# about a\na = 2\nc = 3\n", |t| {
        edit::sort_members(t, &[], edit::SortOrder::Descending)
    });
    assert_eq!(out, "c = 3\nb = 1\n# about a\na = 2\n");

    let out = apply("t = { a = 1, b = 2, c = 3 }\n", |t| {
        edit::sort_members(t, &[Seg::key("t")], edit::SortOrder::Descending)
    });
    assert_eq!(out, "t = { c = 3, b = 2, a = 1 }\n");

    let out = apply("[t]\nb = 1\na = 2\n[t.z]\n[t.y]\n", |t| {
        edit::sort_members(t, &[Seg::key("t")], edit::SortOrder::Descending)
    });
    assert_eq!(out, "[t]\nb = 1\na = 2\n[t.z]\n[t.y]\n");
}

#[test]
fn rename_key_renames_everywhere_the_key_is_written() {
    let out = apply("[a.b]\nc = 1\n[a]\nd.e = 2\n", |t| {
        edit::rename_key(t, &[Seg::key("a")], "q r")
    });
    assert_eq!(out, "[\"q r\".b]\nc = 1\n[\"q r\"]\nd.e = 2\n");
    let out = apply("[a.b]\nc = 1\n[a]\nd.e = 2\n", |t| {
        edit::rename_key(t, &[Seg::key("a"), Seg::key("d"), Seg::key("e")], "f")
    });
    assert_eq!(out, "[a.b]\nc = 1\n[a]\nd.f = 2\n");
    let out = apply("t = { a = 1, b = 2 }\n", |t| {
        edit::rename_key(t, &[Seg::key("t"), Seg::key("a")], "z")
    });
    assert_eq!(out, "t = { z = 1, b = 2 }\n");
    let out = apply("[[p]]\nn = 1\n[[p]]\nn = 2\n", |t| {
        edit::rename_key(t, &[Seg::key("p"), Index(1), Seg::key("n")], "m")
    });
    assert_eq!(out, "[[p]]\nn = 1\n[[p]]\nm = 2\n");

    let out = apply("a.x = 1\n[b]\ny = 1\n", |t| {
        edit::rename_key(t, &[Seg::key("b")], "c")
    });
    assert_eq!(out, "a.x = 1\n[c]\ny = 1\n");

    assert_eq!(
        apply("a = 1\n", |t| edit::rename_key(t, &[Seg::key("a")], "a")),
        "a = 1\n"
    );
}

#[test]
fn rename_key_refusals() {
    assert!(matches!(
        refused("a = 1\nb = 2\n", |t| edit::rename_key(
            t,
            &[Seg::key("a")],
            "b"
        )),
        EditError::KeyExists(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::rename_key(t, &[Seg::key("x")], "y")),
        EditError::NotFound(_)
    ));
    assert!(matches!(
        refused("a = [1]\n", |t| edit::rename_key(
            t,
            &[Seg::key("a"), Index(0)],
            "y"
        )),
        EditError::InvalidInput(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::rename_key(t, &[], "y")),
        EditError::RemoveRoot
    ));
}

#[test]
fn restyle_converts_between_the_three_styles() {
    use TableStyle::*;
    let src = "# c\na = 1\n\n# the t\n[t] # trail\nx = 1\ny = { z = 2 }\n\n[u]\nk = 1\n";
    let out = apply(src, |t| {
        edit::restyle(t, &[Seg::key("t")], Inline, &Default::default())
    });
    assert_eq!(
        out,
        "# c\na = 1\n# the t\nt = { x = 1, y = { z = 2 } } # trail\n\n[u]\nk = 1\n"
    );
    let out = apply(src, |t| {
        edit::restyle(t, &[Seg::key("u")], Dotted, &Default::default())
    });
    assert_eq!(
        out,
        "# c\na = 1\nu.k = 1\n\n# the t\n[t] # trail\nx = 1\ny = { z = 2 }\n"
    );
    let out = apply(src, |t| {
        edit::restyle(t, &[Seg::key("u")], Inline, &Default::default())
    });
    assert_eq!(
        out,
        "# c\na = 1\nu = { k = 1 }\n\n# the t\n[t] # trail\nx = 1\ny = { z = 2 }\n"
    );
    let inl = "a = 1\nt = { x = 1, y = [1, 2] }\nb = 2\n";
    assert_eq!(
        apply(inl, |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Section,
            &Default::default()
        )),
        "a = 1\nb = 2\n\n[t]\nx = 1\ny = [1, 2]\n"
    );
    assert_eq!(
        apply(inl, |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Dotted,
            &Default::default()
        )),
        "a = 1\nt.x = 1\nt.y = [1, 2]\nb = 2\n"
    );
    let dot = "a = 1\nt.x = 1\nt.y = 2\nb = 2\n";
    assert_eq!(
        apply(dot, |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Section,
            &Default::default()
        )),
        "a = 1\nb = 2\n\n[t]\nx = 1\ny = 2\n"
    );
    assert_eq!(
        apply(dot, |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Inline,
            &Default::default()
        )),
        "a = 1\nt = { x = 1, y = 2 }\nb = 2\n"
    );

    assert_eq!(
        apply("[a.b]\nx = 1\n", |t| edit::restyle(
            t,
            &[Seg::key("a"), Seg::key("b")],
            Dotted,
            &Default::default()
        )),
        "[a]\nb.x = 1\n"
    );

    assert_eq!(
        apply(src, |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Section,
            &Default::default()
        )),
        src
    );

    let l = LayoutOptions::default()
        .with_indent(2)
        .with_blank_lines(false);
    assert_eq!(
        apply(inl, |t| edit::restyle(t, &[Seg::key("t")], Section, &l)),
        "a = 1\nb = 2\n[t]\n  x = 1\n  y = [1, 2]\n"
    );
}

#[test]
fn restyle_refusals_leave_the_tree_alone() {
    use TableStyle::*;

    assert!(matches!(
        refused("[t]\n# why\nx = 1\n", |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Inline,
            &Default::default()
        )),
        EditError::Unrepresentable(_)
    ));
    assert!(matches!(
        refused("[t]\nx = 1 # one\n", |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Inline,
            &Default::default()
        )),
        EditError::Unrepresentable(_)
    ));

    assert!(matches!(
        refused("# c\n[t]\nx = 1\n", |t| edit::restyle(
            t,
            &[Seg::key("t")],
            Dotted,
            &Default::default()
        )),
        EditError::Unrepresentable(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::restyle(
            t,
            &[Seg::key("a")],
            Inline,
            &Default::default()
        )),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        refused("[[p]]\nn = 1\n", |t| edit::restyle(
            t,
            &[Seg::key("p")],
            Inline,
            &Default::default()
        )),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        refused("[[p]]\nn = 1\n", |t| edit::restyle(
            t,
            &[Seg::key("p"), Index(0)],
            Inline,
            &Default::default()
        )),
        EditError::Unrepresentable(_)
    ));
    assert!(matches!(
        refused("t = { a = { b = 1 } }\n", |t| edit::restyle(
            t,
            &[Seg::key("t"), Seg::key("a")],
            Section,
            &Default::default()
        )),
        EditError::Unrepresentable(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::restyle(
            t,
            &[],
            Inline,
            &Default::default()
        )),
        EditError::WrongKind(_)
    ));
}

#[test]
fn comment_views_read_what_is_above_and_after() {
    let tree =
        parse("# lead\n# two\n[t] # tr\n# above x\nx = 1 # one\ny = [\n  # e0\n  1, # a\n  2\n]\n")
            .unwrap();
    let doc = ast::root(&tree);
    let table = doc.tables().next().unwrap();
    assert_eq!(table.leading_comment().as_deref(), Some("lead\ntwo"));
    assert_eq!(table.trailing_comment().as_deref(), Some("tr"));
    let mut entries = table.entries();
    let x = entries.next().unwrap();
    assert_eq!(x.leading_comment().as_deref(), Some("above x"));
    assert_eq!(x.trailing_comment().as_deref(), Some("one"));
    let y = entries.next().unwrap();
    assert_eq!(y.leading_comment(), None);
    assert_eq!(y.trailing_comment(), None);
    let ast::Node::Array(a) = y.value().unwrap() else {
        panic!()
    };
    let els: Vec<_> = a.elements().collect();
    assert_eq!(els[0].leading_comment().as_deref(), Some("e0"));
    assert_eq!(els[0].trailing_comment().as_deref(), Some("a"));
    assert_eq!(els[1].leading_comment(), None);

    assert_eq!(
        ast::leading_comment(&tree, &[Seg::key("t")])
            .unwrap()
            .as_deref(),
        Some("lead\ntwo")
    );
    assert_eq!(
        ast::trailing_comment(&tree, &[Seg::key("t"), Seg::key("x")])
            .unwrap()
            .as_deref(),
        Some("one")
    );
    assert_eq!(
        ast::leading_comment(&tree, &[Seg::key("t"), Seg::key("y"), Index(0)])
            .unwrap()
            .as_deref(),
        Some("e0")
    );
    assert!(
        ast::leading_comment(&tree, &[Seg::key("nope")])
            .unwrap_err()
            .is_not_found()
    );

    let t2 = parse("#x\n#  y\na = 1\n").unwrap();
    assert_eq!(
        ast::leading_comment(&t2, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("x\n y")
    );

    let t3 = parse("# far\n\n# near\na = 1 # t\nb = 2\n").unwrap();
    assert_eq!(
        ast::leading_comment(&t3, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("near")
    );
    assert_eq!(ast::leading_comment(&t3, &[Seg::key("b")]).unwrap(), None);

    let t4 = parse("a.b = 1\n").unwrap();
    assert_eq!(ast::leading_comment(&t4, &[Seg::key("a")]).unwrap(), None);
}

#[test]
fn set_and_clear_leading_comment() {
    assert_eq!(
        apply("a = 1\nb = 2\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("b")],
            "hi"
        )),
        "a = 1\n# hi\nb = 2\n"
    );
    assert_eq!(
        apply("a = 1\n# old\n# older\nb = 2\n", |t| {
            edit::set_leading_comment(t, &[Seg::key("b")], "new")
        }),
        "a = 1\n# new\nb = 2\n"
    );
    assert_eq!(
        apply("a = 1\n\n# old\n  [t]\nx = 1\n", |t| {
            edit::set_leading_comment(t, &[Seg::key("t")], "new\n\nsecond")
        }),
        "a = 1\n\n  # new\n  #\n  # second\n  [t]\nx = 1\n"
    );
    assert_eq!(
        apply("[t]\n  x = 1\n  y = 2\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("t"), Seg::key("y")],
            "yy"
        )),
        "[t]\n  x = 1\n  # yy\n  y = 2\n"
    );
    assert_eq!(
        apply("a = [\n  1,\n  2,\n]\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("a"), Index(1)],
            "two"
        )),
        "a = [\n  1,\n  # two\n  2,\n]\n"
    );

    assert_eq!(
        apply("a = 1\r\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("a")],
            "x"
        )),
        "# x\r\na = 1\r\n"
    );
    assert_eq!(
        apply(
            "# x\n\n# y\n# z\na = 1\n",
            |t| edit::remove_leading_comment(t, &[Seg::key("a")])
        ),
        "# x\n\na = 1\n"
    );

    assert_eq!(
        apply("a = 1\n", |t| edit::remove_leading_comment(
            t,
            &[Seg::key("a")]
        )),
        "a = 1\n"
    );

    let mut tree = parse("a = 1\n").unwrap();
    edit::set_leading_comment(&mut tree, &[Seg::key("a")], "line one\n  indented\n\nlast").unwrap();
    assert_eq!(
        ast::leading_comment(&tree, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("line one\n  indented\n\nlast")
    );
}

#[test]
fn set_and_clear_trailing_comment() {
    assert_eq!(
        apply("a = 1\nb = 2   \n", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("b")],
            "two"
        )),
        "a = 1\nb = 2 # two\n"
    );
    assert_eq!(
        apply("a = 1 # x\n", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("a")],
            "y"
        )),
        "a = 1 # y\n"
    );
    assert_eq!(
        apply("a = [\n  1,\n  2\n]\n", |t| {
            edit::set_trailing_comment(t, &[Seg::key("a"), Index(0)], "one")?;
            edit::set_trailing_comment(t, &[Seg::key("a"), Index(1)], "two")
        }),
        "a = [\n  1, # one\n  2 # two\n]\n"
    );
    assert_eq!(
        apply("[t]\nx = 1\n", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("t")],
            "x"
        )),
        "[t] # x\nx = 1\n"
    );
    assert_eq!(
        apply("a = 1", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("a")],
            "one"
        )),
        "a = 1 # one"
    );
    assert_eq!(
        apply("a = 1   # x\nb = 2\n", |t| edit::remove_trailing_comment(
            t,
            &[Seg::key("a")]
        )),
        "a = 1\nb = 2\n"
    );
    assert_eq!(
        apply("a = 1\n", |t| edit::remove_trailing_comment(
            t,
            &[Seg::key("a")]
        )),
        "a = 1\n"
    );
}

#[test]
fn comment_refusals() {
    assert!(matches!(
        refused("a = [1, 2]\n", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("a"), Index(0)],
            "x"
        )),
        EditError::Comment(_)
    ));
    assert!(matches!(
        refused("a = [1, 2]\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("a"), Index(1)],
            "x"
        )),
        EditError::Comment(_)
    ));
    assert!(matches!(
        refused("a.b = 1\n", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("a")],
            "x"
        )),
        EditError::Comment(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::set_trailing_comment(
            t,
            &[Seg::key("a")],
            "x\ny"
        )),
        EditError::Comment(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("a")],
            "x\ry"
        )),
        EditError::Comment(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("a")],
            "x\u{7}"
        )),
        EditError::Comment(_)
    ));
    assert!(matches!(
        refused("a = 1\n", |t| edit::set_leading_comment(
            t,
            &[Seg::key("zz")],
            "x"
        )),
        EditError::NotFound(_)
    ));
}

fn paths(v: &Value, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    if let Value::Table(t) = v {
        for (k, c) in t.iter() {
            prefix.push(k.to_string());
            out.push(prefix.clone());
            paths(c, prefix, out);
            prefix.pop();
        }
    }
}

fn segs(p: &[String]) -> Vec<Seg<'_>> {
    p.iter().map(|k| Seg::key(k)).collect()
}

fn decode(t: &crate::SyntaxTree, what: &str, id: &str) -> Value {
    Value::from_tree(t).unwrap_or_else(|e| panic!("{id}: {what}: {e}\n{}", t.emit()))
}

#[test]
fn operations_preserve_the_value_on_every_corpus_document() {
    let mut ops = 0;
    for c in crate::tests::common::cases()
        .into_iter()
        .filter(|c| c.valid)
    {
        let Ok(src) = std::str::from_utf8(&c.toml) else {
            continue;
        };
        let tree = parse(src).unwrap();
        let Ok(model) = Value::from_tree(&tree) else {
            continue;
        };
        let mut all = Vec::new();
        paths(&model, &mut Vec::new(), &mut all);
        let mut tables: Vec<Vec<String>> = vec![Vec::new()];
        tables.extend(
            all.iter()
                .filter(|p| matches!(model.get_path(&segs(p)), Some(Value::Table(_))))
                .take(20)
                .cloned(),
        );
        for p in &tables {
            let mut t = tree.clone();
            match edit::sort_members(&mut t, &segs(p), edit::SortOrder::Ascending) {
                Ok(()) => {
                    ops += 1;
                    assert_eq!(
                        decode(&t, "sort", &c.id),
                        model,
                        "{}: sort {p:?}\n{}",
                        c.id,
                        t.emit()
                    );

                    let once = t.emit();
                    edit::sort_members(&mut t, &segs(p), edit::SortOrder::Ascending).unwrap();
                    assert_eq!(t.emit(), once, "{}: sort is idempotent", c.id);
                }
                Err(EditError::Internal(crate::Internal { message, .. })) => {
                    panic!("{}: sort {p:?}: {message}", c.id)
                }
                Err(_) => {}
            }
            if let Some(Value::Table(tb)) = model.get_path(&segs(p)) {
                for key in tb.keys().take(4) {
                    for to in [0, 1, 99] {
                        let mut t = tree.clone();
                        let mut member = segs(p);
                        member.push(Seg::key(key));
                        match edit::move_member(&mut t, &member, to) {
                            Ok(()) => {
                                ops += 1;
                                assert_eq!(
                                    decode(&t, "move", &c.id),
                                    model,
                                    "{}: move {p:?} {key}\n{}",
                                    c.id,
                                    t.emit()
                                );
                            }
                            Err(EditError::Internal(crate::Internal { message, .. })) => {
                                panic!("{}: move {p:?} {key}: {message}", c.id)
                            }
                            Err(_) => {}
                        }
                    }

                    let mut t = tree.clone();
                    let mut full = p.clone();
                    full.push(key.to_string());
                    match edit::rename_key(&mut t, &segs(&full), "renamed key") {
                        Ok(()) => {
                            ops += 1;
                            let mut expect = model.clone();
                            let Some(Value::Table(et)) = expect.get_path_mut(&segs(p)) else {
                                unreachable!()
                            };
                            let old = et.remove(key).unwrap();
                            et.insert("renamed key", old);
                            assert_eq!(
                                decode(&t, "rename", &c.id),
                                expect,
                                "{}: rename {full:?}\n{}",
                                c.id,
                                t.emit()
                            );
                        }
                        Err(EditError::Internal(crate::Internal { message, .. })) => {
                            panic!("{}: rename {full:?}: {message}", c.id)
                        }
                        Err(_) => {}
                    }
                }
            }

            if !p.is_empty() {
                for style in [TableStyle::Section, TableStyle::Inline, TableStyle::Dotted] {
                    let mut t = tree.clone();
                    match edit::restyle(&mut t, &segs(p), style, &Default::default()) {
                        Ok(()) => {
                            ops += 1;
                            assert_eq!(
                                decode(&t, "restyle", &c.id),
                                model,
                                "{}: restyle {p:?} {style:?}\n{}",
                                c.id,
                                t.emit()
                            );
                        }
                        Err(EditError::Internal(crate::Internal { message, .. })) => {
                            panic!("{}: restyle {p:?} {style:?}: {message}", c.id)
                        }
                        Err(_) => {}
                    }
                }
            }
        }

        for p in all.iter().take(30) {
            let mut t = tree.clone();
            match edit::set_leading_comment(&mut t, &segs(p), "note\nmore") {
                Ok(()) => {
                    ops += 1;
                    assert_eq!(decode(&t, "comment", &c.id), model, "{}: {p:?}", c.id);
                    assert_eq!(
                        ast::leading_comment(&t, &segs(p)).unwrap().as_deref(),
                        Some("note\nmore"),
                        "{}: {p:?}\n{}",
                        c.id,
                        t.emit()
                    );
                    edit::remove_leading_comment(&mut t, &segs(p)).unwrap();
                    assert_eq!(
                        ast::leading_comment(&t, &segs(p)).unwrap(),
                        None,
                        "{}: {p:?}",
                        c.id
                    );
                }
                Err(EditError::Internal(crate::Internal { message, .. })) => {
                    panic!("{}: leading {p:?}: {message}", c.id)
                }
                Err(_) => {}
            }
            let mut t = tree.clone();
            match edit::set_trailing_comment(&mut t, &segs(p), "tail") {
                Ok(()) => {
                    ops += 1;
                    assert_eq!(decode(&t, "comment", &c.id), model, "{}: {p:?}", c.id);
                    assert_eq!(
                        ast::trailing_comment(&t, &segs(p)).unwrap().as_deref(),
                        Some("tail"),
                        "{}: {p:?}\n{}",
                        c.id,
                        t.emit()
                    );
                    edit::remove_trailing_comment(&mut t, &segs(p)).unwrap();
                    assert_eq!(
                        ast::trailing_comment(&t, &segs(p)).unwrap(),
                        None,
                        "{}: {p:?}",
                        c.id
                    );
                }
                Err(EditError::Internal(crate::Internal { message, .. })) => {
                    panic!("{}: trailing {p:?}: {message}", c.id)
                }
                Err(_) => {}
            }
        }

        for p in tables.iter().take(10) {
            for at in [Some(0), Some(1), None] {
                let mut t = tree.clone();
                match edit::insert_member(&mut t, &segs(p), "zz new", "1", at, &Default::default())
                {
                    Ok(()) => {
                        ops += 1;
                        let mut expect = model.clone();
                        let target = if p.is_empty() {
                            &mut expect
                        } else {
                            expect.get_path_mut(&segs(p)).unwrap()
                        };
                        if let Value::Table(tb) = target {
                            tb.insert("zz new", 1.into());
                        }
                        assert_eq!(
                            decode(&t, "insert at", &c.id),
                            expect,
                            "{}: {p:?} {at:?}\n{}",
                            c.id,
                            t.emit()
                        );
                    }
                    Err(EditError::Internal(crate::Internal { message, .. })) => {
                        panic!("{}: insert {p:?}: {message}", c.id)
                    }
                    Err(_) => {}
                }
            }
            if !p.is_empty() {
                let mut t = tree.clone();
                match edit::set(&mut t, &segs(p), &table_k1(), &Default::default()) {
                    Ok(()) => {
                        ops += 1;
                        let mut expect = model.clone();
                        *expect.get_path_mut(&segs(p)).unwrap() = table_k1();
                        assert_eq!(
                            decode(&t, "replace", &c.id),
                            expect,
                            "{}: replace {p:?}\n{}",
                            c.id,
                            t.emit()
                        );
                    }
                    Err(EditError::Internal(crate::Internal { message, .. })) => {
                        panic!("{}: replace {p:?}: {message}", c.id)
                    }
                    Err(_) => {}
                }
            }
        }
    }
    assert!(ops > 2000, "only {ops} operations tried");
}

#[test]
fn comment_readers_fail_for_an_item_that_does_not_resolve() {
    let tree = parse("a = 1\nb = [1]\n[t]\nk = 1\nk = 2\n").unwrap();
    let readers = [
        ast::leading_comment,
        ast::trailing_comment,
        ast::key_comment,
    ];
    for read in readers {
        let e = read(&tree, &[Seg::key("zz")]).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");

        assert!(
            read(&tree, &[Seg::key("a"), Seg::key("x")])
                .unwrap_err()
                .is_not_found()
        );

        assert!(
            read(&tree, &[Seg::key("b"), Index(9)])
                .unwrap_err()
                .is_not_found()
        );

        assert!(
            !read(&tree, &[Seg::key("t"), Seg::key("k")])
                .unwrap_err()
                .is_not_found()
        );

        assert_eq!(read(&tree, &[Seg::key("a")]).unwrap(), None);
    }
}
