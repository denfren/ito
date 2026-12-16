use crate::Seg::{self, Index};
use crate::edit;
use crate::{EditError, Value, parse};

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

#[test]
fn replace_value_keeps_everything_else() {
    let src = "# top\nname = \"x\"   # why\nversion  =  1\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("version")], "2", &Default::default())
    });
    assert_eq!(out, "# top\nname = \"x\"   # why\nversion  =  2\n");
}

#[test]
fn replace_value_in_section_and_dotted() {
    let src = "[a]\nb = 1\nc.d = 2\n";
    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("a"), Seg::key("c"), Seg::key("d")],
            "\"s\"",
            &Default::default(),
        )
    });
    assert_eq!(out, "[a]\nb = 1\nc.d = \"s\"\n");
}

#[test]
fn path_is_logical_not_textual() {
    let src = "a.b.c = 1\n";
    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("a"), Seg::key("b"), Seg::key("c")],
            "2",
            &Default::default(),
        )
    });
    assert_eq!(out, "a.b.c = 2\n");
    let src = "a = { b = { c = 1 } }\n";
    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("a"), Seg::key("b"), Seg::key("c")],
            "2",
            &Default::default(),
        )
    });
    assert_eq!(out, "a = { b = { c = 2 } }\n");
    let src = "[a.b]\nc = 1\n";
    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("a"), Seg::key("b"), Seg::key("c")],
            "2",
            &Default::default(),
        )
    });
    assert_eq!(out, "[a.b]\nc = 2\n");
}

#[test]
fn upsert_appends_to_the_right_section_with_neighbour_layout() {
    let src = "[a]\n  x = 1\n  y   =   2\n\n[b]\nz = 3\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("w")], "0", &Default::default())
    });
    assert_eq!(
        out,
        "[a]\n  x = 1\n  y   =   2\n  w   =   0\n\n[b]\nz = 3\n"
    );
}

#[test]
fn upsert_into_empty_section_and_root() {
    let out = apply("[a]\n[b]\nz = 3\n", |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("w")], "0", &Default::default())
    });
    assert_eq!(out, "[a]\nw = 0\n[b]\nz = 3\n");
    let out = apply("x = 1\n[b]\nz = 3\n", |t| {
        edit::set(t, &[Seg::key("y")], "2", &Default::default())
    });
    assert_eq!(out, "x = 1\ny = 2\n[b]\nz = 3\n");
    let out = apply("# header\n\n[b]\nz = 3\n", |t| {
        edit::set(t, &[Seg::key("y")], "2", &Default::default())
    });
    assert_eq!(out, "# header\n\ny = 2\n\n[b]\nz = 3\n");
    let out = apply("", |t| {
        edit::set(t, &[Seg::key("y")], "2", &Default::default())
    });
    assert_eq!(out, "y = 2\n");
}

#[test]
fn upsert_keeps_a_missing_final_newline_missing() {
    let out = apply("a = 1", |t| {
        edit::set(t, &[Seg::key("b")], "2", &Default::default())
    });
    assert_eq!(out, "a = 1\nb = 2");
}

#[test]
fn crlf_documents_stay_crlf() {
    let out = apply("[a]\r\nx = 1\r\n", |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("y")], "2", &Default::default())
    });
    assert_eq!(out, "[a]\r\nx = 1\r\ny = 2\r\n");
    let out = apply("[a]\r\nx = 1\r\n", |t| {
        edit::set(t, &[Seg::key("b"), Seg::key("y")], "2", &Default::default())
    });
    assert_eq!(out, "[a]\r\nx = 1\r\n\r\n[b]\r\ny = 2\r\n");
}

#[test]
fn upsert_creates_missing_tables_as_sections() {
    let src = "[a]\nx = 1\n\n[c]\nz = 1\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("b"), Seg::key("k")], "1", &Default::default())
    });
    assert_eq!(out, "[a]\nx = 1\n\n[c]\nz = 1\n\n[b]\nk = 1\n");

    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("a"), Seg::key("sub"), Seg::key("k")],
            "1",
            &Default::default(),
        )
    });
    assert_eq!(out, "[a]\nx = 1\n\n[a.sub]\nk = 1\n\n[c]\nz = 1\n");
}

#[test]
fn style_without_blank_lines_is_kept() {
    let out = apply("[a]\nx = 1\n[b]\ny = 1\n", |t| {
        edit::set(t, &[Seg::key("c"), Seg::key("k")], "1", &Default::default())
    });
    assert_eq!(out, "[a]\nx = 1\n[b]\ny = 1\n[c]\nk = 1\n");
}

#[test]
fn dotted_keys_are_extended_in_place() {
    let src = "a.b = 1\n\n[x]\ny = 1\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("c")], "2", &Default::default())
    });
    assert_eq!(out, "a.b = 1\na.c = 2\n\n[x]\ny = 1\n");
    let src = "[t]\nk.a = 1\nk.b = 2\nz = 0\n";
    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("t"), Seg::key("k"), Seg::key("c")],
            "3",
            &Default::default(),
        )
    });
    assert_eq!(out, "[t]\nk.a = 1\nk.b = 2\nk.c = 3\nz = 0\n");
}

#[test]
fn implicit_table_gets_its_own_section_before_its_children() {
    let src = "[a.b]\nx = 1\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("y")], "2", &Default::default())
    });
    assert_eq!(out, "[a]\ny = 2\n\n[a.b]\nx = 1\n");
}

#[test]
fn inline_table_and_array_edits() {
    let src = "a = { x = 1, y = 2 }\nb = [1, 2, 3]\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("z")], "3", &Default::default())
    });
    assert_eq!(out, "a = { x = 1, y = 2, z = 3 }\nb = [1, 2, 3]\n");
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("b"), Index(3)], "4", &Default::default())
    });
    assert_eq!(out, "a = { x = 1, y = 2 }\nb = [1, 2, 3, 4]\n");
    let out = apply(src, |t| {
        edit::insert_element(t, &[Seg::key("b")], "0", Some(0), &Default::default())
    });
    assert_eq!(out, "a = { x = 1, y = 2 }\nb = [0, 1, 2, 3]\n");
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("b"), Index(1)], "20", &Default::default())
    });
    assert_eq!(out, "a = { x = 1, y = 2 }\nb = [1, 20, 3]\n");
    let out = apply("a = {}\nb = []\n", |t| {
        edit::set(t, &[Seg::key("a"), Seg::key("k")], "1", &Default::default())?;
        edit::insert_element(t, &[Seg::key("b")], "1", Some(0), &Default::default())
    });
    assert_eq!(out, "a = { k = 1 }\nb = [1]\n");
}

#[test]
fn multiline_array_layout_is_copied() {
    let src = "a = [\n  1,\n  2, # two\n]\n";
    let out = apply(src, |t| {
        edit::insert_element(t, &[Seg::key("a")], "3", Some(2), &Default::default())
    });
    assert_eq!(out, "a = [\n  1,\n  2, # two\n  3,\n]\n");
}

#[test]
fn nested_missing_tables_inside_inline_table() {
    let out = apply("a = { x = 1 }\n", |t| {
        edit::set(
            t,
            &[Seg::key("a"), Seg::key("b"), Seg::key("c")],
            "2",
            &Default::default(),
        )
    });
    assert_eq!(out, "a = { x = 1, b = { c = 2 } }\n");
}

#[test]
fn remove_key_with_comment_lines_above() {
    let src = "# keep\n\n# about x\n# more\nx = 1  # trailing\ny = 2\n";
    let out = apply(src, |t| edit::remove(t, &[Seg::key("x")]));
    assert_eq!(out, "# keep\n\ny = 2\n");
}

#[test]
fn remove_table_removes_all_its_parts() {
    let src = "top = 1\n\n# the a table\n[a]\nx = 1\n\n[a.sub]\ny = 1\n\n[b]\nz = 1\n";
    let out = apply(src, |t| edit::remove(t, &[Seg::key("a")]));
    assert_eq!(out, "top = 1\n\n[b]\nz = 1\n");
}

#[test]
fn remove_last_table_takes_the_blank_line_before_it() {
    let out = apply("[a]\nx = 1\n\n[b]\ny = 1\n", |t| {
        edit::remove(t, &[Seg::key("b")])
    });
    assert_eq!(out, "[a]\nx = 1\n");
}

#[test]
fn remove_dotted_prefix() {
    let src = "a.b.c = 1\na.b.d = 2\na.e = 3\nz = 0\n";
    let out = apply(src, |t| edit::remove(t, &[Seg::key("a"), Seg::key("b")]));
    assert_eq!(out, "a.e = 3\nz = 0\n");
}

#[test]
fn remove_inline_members_and_elements() {
    let out = apply("a = { x = 1, y = 2, z = 3 }\n", |t| {
        edit::remove(t, &[Seg::key("a"), Seg::key("y")])
    });
    assert_eq!(out, "a = { x = 1, z = 3 }\n");
    let out = apply("a = { x = 1, y = 2, z = 3 }\n", |t| {
        edit::remove(t, &[Seg::key("a"), Seg::key("z")])
    });
    assert_eq!(out, "a = { x = 1, y = 2 }\n");
    let out = apply("a = [1, 2, 3]\n", |t| {
        edit::remove(t, &[Seg::key("a"), Index(0)])
    });
    assert_eq!(out, "a = [2, 3]\n");
    let out = apply("a = [1]\n", |t| edit::remove(t, &[Seg::key("a"), Index(0)]));
    assert_eq!(out, "a = []\n");
    let out = apply("a = [\n  1,\n  2,\n  3,\n]\n", |t| {
        edit::remove(t, &[Seg::key("a"), Index(1)])
    });
    assert_eq!(out, "a = [\n  1,\n  3,\n]\n");
}

#[test]
fn array_of_tables_ordering() {
    let src = "[[p]]\nn = 1\n\n[p.sub]\nk = 1\n\n[[p]]\nn = 2\n\n[other]\nz = 1\n";

    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("p"), Index(0), Seg::key("m")],
            "9",
            &Default::default(),
        )
    });
    assert_eq!(
        out,
        "[[p]]\nn = 1\nm = 9\n\n[p.sub]\nk = 1\n\n[[p]]\nn = 2\n\n[other]\nz = 1\n"
    );

    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("p"), Index(0), Seg::key("new"), Seg::key("k")],
            "1",
            &Default::default(),
        )
    });
    assert_eq!(
        out,
        "[[p]]\nn = 1\n\n[p.sub]\nk = 1\n\n[p.new]\nk = 1\n\n[[p]]\nn = 2\n\n[other]\nz = 1\n"
    );

    let out = apply(src, |t| {
        edit::set(
            t,
            &[Seg::key("p"), Index(0), Seg::key("sub"), Seg::key("k")],
            "5",
            &Default::default(),
        )
    });
    assert_eq!(
        out,
        "[[p]]\nn = 1\n\n[p.sub]\nk = 5\n\n[[p]]\nn = 2\n\n[other]\nz = 1\n"
    );

    let out = apply(src, |t| edit::remove(t, &[Seg::key("p"), Index(0)]));
    assert_eq!(out, "[[p]]\nn = 2\n\n[other]\nz = 1\n");
}

#[test]
fn array_of_tables_insert_element() {
    let src = "[[p]]\nn = 1\n\n[[p]]\nn = 2\n\n[o]\nz = 1\n";
    let mut elem = crate::Table::new();
    elem.insert("n", 3.into());
    let v = Value::Table(elem);
    let out = apply(src, |t| {
        edit::insert_element(t, &[Seg::key("p")], &v, Some(2), &Default::default())
    });
    assert_eq!(
        out,
        "[[p]]\nn = 1\n\n[[p]]\nn = 2\n\n[[p]]\nn = 3\n\n[o]\nz = 1\n"
    );
    let out = apply(src, |t| {
        edit::insert_element(t, &[Seg::key("p")], &v, Some(1), &Default::default())
    });
    assert_eq!(
        out,
        "[[p]]\nn = 1\n\n[[p]]\nn = 3\n\n[[p]]\nn = 2\n\n[o]\nz = 1\n"
    );
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("p"), Index(2)], &v, &Default::default())
    });
    assert_eq!(
        out,
        "[[p]]\nn = 1\n\n[[p]]\nn = 2\n\n[[p]]\nn = 3\n\n[o]\nz = 1\n"
    );
}

#[test]
fn set_value_table_becomes_sections() {
    let mut inner = crate::Table::new();
    inner.insert("k", 1.into());
    inner.insert("s", "x".into());
    let v = Value::Table(inner);
    let out = apply("a = 1\n", |t| {
        edit::set(t, &[Seg::key("tbl")], &v, &Default::default())
    });
    assert_eq!(out, "a = 1\n\n[tbl]\nk = 1\ns = \"x\"\n");
}

#[test]
fn comments_survive() {
    let src = "# a\n[t] # b\n# c\nx = 1 # d\n\n# e\n[u]\n";
    let out = apply(src, |t| {
        edit::set(t, &[Seg::key("t"), Seg::key("x")], "2", &Default::default())
    });
    assert_eq!(out, "# a\n[t] # b\n# c\nx = 2 # d\n\n# e\n[u]\n");
}

#[test]
fn refusals() {
    let src = "a = 1\n[t]\nx = 1\n";

    assert!(matches!(
        refused(src, |t| edit::set(t, &[], "1", &Default::default())),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        refused(src, |t| edit::set(
            t,
            &[Seg::key("a"), Seg::key("b")],
            "1",
            &Default::default()
        )),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        refused(src, |t| edit::remove(t, &[Seg::key("zzz")])),
        EditError::NotFound(_)
    ));
    assert!(matches!(
        refused(src, |t| edit::remove(t, &[])),
        EditError::RemoveRoot
    ));
    assert!(matches!(
        refused(src, |t| edit::set(
            t,
            &[Seg::key("q")],
            "1 2",
            &Default::default()
        )),
        EditError::InvalidInput(_)
    ));
    assert!(matches!(
        refused(src, |t| edit::set(
            t,
            &[Seg::key("q")],
            "{ a = 1, a = 2 }",
            &Default::default()
        )),
        EditError::InvalidInput(_)
    ));
    assert!(matches!(
        refused(src, |t| edit::insert_member(
            t,
            &[Seg::key("t")],
            "x",
            "2",
            None,
            &Default::default()
        )),
        EditError::KeyExists(_)
    ));
    assert!(matches!(
        refused(src, |t| edit::insert_element(
            t,
            &[Seg::key("a")],
            "2",
            Some(0),
            &Default::default()
        )),
        EditError::WrongKind(_)
    ));
}

#[test]
fn duplicate_keys_are_ambiguous() {
    let src = "a = 1\na = 2\n";
    assert!(matches!(
        refused(src, |t| edit::set(
            t,
            &[Seg::key("a")],
            "3",
            &Default::default()
        )),
        EditError::AmbiguousKey(_)
    ));
}

#[test]
fn quoted_keys() {
    let out = apply("\"a b\" = 1\n", |t| {
        edit::set(t, &[Seg::key("a b")], "2", &Default::default())
    });
    assert_eq!(out, "\"a b\" = 2\n");
    let out = apply("x = 1\n", |t| {
        edit::set(t, &[Seg::key("a b.c")], "2", &Default::default())
    });
    assert_eq!(out, "x = 1\n\"a b.c\" = 2\n");
}

#[test]
fn ast_get_and_value_from_node() {
    let tree = parse("[a]\nb = [1, { c = \"x\" }]\n[[t]]\nn = 1\n[[t]]\nn = 2\n").unwrap();
    let node = crate::ast::get(
        &tree,
        &[Seg::key("a"), Seg::key("b"), Index(1), Seg::key("c")],
    )
    .unwrap()
    .unwrap();
    assert_eq!(Value::from_node(&node).unwrap(), Value::from("x"));
    let node = crate::ast::get(&tree, &[Seg::key("t"), Index(1), Seg::key("n")])
        .unwrap()
        .unwrap();
    assert_eq!(Value::from_node(&node).unwrap().as_i64(), Some(2));

    assert!(crate::ast::get(&tree, &[Seg::key("a")]).unwrap().is_none());
    assert!(crate::ast::get(&tree, &[Seg::key("zz")]).unwrap().is_none());
}

mod corpus {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    enum PS {
        K(String),
        I(usize),
    }

    fn segs(p: &[PS]) -> Vec<Seg<'_>> {
        p.iter()
            .map(|s| match s {
                PS::K(k) => Seg::key(k),
                PS::I(i) => Seg::Index(*i),
            })
            .collect()
    }

    fn walk(v: &Value, path: &mut Vec<PS>, out: &mut Vec<(Vec<PS>, Value)>) {
        if !path.is_empty() {
            out.push((path.clone(), v.clone()));
        }
        match v {
            Value::Table(t) => {
                for (k, c) in t.iter() {
                    path.push(PS::K(k.to_string()));
                    walk(c, path, out);
                    path.pop();
                }
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    path.push(PS::I(i));
                    walk(c, path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }

    #[test]
    fn edits_on_every_corpus_document_leave_everything_else_alone() {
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
            walk(&model, &mut Vec::new(), &mut all);
            for (path, held) in all.iter().take(60) {
                let mut t = tree.clone();
                match edit::remove(&mut t, &segs(path)) {
                    Ok(()) => {
                        ops += 1;
                        let after = Value::from_tree(&t).unwrap_or_else(|e| {
                            panic!("{}: remove {path:?}: {e}\n{}", c.id, t.emit())
                        });
                        let shifts = matches!(path.last(), Some(PS::I(_)));
                        for (q, v) in &all {
                            let related = q.starts_with(path) || path.starts_with(q);
                            if related || shifts {
                                continue;
                            }
                            assert_eq!(
                                after.get_path(&segs(q)),
                                Some(v),
                                "{}: remove {path:?} changed {q:?}\n{}",
                                c.id,
                                t.emit()
                            );
                        }
                        if !shifts {
                            assert!(
                                after.get_path(&segs(path)).is_none(),
                                "{}: remove {path:?} left it\n{}",
                                c.id,
                                t.emit()
                            );
                        }
                    }
                    Err(EditError::Internal(crate::Internal { message: m, .. })) => {
                        panic!("{}: remove {path:?}: internal: {m}", c.id)
                    }
                    Err(_) => {}
                }

                if matches!(held, Value::Table(_)) {
                    let mut t = tree.clone();
                    let mut np = path.clone();
                    np.push(PS::K("zz new".into()));
                    edit::set(&mut t, &segs(&np), "1", &Default::default())
                        .unwrap_or_else(|e| panic!("{}: add {np:?}: {e}", c.id));
                    ops += 1;
                    let after = Value::from_tree(&t).unwrap();
                    assert_eq!(
                        after.get_path(&segs(&np)),
                        Some(&Value::from(1)),
                        "{}: {np:?}\n{}",
                        c.id,
                        t.emit()
                    );
                    for (q, v) in &all {
                        if !path.starts_with(q) {
                            assert_eq!(
                                after.get_path(&segs(q)),
                                Some(v),
                                "{}: add {np:?} changed {q:?}",
                                c.id
                            );
                        }
                    }
                }

                if !matches!(held, Value::Table(_) | Value::Array(_)) {
                    let mut t = tree.clone();
                    edit::set(&mut t, &segs(path), "\"new\"", &Default::default())
                        .unwrap_or_else(|e| panic!("{}: set {path:?}: {e}", c.id));
                    ops += 1;
                    let after = Value::from_tree(&t).unwrap();
                    assert_eq!(
                        after.get_path(&segs(path)),
                        Some(&Value::from("new")),
                        "{}",
                        c.id
                    );
                    for (q, v) in &all {
                        if q != path && !path.starts_with(q) {
                            assert_eq!(
                                after.get_path(&segs(q)),
                                Some(v),
                                "{}: set {path:?} changed {q:?}",
                                c.id
                            );
                        }
                    }
                }
            }
        }
        assert!(ops > 1000, "only {ops} edits tried");
    }
}
