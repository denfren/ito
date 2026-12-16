use crate::edit::{self, SortOrder, TableStyle};
use crate::{
    EditError, KeyBuf,
    Seg::{self, Index},
    SegBuf, Value, ast, parse, parse_recover,
};

fn tree(s: &str) -> crate::SyntaxTree {
    parse(s).unwrap()
}

fn edited(src: &str, f: impl FnOnce(&mut crate::SyntaxTree) -> Result<(), EditError>) -> String {
    let mut t = tree(src);
    f(&mut t).unwrap();
    let out = t.emit();
    Value::parse(&out).unwrap_or_else(|e| panic!("{out:?} does not decode: {e}"));
    out
}

#[test]
fn insert_after_a_last_element_with_a_comment_keeps_the_comment() {
    let src = "a = [\n  1, # one\n  2 # two\n]\n";
    let out = edited(src, |t| {
        edit::insert_element(t, &[Seg::key("a")], "3", Some(2), &Default::default())
    });
    assert_eq!(out, "a = [\n  1, # one\n  2, # two\n  3\n]\n");
    let t = tree(&out);
    assert_eq!(
        ast::trailing_comment(&t, &[Seg::key("a"), Index(1)])
            .unwrap()
            .as_deref(),
        Some("two")
    );
    assert_eq!(
        ast::trailing_comment(&t, &[Seg::key("a"), Index(2)]).unwrap(),
        None
    );
}

#[test]
fn insert_after_a_last_element_with_comma_and_comment() {
    let src = "a = [\n  1, # one\n  2, # two\n]\n";
    let out = edited(src, |t| {
        edit::insert_element(t, &[Seg::key("a")], "3", Some(2), &Default::default())
    });
    assert_eq!(out, "a = [\n  1, # one\n  2, # two\n  3,\n]\n");
}

#[test]
fn insert_into_a_multiline_inline_table_after_a_commented_member() {
    let src = "t = {\n  a = 1, # A\n  b = 2, # B\n}\n";
    let out = edited(src, |t| {
        edit::insert_member(t, &[Seg::key("t")], "c", "3", None, &Default::default())
    });
    assert_eq!(out, "t = {\n  a = 1, # A\n  b = 2, # B\n  c = 3,\n}\n");
    let src = "t = {\n  a = 1, # A\n  b = 2 # B\n}\n";
    let out = edited(src, |t| {
        edit::insert_member(t, &[Seg::key("t")], "c", "3", None, &Default::default())
    });
    assert_eq!(out, "t = {\n  a = 1, # A\n  b = 2, # B\n  c = 3\n}\n");
}

#[test]
fn insert_before_an_element_with_a_leading_comment_goes_above_the_comment() {
    let src = "a = [\n  # one\n  1,\n  2,\n]\n";
    let out = edited(src, |t| {
        edit::insert_element(t, &[Seg::key("a")], "0", Some(0), &Default::default())
    });
    assert_eq!(out, "a = [\n  0,\n  # one\n  1,\n  2,\n]\n");
}

#[test]
fn move_element_carries_comments() {
    let src = "a = [\n  1, # one\n  2, # two\n]\n";
    let out = edited(src, |t| {
        edit::move_element(t, &[Seg::key("a"), Index(1)], 0)
    });
    assert_eq!(out, "a = [\n  2, # two\n  1, # one\n]\n");
    let src = "a = [\n  # one\n  1,\n  # two\n  2,\n]\n";
    let out = edited(src, |t| {
        edit::move_element(t, &[Seg::key("a"), Index(1)], 0)
    });
    assert_eq!(out, "a = [\n  # two\n  2,\n  # one\n  1,\n]\n");
}

#[test]
fn move_element_with_a_comment_on_only_one_side() {
    let src = "a = [\n  1,\n  2, # two\n  3,\n]\n";
    let out = edited(src, |t| {
        edit::move_element(t, &[Seg::key("a"), Index(1)], 0)
    });
    assert_eq!(out, "a = [\n  2, # two\n  1,\n  3,\n]\n");
    let out = edited(&out, |t| {
        edit::move_element(t, &[Seg::key("a"), Index(0)], 2)
    });
    assert_eq!(out, "a = [\n  1,\n  3,\n  2, # two\n]\n");

    let src = "a = [\n  1, # one\n  2 # two\n]\n";
    let out = edited(src, |t| {
        edit::move_element(t, &[Seg::key("a"), Index(0)], 1)
    });
    assert_eq!(out, "a = [\n  2, # two\n  1 # one\n]\n");
}

#[test]
fn reordering_inline_table_members_carries_comments() {
    let src = "t = {\n  b = 2, # B\n  a = 1, # A\n}\n";
    let out = edited(src, |t| {
        edit::sort_members(t, &[Seg::key("t")], SortOrder::Ascending)
    });
    assert_eq!(out, "t = {\n  a = 1, # A\n  b = 2, # B\n}\n");
    let out = edited(src, |t| {
        edit::move_member(t, &[Seg::key("t"), Seg::key("a")], 0)
    });
    assert_eq!(out, "t = {\n  a = 1, # A\n  b = 2, # B\n}\n");
}

#[test]
fn set_value_on_dotted_keys_keeps_them_dotted_and_in_place() {
    let out = edited("a.x = 1\nb = 2\n", |t| {
        edit::set(
            t,
            &[Seg::key("a")],
            &Value::parse("z = 3").unwrap(),
            &Default::default(),
        )
    });
    assert_eq!(out, "a.z = 3\nb = 2\n");
}

#[test]
fn set_value_on_a_section_adds_no_blank_line() {
    let out = edited("[a]\nx = 1\n[b]\ny = 2\n", |t| {
        edit::set(
            t,
            &[Seg::key("a")],
            &Value::parse("z = 3").unwrap(),
            &Default::default(),
        )
    });
    assert_eq!(out, "[a]\nz = 3\n[b]\ny = 2\n");
    let out = edited("[a]\r\nx = 1\r\n", |t| {
        edit::set(
            t,
            &[Seg::key("a")],
            &Value::parse("z = 3").unwrap(),
            &Default::default(),
        )
    });
    assert_eq!(out, "[a]\r\nz = 3\r\n");
}

#[test]
fn set_text_on_an_array_of_tables_element_says_why() {
    let mut t = tree("[[a]]\nx=1\n");

    edit::set(
        &mut t,
        &[Seg::key("a"), Index(0)],
        "{ y = 2 }",
        &Default::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "[[a]]\ny = 2\n");

    let e = edit::set(&mut t, &[Seg::key("a"), Index(0)], "2", &Default::default()).unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");
    assert_eq!(t.emit(), "[[a]]\ny = 2\n");
}

#[test]
fn set_value_on_the_only_array_of_tables_element() {
    let out = edited("[[a]]\nx=1\n", |t| {
        edit::set(
            t,
            &[Seg::key("a"), Index(0)],
            &Value::parse("y = 2").unwrap(),
            &Default::default(),
        )
    });
    assert_eq!(out, "[[a]]\ny = 2\n");
    let out = edited("[[a]]\nx = 1\n\n[[a]]\nx = 2\n", |t| {
        edit::set(
            t,
            &[Seg::key("a"), Index(1)],
            &Value::parse("y = 2").unwrap(),
            &Default::default(),
        )
    });
    assert_eq!(out, "[[a]]\nx = 1\n\n[[a]]\ny = 2\n");
}

#[test]
fn insert_at_the_top_of_a_file_with_a_bom() {
    let out = edited("\u{feff}a = 1\n", |t| {
        edit::insert_member(t, &[], "b", "2", Some(0), &Default::default())
    });
    assert_eq!(out, "\u{feff}b = 2\na = 1\n");
    let out = edited("\u{feff}[a]\nx = 1\n", |t| {
        edit::insert_member(t, &[], "b", "2", Some(0), &Default::default())
    });
    assert_eq!(out, "\u{feff}b = 2\n\n[a]\nx = 1\n");
}

#[test]
fn comment_the_first_entry_of_a_file_with_a_bom() {
    let out = edited("\u{feff}a = 1\n", |t| {
        edit::set_leading_comment(t, &[Seg::key("a")], "x")
    });
    assert_eq!(out, "\u{feff}# x\na = 1\n");
    let t = tree(&out);
    assert_eq!(
        ast::leading_comment(&t, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("x")
    );
    let out = edited(&out, |t| edit::remove_leading_comment(t, &[Seg::key("a")]));
    assert_eq!(out, "\u{feff}a = 1\n");
}

#[test]
fn restyle_the_last_table_of_a_crlf_document() {
    let out = edited("[a]\r\nx = 1\r\n", |t| {
        edit::restyle(t, &[Seg::key("a")], TableStyle::Inline, &Default::default())
    });
    assert_eq!(out, "a = { x = 1 }\r\n");
    let out = edited("[a]\r\nx = 1\r\n", |t| {
        edit::restyle(t, &[Seg::key("a")], TableStyle::Dotted, &Default::default())
    });
    assert_eq!(out, "a.x = 1\r\n");
    let out = edited("a = { x = 1 }\r\n", |t| {
        edit::restyle(
            t,
            &[Seg::key("a")],
            TableStyle::Section,
            &Default::default(),
        )
    });
    assert_eq!(out, "[a]\r\nx = 1\r\n");
}

#[test]
fn set_replaces_a_broken_entry_instead_of_duplicating_it() {
    let (mut t, errs) = parse_recover("a = 1\nb = 0xZZ\nc = 3\n");
    assert_eq!(errs.len(), 1);
    edit::set(&mut t, &[Seg::key("b")], "2", &Default::default()).unwrap();
    assert_eq!(t.emit(), "a = 1\nb = 2\nc = 3\n");
    Value::parse(&t.emit()).unwrap();
}

#[test]
fn set_replaces_a_broken_entry_in_a_section() {
    let (mut t, _) = parse_recover("[s]\nx = 1\nb = = 5\n");
    edit::set(
        &mut t,
        &[Seg::key("s"), Seg::key("b")],
        "2",
        &Default::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "[s]\nx = 1\nb = 2\n");
}

#[test]
fn remove_deletes_a_broken_entry() {
    let (mut t, _) = parse_recover("a = 1\nb = = \nc = 3\n");
    edit::remove(&mut t, &[Seg::key("b")]).unwrap();
    assert_eq!(t.emit(), "a = 1\nc = 3\n");
    Value::parse(&t.emit()).unwrap();
}

#[test]
fn insert_member_refuses_the_key_of_a_broken_entry() {
    let (mut t, _) = parse_recover("a = 1\nb = 0xZZ\n");
    let e = edit::insert_member(&mut t, &[], "b", "2", None, &Default::default()).unwrap_err();
    assert!(matches!(e, EditError::KeyExists(_)), "{e:?}");
}

#[test]
fn index_out_of_range_names_the_array() {
    let mut t = tree("a = [1]\n");
    for e in [
        edit::set(
            &mut t.clone(),
            &[Seg::key("a"), Index(3)],
            "2",
            &Default::default(),
        )
        .unwrap_err(),
        edit::insert_element(&mut t, &[Seg::key("a")], "2", Some(5), &Default::default())
            .unwrap_err(),
    ] {
        match e {
            EditError::IndexOutOfRange(e) => {
                assert_eq!(e.path, vec![SegBuf::from("a")]);
                assert_eq!(e.len, 1);
            }
            e => panic!("{e:?}"),
        }
    }
}

#[test]
fn ast_get_tells_an_ambiguous_path_from_a_missing_one() {
    let t = tree("a = 1\na = 2\nc = { x = 1, x = 2 }\n");
    match ast::get(&t, &[Seg::key("a")]) {
        Err(ast::KeyError::Ambiguous(e)) => {
            assert_eq!(e.key, KeyBuf::from("a"));
            assert_eq!(
                (
                    e.first.offset().map(u32::from),
                    e.second.offset().map(u32::from)
                ),
                (Some(0), Some(6))
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        ast::get(&t, &[Seg::key("c"), Seg::key("x")]),
        Err(ast::KeyError::Ambiguous(_))
    ));
    assert!(ast::get(&t, &[Seg::key("zz")]).unwrap().is_none());
}

#[test]
fn errors_have_an_offset_and_a_text_range() {
    let src = "a = 1\nbb = 2\nbb = 3\n";
    let e = Value::from_tree(&tree(src)).unwrap_err();
    assert_eq!(u32::from(e.offset), 13);
    assert_eq!(&src[e.text_range().unwrap()], "bb");
    assert_eq!(e.line_col(src), (3, 0));
    let src = "a = 0xZZ\n";
    let e = parse(src).unwrap_err();
    assert_eq!(&src[e.text_range(src)], "0xZZ");
}

fn marks(t: &crate::SyntaxTree, n: usize) -> Vec<(String, Option<String>, Option<String>)> {
    let v = Value::from_tree(t).unwrap();
    (0..n)
        .map(|i| {
            let p = [Seg::key("a"), Index(i)];
            (
                v.get_path(&p).unwrap().to_inline_string(),
                ast::leading_comment(t, &p).unwrap(),
                ast::trailing_comment(t, &p).unwrap(),
            )
        })
        .collect()
}

fn array_doc(n: usize, lead: u32, trail: u32, last_comma: bool) -> String {
    let mut s = String::from("a = [\n");
    for i in 0..n {
        if lead >> i & 1 == 1 {
            s.push_str(&format!("  # lead {i}\n"));
        }
        s.push_str(&format!("  {i}"));
        if i + 1 < n || last_comma {
            s.push(',');
        }
        if trail >> i & 1 == 1 {
            s.push_str(&format!(" # trail {i}"));
        }
        s.push('\n');
    }
    s.push_str("]\n");
    s
}

#[test]
fn comments_stay_with_their_elements_through_moves_and_inserts() {
    let mut checked = 0;
    for n in 1..=3usize {
        for lead in 0..1u32 << n {
            for trail in 0..1u32 << n {
                for last_comma in [false, true] {
                    let src = array_doc(n, lead, trail, last_comma);
                    let t = tree(&src);
                    let before = marks(&t, n);
                    for from in 0..n {
                        for to in 0..n {
                            let mut m = t.clone();
                            edit::move_element(&mut m, &[Seg::key("a"), Index(from)], to)
                                .unwrap_or_else(|e| panic!("{src:?} {from}->{to}: {e}"));
                            let mut expect = before.clone();
                            let item = expect.remove(from);
                            expect.insert(to, item);
                            assert_eq!(marks(&m, n), expect, "{src:?} {from}->{to}\n{}", m.emit());
                        }
                    }
                    for at in 0..=n {
                        let mut m = t.clone();
                        edit::insert_element(
                            &mut m,
                            &[Seg::key("a")],
                            "9",
                            Some(at),
                            &Default::default(),
                        )
                        .unwrap_or_else(|e| panic!("{src:?} insert {at}: {e}"));
                        let all = marks(&m, n + 1);
                        let mut expect = before.clone();
                        expect.insert(at, ("9".into(), None, None));
                        assert_eq!(all, expect, "{src:?} insert {at}\n{}", m.emit());
                    }
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 100);
}
