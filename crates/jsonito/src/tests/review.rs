use crate::ast::AstNode;
use crate::debug::dump;
use crate::{
    CommentErrorKind, CommentSlot, ParseOptions, Seg, SyntaxTree, Value, ast, edit, parse,
    parse_recover, parse_with,
};

fn multi() -> ParseOptions {
    ParseOptions::default().with_multiple_documents(true)
}

fn assert_canonical(tree: &SyntaxTree, multiple: bool) {
    let text = tree.emit();
    let (again, _) = crate::parse_recover_with(
        &text,
        &ParseOptions::default().with_multiple_documents(multiple),
    );
    assert_eq!(
        dump(tree),
        dump(&again),
        "tree disagrees with its text {text:?}"
    );
}

fn object_keys(tree: &SyntaxTree) -> Vec<String> {
    Value::from_tree(tree)
        .unwrap()
        .as_object()
        .expect("an object")
        .iter()
        .map(|(k, _)| k.clone())
        .collect()
}

#[test]
fn move_with_trailing_line_comment_into_last_slot() {
    let mut t = parse("[1, // one\n 2]").unwrap();
    edit::move_element(&mut t, &[Seg::Index(0)], 1).unwrap();
    assert_eq!(t.emit(), "[2,\n 1 // one\n]");
    assert_eq!(Value::from_tree(&t).unwrap().to_compact(), "[2,1]");
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::Index(1)], CommentSlot::Trailing).unwrap(),
        "one"
    );

    let mut t = parse("{\"b\": 1, // one\n \"a\": 2}").unwrap();
    edit::sort_members(&mut t, &[], crate::edit::SortOrder::Ascending).unwrap();
    assert_eq!(t.emit(), "{\"a\": 2,\n \"b\": 1 // one\n}");
    assert_eq!(object_keys(&t), ["a", "b"]);
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::key("b")], CommentSlot::Trailing).unwrap(),
        "one"
    );

    let mut t = parse("[1, 2 // two\n]").unwrap();
    edit::move_element(&mut t, &[Seg::Index(1)], 0).unwrap();
    assert_eq!(t.emit(), "[2, // two\n 1\n]");
    assert_eq!(Value::from_tree(&t).unwrap().to_compact(), "[2,1]");
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::Index(0)], CommentSlot::Trailing).unwrap(),
        "two"
    );
}

#[test]
fn every_move_of_mixed_layout_is_valid() {
    let src = "{\"a\": 1, // one\n \"b\": 2, // two\n \"c\": 3}";
    let keys = ["a", "b", "c"];
    for from in 0..3 {
        for to in 0..3 {
            let mut t = parse(src).unwrap();
            edit::move_member(&mut t, &[Seg::Index(from)], to).unwrap();
            let mut want: Vec<&str> = keys.to_vec();
            let moved = want.remove(from);
            want.insert(to, moved);
            assert_eq!(object_keys(&t), want, "move {from}->{to}");
            let value = Value::from_tree(&t).unwrap();
            for (key, n) in [("a", 1), ("b", 2), ("c", 3)] {
                assert_eq!(
                    value.get(key).unwrap().unwrap().as_i64(),
                    Some(n),
                    "move {from}->{to} kept {key}"
                );
            }
            assert_eq!(
                crate::tests::common::comment(&t, &[Seg::key("a")], CommentSlot::Trailing).unwrap(),
                "one"
            );
            assert_eq!(
                crate::tests::common::comment(&t, &[Seg::key("b")], CommentSlot::Trailing).unwrap(),
                "two"
            );
        }
    }
    let mut t = parse(src).unwrap();
    edit::sort_members_by(&mut t, &[], |a, b| b.cmp(a)).unwrap();
    assert_eq!(object_keys(&t), ["c", "b", "a"]);
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::key("a")], CommentSlot::Trailing).unwrap(),
        "one"
    );
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::key("b")], CommentSlot::Trailing).unwrap(),
        "two"
    );
}

#[test]
fn move_past_block_comment_before_own_line_item() {
    let mut t = parse("[\n  // lead\n  1,\n  /* b */ 2\n]").unwrap();
    edit::move_element(&mut t, &[Seg::Index(1)], 0).unwrap();
    assert_eq!(Value::from_tree(&t).unwrap().to_compact(), "[2,1]");

    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::Index(1)], CommentSlot::Leading).unwrap(),
        "lead"
    );
    let text = t.emit();
    assert!(text.contains("\n  1"), "indentation kept: {text:?}");
}

#[test]
fn sort_members_with_block_comment_keeps_layout() {
    let src = "{\n  // lead a\n  \"b\": 1, // trail b\n  /* block */ \"a\": [1]\n}";
    let mut t = parse(src).unwrap();
    edit::sort_members(&mut t, &[], crate::edit::SortOrder::Ascending).unwrap();
    assert_eq!(object_keys(&t), ["a", "b"]);
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::key("b")], CommentSlot::Leading).unwrap(),
        "lead a"
    );
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::key("b")], CommentSlot::Trailing).unwrap(),
        "trail b"
    );
}

#[test]
fn recovered_tree_stays_canonical_after_edit() {
    let (mut t, _) = parse_recover("{\"a\": [1, 2");
    let err =
        edit::insert_member(&mut t, &[], "nk", "[1,2]", None, &Default::default()).unwrap_err();
    assert!(matches!(err, crate::EditError::Unrepresentable(_)), "{err}");
    assert_eq!(t.emit(), "{\"a\": [1, 2");

    edit::insert_element(&mut t, &[Seg::key("a")], "[3]", None, &Default::default()).unwrap();
    assert_eq!(t.emit(), "{\"a\": [1, 2, [3]");
    assert!(
        t.emit().starts_with("{\"a\": [1, 2"),
        "only appended: {:?}",
        t.emit()
    );
    let inserted = ast::get(&t, &[Seg::key("a"), Seg::Index(2)])
        .unwrap()
        .unwrap();
    assert_eq!(inserted.syntax().text().to_string(), "[3]");

    let r = edit::set(&mut t, &[Seg::key("nk")], "4", &Default::default());
    assert!(!matches!(r, Err(crate::EditError::Internal(_))), "{r:?}");
}

#[test]
fn comment_write_on_recovered_tree_is_canonical() {
    let (mut t, _) = parse_recover("{\"a\": 1} junk");
    let r = crate::tests::common::set_comment(&mut t, &[], CommentSlot::Trailing, "hello");
    assert_eq!(r, Ok(()));
    let text = t.emit();
    assert_eq!(text, "{\"a\": 1} // hellojunk");
    assert!(text.starts_with("{\"a\": 1} // hello") && text.ends_with("junk"));
    assert_eq!(
        crate::tests::common::comment(&t, &[], CommentSlot::Trailing).unwrap(),
        "hellojunk"
    );
}

fn is_no_position(e: &crate::EditError) -> bool {
    matches!(
        e,
        crate::EditError::Comment(c) if matches!(c.kind, CommentErrorKind::NoSlot { .. })
    )
}

#[test]
fn leading_comment_on_same_line_document_is_refused() {
    for src in ["1 2", "[1][2]", "\"a\"\"b\""] {
        let mut t = parse_with(src, &multi()).unwrap();
        let before = t.emit();
        let e = crate::tests::common::set_comment(
            &mut t,
            &[Seg::Document(1)],
            CommentSlot::Leading,
            "hello",
        )
        .unwrap_err();
        assert!(is_no_position(&e), "{src}: {e:?}");
        assert_eq!(t.emit(), before);

        let e = crate::tests::common::set_comment(
            &mut t,
            &[Seg::Document(0)],
            CommentSlot::Trailing,
            "hello",
        )
        .unwrap_err();
        assert!(is_no_position(&e), "{src}: {e:?}");
        assert_eq!(
            crate::tests::common::comment(&t, &[Seg::Document(0)], CommentSlot::Trailing).unwrap(),
            ""
        );
    }
}

#[test]
fn clearing_a_missing_comment_changes_nothing_in_streams() {
    let mut t = parse_with("1 2", &multi()).unwrap();
    crate::tests::common::remove_comment(&mut t, &[Seg::Document(0)], CommentSlot::Trailing)
        .unwrap();
    assert_eq!(t.emit(), "1 2");
}

#[test]
fn leading_comment_on_second_line_document_works() {
    let mut t = parse_with("1\n2\n", &multi()).unwrap();
    crate::tests::common::set_comment(&mut t, &[Seg::Document(1)], CommentSlot::Leading, "c")
        .unwrap();
    assert_eq!(t.emit(), "1\n// c\n2\n");
    assert_canonical(&t, true);
    assert_eq!(
        crate::tests::common::comment(&t, &[Seg::Document(1)], CommentSlot::Leading).unwrap(),
        "c"
    );
}

#[test]
fn remove_comment_without_comment_keeps_bytes() {
    let mut t = parse("[\n  1,   \n  2\n]").unwrap();
    crate::tests::common::remove_comment(&mut t, &[Seg::Index(0)], CommentSlot::Trailing).unwrap();
    assert_eq!(t.emit(), "[\n  1,   \n  2\n]");
    let mut t = parse("{\"a\":   \n  1}").unwrap();
    crate::tests::common::remove_comment(&mut t, &[Seg::key("a")], CommentSlot::Key).unwrap();
    assert_eq!(t.emit(), "{\"a\":   \n  1}");
}

#[test]
fn leading_comment_with_any_line_break_is_split() {
    for text in ["a\r\nb", "a\nb"] {
        let mut t = parse("[\n  1\n]").unwrap();
        crate::tests::common::set_comment(&mut t, &[Seg::Index(0)], CommentSlot::Leading, text)
            .unwrap();
        assert_eq!(
            crate::tests::common::comment(&t, &[Seg::Index(0)], CommentSlot::Leading).unwrap(),
            "a\nb",
            "{text:?}"
        );
    }
}

#[test]
fn a_path_means_the_same_whatever_the_document_count() {
    let one = parse_with("[\"x\",\"y\"]\n", &multi()).unwrap();
    let two = parse_with("[\"x\",\"y\"]\n[\"z\"]\n", &multi()).unwrap();
    for t in [&one, &two] {
        let n = ast::get(t, &[Seg::Index(0)]).unwrap().unwrap();
        assert_eq!(crate::ast::AstNode::syntax(&n).text().to_string(), "\"x\"");
        let n = ast::get(t, &[Seg::Document(0), Seg::Index(1)])
            .unwrap()
            .unwrap();
        assert_eq!(crate::ast::AstNode::syntax(&n).text().to_string(), "\"y\"");
    }
    let mut t = two;
    edit::set(&mut t, &[Seg::Index(0)], "0", &Default::default()).unwrap();
    assert_eq!(t.emit(), "[0,\"y\"]\n[\"z\"]\n");
    edit::set(
        &mut t,
        &[Seg::Document(1), Seg::Index(0)],
        "1",
        &Default::default(),
    )
    .unwrap();
    assert_eq!(t.emit(), "[0,\"y\"]\n[1]\n");
}

fn moved(src: &str, from: usize, to: usize) -> String {
    let mut t = parse(src).unwrap();
    edit::move_element(&mut t, &[Seg::Index(from)], to).unwrap();
    t.emit()
}

#[test]
fn reorder_goldens() {
    assert_eq!(moved("[1, // one\n 2]", 0, 1), "[2,\n 1 // one\n]");
    assert_eq!(moved("[1, 2 // two\n]", 1, 0), "[2, // two\n 1\n]");

    assert_eq!(
        moved("[\n  // lead\n  1,\n  /* b */ 2\n]", 1, 0),
        "[\n  /* b */ 2,\n  // lead\n  1\n]"
    );
    let mut t = parse("{\"b\": 1, // one\n \"a\": 2}").unwrap();
    edit::sort_members(&mut t, &[], crate::edit::SortOrder::Ascending).unwrap();
    assert_eq!(t.emit(), "{\"a\": 2,\n \"b\": 1 // one\n}");
    let mut t =
        parse("{\n  // lead a\n  \"b\": 1, // trail b\n  /* block */ \"a\": [1]\n}").unwrap();
    edit::sort_members(&mut t, &[], crate::edit::SortOrder::Ascending).unwrap();
    assert_eq!(
        t.emit(),
        "{\n  /* block */ \"a\": [1],\n  // lead a\n  \"b\": 1 // trail b\n}"
    );
}

fn paths_of(v: &crate::Value, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    out.push(prefix.clone());
    if let Some(a) = v.as_array() {
        for (i, x) in a.iter().enumerate() {
            prefix.push(format!("#{i}"));
            paths_of(x, prefix, out);
            prefix.pop();
        }
    } else if let Some(o) = v.as_object() {
        for (k, x) in o {
            prefix.push(format!("k{k}"));
            paths_of(x, prefix, out);
            prefix.pop();
        }
    }
}

fn to_segs(p: &[String], doc: Option<usize>) -> Vec<Seg<'_>> {
    let mut v: Vec<Seg> = doc.map(Seg::Document).into_iter().collect();
    for s in p {
        v.push(match s.strip_prefix('#') {
            Some(i) => Seg::Index(i.parse().unwrap()),
            None => Seg::key(&s[1..]),
        });
    }
    v
}

#[test]
fn every_edit_at_every_path_is_valid_and_canonical() {
    use crate::{CommentErrorKind, EditError, Value};
    let sources = [
        "[1, // one\n 2, // two\n 3]",
        "{\"a\": 1, // one\n \"b\": 2, /* x */ \"c\": [1, // i\n 2]}",
        "[\n  // lead\n  1,\n  /* b */ 2,\n  [3, 4] // t\n]",
        "{\n  // lead a\n  \"a\": 1, // trail a\n  /* block */ \"b\": [1,\n 2],\n  \"c\": { \"d\": 1 }\n}\n",
        "[ /* x */ 1 , 2 /* y */ , 3 ]",
        "{\"a\":\n // key\n 1, \"b\": {}, \"c\": []}",
        "[\r\n  1, // a\r\n  2\r\n]\r\n",
        "// head\n[1, 2] // tail\n",
    ];
    let multi_sources = ["[1, // a\n 2]\n{\"a\": 1, // b\n \"b\": 2}\n", "1 2\n[3]\n"];
    let mut cases: Vec<(String, bool)> = sources.iter().map(|s| (s.to_string(), false)).collect();
    cases.extend(multi_sources.iter().map(|s| (s.to_string(), true)));
    for (src, multiple) in cases {
        let opts = ParseOptions::default().with_multiple_documents(multiple);
        let base = parse_with(&src, &opts).unwrap();
        let docs: Vec<Value> = Value::from_stream(&base).unwrap();
        for (d, doc) in docs.iter().enumerate() {
            let mut paths = Vec::new();
            paths_of(doc, &mut Vec::new(), &mut paths);
            let doc_seg = multiple.then_some(d);
            for p in &paths {
                let segs = to_segs(p, doc_seg);
                let run = |name: &str, f: &dyn Fn(&mut SyntaxTree) -> Result<(), EditError>| {
                    let mut t = base.clone();
                    let before = t.emit();
                    match f(&mut t) {
                        Ok(()) => {
                            parse_with(&t.emit(), &opts)
                                .unwrap_or_else(|e| panic!("{name} {segs:?} on {src:?}: {e}"));
                            assert_canonical(&t, multiple);
                        }
                        Err(e) => {
                            assert!(
                                !matches!(e, EditError::Internal(_)),
                                "{name} {segs:?} on {src:?}: {e}"
                            );
                            assert_eq!(t.emit(), before, "an Err changed the tree");
                        }
                    }
                };
                run("set", &|t| {
                    edit::set(t, &segs, "[1, {\"z\": 2}]", &Default::default())
                });
                run("remove", &|t| edit::remove(t, &segs));
                run("rename", &|t| edit::rename_key(t, &segs, "renamed"));
                run("sort", &|t| {
                    edit::sort_members(t, &segs, crate::edit::SortOrder::Ascending)
                });
                run("sort rev", &|t| {
                    edit::sort_members_by(t, &segs, |a, b| b.cmp(a))
                });
                for at in [None, Some(0), Some(1), Some(2)] {
                    run("insert_member", &|t| {
                        edit::insert_member(t, &segs, "nk", "7", at, &Default::default())
                    });
                    run("insert_element", &|t| {
                        edit::insert_element(t, &segs, "7", at, &Default::default())
                    });
                }
                for from in 0..4 {
                    let item = [&segs[..], &[Seg::Index(from)]].concat();
                    for to in 0..4 {
                        run("move_member", &|t| edit::move_member(t, &item, to));
                        run("move_element", &|t| edit::move_element(t, &item, to));
                    }
                }
                for pos in [
                    CommentSlot::Leading,
                    CommentSlot::Trailing,
                    CommentSlot::Key,
                ] {
                    for text in [Some("hello"), Some("two\nlines"), None] {
                        let mut t = base.clone();
                        let before = t.emit();
                        let r = match text {
                            Some(x) => crate::tests::common::set_comment(&mut t, &segs, pos, x),
                            None => crate::tests::common::remove_comment(&mut t, &segs, pos),
                        };
                        match r {
                            Ok(()) => {
                                parse_with(&t.emit(), &opts).unwrap();
                                assert_canonical(&t, multiple);
                                if text.is_none() {
                                    assert!(t.emit().len() <= before.len());
                                }
                            }
                            Err(e) => {
                                assert!(
                                    matches!(
                                        &e,
                                        EditError::Comment(c) if matches!(
                                            c.kind,
                                            CommentErrorKind::NoSlot { .. }
                                                | CommentErrorKind::LineBreak
                                        )
                                    ) || matches!(
                                        e,
                                        EditError::NotFound(_)
                                            | EditError::IndexOutOfRange(_)
                                            | EditError::WrongKind(_)
                                            | EditError::AmbiguousKey(_)
                                    ),
                                    "{pos:?} {text:?} {segs:?} on {src:?}: {e}"
                                );
                                assert_eq!(t.emit(), before);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_number_cannot_hold_invalid_json() {
    use crate::value::Number;

    for bad in ["]", "1 2", "", "01", "1 // c", "\"1\"", "NaN", " 1", "1e"] {
        assert!(Number::from_spelling(bad).is_none(), "{bad:?}");
        assert!(crate::Value::number(bad).is_none(), "{bad:?}");
    }
    let n = Number::from_spelling("1.50").unwrap();
    assert_eq!(n.spelling(), "1.50");
    assert_eq!(n.to_string(), "1.50");
    let v = crate::Value::Array(vec![crate::Value::Number(n)]);
    assert_eq!(v.to_json_string().unwrap(), "[1.50]");
    assert_eq!(v.build().unwrap().emit(), "[1.50]");
    assert_eq!(Number::from_i64(-3).spelling(), "-3");
    assert_eq!(Number::from_u64(3).as_u64(), Some(3));
    assert_eq!(Number::from_f64(1.0).unwrap().spelling(), "1.0");
    assert!(Number::from_f64(f64::NAN).is_none());
    assert_eq!(Number::from_spelling("1e2").unwrap().as_i64(), None);
    assert_eq!(Number::from_spelling("1e2").unwrap().as_f64(), Some(100.0));
}

#[test]
fn decoding_a_recovered_tree_does_not_hide_the_junk() {
    use crate::{DecodeOptions, Value, ValueErrorKind};
    for src in [
        "[1, @, 3]",
        "{\"a\": 1, \"b\" 2}",
        "{\"a\": 1, @ \"b\": 2}",
        "[1] junk",
        "junk [1]",
    ] {
        let (t, errors) = parse_recover(src);
        assert!(!errors.is_empty(), "{src}");
        let e = Value::from_tree(&t).unwrap_err();
        assert!(
            matches!(e.kind, ValueErrorKind::Recovered | ValueErrorKind::NoValue),
            "{src}: {e:?}"
        );
        assert!(
            usize::from(e.text_range().unwrap().end()) <= src.len(),
            "{src}"
        );
    }

    let (t, _) = parse_recover("[1, @, 3]");
    let lenient = DecodeOptions::default().with_skip_errors(true);
    assert_eq!(
        Value::from_tree_with(&t, &lenient).unwrap().to_compact(),
        "[1,3]"
    );

    let (t, errors) = parse_recover("[1, 3]");
    assert!(errors.is_empty());
    assert_eq!(Value::from_tree(&t).unwrap().to_compact(), "[1,3]");
}

#[test]
fn per_position_comment_functions() {
    let mut t = parse("{\n  \"a\":\n    1\n}\n").unwrap();
    let p = [Seg::key("a")];
    edit::set_leading_comment(&mut t, &p, "lead").unwrap();
    edit::set_key_comment(&mut t, &p, "key").unwrap();
    edit::set_trailing_comment(&mut t, &p, "trail").unwrap();
    assert_eq!(
        t.emit(),
        "{\n  // lead\n  \"a\": // key\n    1 // trail\n}\n"
    );
    edit::remove_leading_comment(&mut t, &p).unwrap();
    edit::remove_key_comment(&mut t, &p).unwrap();
    edit::remove_leading_comment(&mut t, &p).unwrap();
    edit::remove_trailing_comment(&mut t, &p).unwrap();
    assert_eq!(t.emit(), "{\n  \"a\":\n    1\n}\n");
}

#[test]
fn pretty_writing_never_writes_invalid_json() {
    use crate::{LayoutOptions, Value};

    let v = Value::parse("{\"a\": [1, {}]}").unwrap();
    for indent in 0..=LayoutOptions::MAX_WIDTH {
        let text = v
            .to_json_string_with(&LayoutOptions::default().with_indent(indent))
            .unwrap();
        assert_eq!(Value::parse(&text).unwrap(), v, "{indent}: {text:?}");
    }
    assert!(
        v.to_json_string_with(&LayoutOptions::default().with_indent(LayoutOptions::MAX_WIDTH + 1))
            .is_err()
    );
}
