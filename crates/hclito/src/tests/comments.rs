use crate::ast::Node;
use crate::{
    CommentError, CommentErrorKind, CommentSlot, Document, EditError, Seg, Seg::Index, ast, edit,
    parse,
};
use pretty_assertions::assert_eq;

fn doc(s: &str) -> Document {
    Document::parse(s).unwrap_or_else(|e| panic!("{s:?}: {e}"))
}

fn comments(d: &Document, path: &[crate::Seg<'_>]) -> (String, String) {
    let n = d.get(path).unwrap().unwrap();
    (
        n.leading_comment().unwrap_or_default(),
        n.trailing_comment().unwrap_or_default(),
    )
}

#[test]
fn reading_leading_and_trailing_comments() {
    let d = doc(
        "# first\n// second\n/* third */\na = 1 # t1 \n\n# detached\n\n# about b\nb = 2 /* x */ // y\nc = 3\n",
    );
    assert_eq!(
        comments(&d, &[Seg::key("a")]),
        ("first\nsecond\nthird".into(), "t1 ".into())
    );

    assert_eq!(
        comments(&d, &[Seg::key("b")]),
        ("about b".into(), "x y".into())
    );
    assert_eq!(
        comments(&d, &[Seg::key("c")]),
        (String::new(), String::new())
    );
}

#[test]
fn comment_text_is_the_payload() {
    let d = doc("#no space\n#  two spaces\n//x\n#\na = 1\n");
    assert_eq!(
        d.get(&[Seg::key("a")])
            .unwrap()
            .unwrap()
            .leading_comment()
            .as_deref(),
        Some("no space\n two spaces\nx\n")
    );
}

#[test]
fn blocks_have_leading_trailing_and_key_comments() {
    let d = doc("# about r\nr \"x\" { # opening\n  a = 1\n} # closing\n");
    let Some(Node::Block(b)) = d.get(&[Seg::key("r"), Seg::key("x")]).unwrap() else {
        panic!()
    };
    assert_eq!(b.leading_comment().as_deref(), Some("about r"));
    assert_eq!(b.key_comment().as_deref(), Some("opening"));
    assert_eq!(b.trailing_comment().as_deref(), Some("closing"));

    assert_eq!(
        comments(&d, &[Seg::key("r"), Seg::key("x"), Seg::key("a")]),
        (String::new(), String::new())
    );

    let d = doc("r { a = 1 } # t\n");
    let Some(Node::Block(b)) = d.get(&[Seg::key("r")]).unwrap() else {
        panic!()
    };
    assert_eq!(
        (b.key_comment(), b.trailing_comment().as_deref()),
        (None, Some("t"))
    );
}

#[test]
fn an_item_that_shares_its_line_or_is_followed_by_code_has_no_comment() {
    let d = doc("r { a = 1 } # t\n");

    assert_eq!(
        comments(&d, &[Seg::key("r"), Seg::key("a")]),
        (String::new(), String::new())
    );
}

#[test]
fn object_entries_and_tuple_elements_have_comments() {
    let d =
        doc("a = {\n  # about x\n  x = 1, # tx\n  y = 2\n}\nb = [\n  # zero\n  0, # t0\n  1\n]\n");
    assert_eq!(
        comments(&d, &[Seg::key("a"), Seg::key("x")]),
        ("about x".into(), "tx".into())
    );
    assert_eq!(
        comments(&d, &[Seg::key("a"), Seg::key("y")]),
        (String::new(), String::new())
    );
    assert_eq!(
        comments(&d, &[Seg::key("b"), Index(0)]),
        ("zero".into(), "t0".into())
    );
    assert_eq!(
        comments(&d, &[Seg::key("b"), Index(1)]),
        (String::new(), String::new())
    );
}

#[test]
fn set_and_clear_leading_comment() {
    let mut d = doc("x = 0\n\n# old\n# older\na = 1\n");
    d.set_leading_comment(&[Seg::key("a")], "new\n\nthird")
        .unwrap();
    assert_eq!(d.text(), "x = 0\n\n# new\n#\n# third\na = 1\n");
    assert_eq!(
        d.get(&[Seg::key("a")])
            .unwrap()
            .unwrap()
            .leading_comment()
            .as_deref(),
        Some("new\n\nthird")
    );
    d.remove_leading_comment(&[Seg::key("a")]).unwrap();
    assert_eq!(d.text(), "x = 0\n\na = 1\n");

    d.remove_leading_comment(&[Seg::key("a")]).unwrap();
    assert_eq!(d.text(), "x = 0\n\na = 1\n");

    let mut d = doc("a = 1\nr {\n  b = 2\n}\n");
    d.set_leading_comment(&[Seg::key("a")], "top").unwrap();
    d.set_leading_comment(&[Seg::key("r"), Seg::key("b")], "inner")
        .unwrap();
    assert_eq!(d.text(), "# top\na = 1\nr {\n  # inner\n  b = 2\n}\n");
}

#[test]
fn leading_comment_uses_the_documents_line_endings() {
    let mut d = doc("a = 1\r\nb = 2\r\n");
    d.set_leading_comment(&[Seg::key("b")], "x\ny").unwrap();
    assert_eq!(d.text(), "a = 1\r\n# x\r\n# y\r\nb = 2\r\n");
}

#[test]
fn set_and_clear_trailing_comment() {
    let mut d = doc("a = 1\nb = 2 # old /* x */\nc = [1, 2]\n");
    d.set_trailing_comment(&[Seg::key("a")], "added").unwrap();
    d.set_trailing_comment(&[Seg::key("b")], "replaced")
        .unwrap();
    d.set_trailing_comment(&[Seg::key("c"), Index(0)], "elem")
        .unwrap_err();
    assert_eq!(d.text(), "a = 1 # added\nb = 2 # replaced\nc = [1, 2]\n");
    d.remove_trailing_comment(&[Seg::key("a")]).unwrap();
    d.remove_trailing_comment(&[Seg::key("b")]).unwrap();
    assert_eq!(d.text(), "a = 1\nb = 2\nc = [1, 2]\n");
    d.remove_trailing_comment(&[Seg::key("b")]).unwrap();
}

#[test]
fn trailing_comment_of_blocks_objects_and_tuples() {
    let mut d = doc("r {\n  a = 1\n}\no = {\n  x = 1,\n  y = 2\n}\nt = [\n  1,\n  2\n]\n");
    d.set_trailing_comment(&[Seg::key("r")], "block").unwrap();
    d.set_trailing_comment(&[Seg::key("o"), Seg::key("x")], "entry")
        .unwrap();
    d.set_trailing_comment(&[Seg::key("t"), Index(0)], "element")
        .unwrap();
    assert_eq!(
        d.text(),
        "r {\n  a = 1\n} # block\no = {\n  x = 1, # entry\n  y = 2\n}\nt = [\n  1, # element\n  2\n]\n"
    );
    assert_eq!(comments(&d, &[Seg::key("o"), Seg::key("x")]).1, "entry");
    assert_eq!(comments(&d, &[Seg::key("t"), Index(0)]).1, "element");
}

#[test]
fn set_and_clear_key_comment() {
    let mut d = doc("r {\n  a = 1\n}\n");
    d.set_key_comment(&[Seg::key("r")], "why").unwrap();
    assert_eq!(d.text(), "r { # why\n  a = 1\n}\n");
    d.set_key_comment(&[Seg::key("r")], "because").unwrap();
    assert_eq!(d.text(), "r { # because\n  a = 1\n}\n");
    d.remove_key_comment(&[Seg::key("r")]).unwrap();
    assert_eq!(d.text(), "r {\n  a = 1\n}\n");
    d.remove_key_comment(&[Seg::key("r")]).unwrap();
}

#[test]
fn comment_edits_that_cannot_be_placed_are_refused() {
    let mut d = doc("r { a = 1 }\nb = [1, 2]\n");

    assert!(matches!(
        d.set_key_comment(&[Seg::key("r")], "x"),
        Err(EditError::Comment(CommentError {
            kind: CommentErrorKind::NoSlot { .. },
            ..
        }))
    ));
    assert!(matches!(
        d.set_leading_comment(&[Seg::key("r"), Seg::key("a")], "x"),
        Err(EditError::Comment(CommentError {
            kind: CommentErrorKind::NoSlot { .. },
            ..
        }))
    ));
    assert!(matches!(
        d.set_trailing_comment(&[Seg::key("r"), Seg::key("a")], "x"),
        Err(EditError::Comment(CommentError {
            kind: CommentErrorKind::NoSlot { .. },
            ..
        }))
    ));

    assert!(matches!(
        d.set_key_comment(&[Seg::key("b")], "x"),
        Err(EditError::Comment(CommentError {
            slot: CommentSlot::Key,
            kind: CommentErrorKind::NoSlot {
                instead: Some(CommentSlot::Trailing)
            },
            ..
        }))
    ));
    assert!(matches!(
        d.set_leading_comment(&[], "x"),
        Err(EditError::WrongKind(_))
    ));

    assert!(matches!(
        d.set_trailing_comment(&[Seg::key("b")], "a\nb"),
        Err(EditError::Comment(CommentError {
            slot: CommentSlot::Trailing,
            kind: CommentErrorKind::LineBreak,
            ..
        }))
    ));
    assert!(matches!(
        d.set_leading_comment(&[Seg::key("b")], "a\rb"),
        Err(EditError::Comment(CommentError {
            slot: CommentSlot::Leading,
            kind: CommentErrorKind::LineBreak,
            ..
        }))
    ));
    assert_eq!(d.text(), "r { a = 1 }\nb = [1, 2]\n");
}

#[test]
fn comment_edits_work_through_the_free_functions() {
    let mut t = parse("a = 1\nr {\n  b = 2\n}\n").unwrap();
    edit::set_leading_comment(&mut t, &[Seg::key("a")], "x").unwrap();
    edit::set_trailing_comment(&mut t, &[Seg::key("a")], "y").unwrap();
    edit::set_key_comment(&mut t, &[Seg::key("r")], "z").unwrap();
    assert_eq!(t.emit(), "# x\na = 1 # y\nr { # z\n  b = 2\n}\n");
    edit::remove_leading_comment(&mut t, &[Seg::key("a")]).unwrap();
    edit::remove_trailing_comment(&mut t, &[Seg::key("a")]).unwrap();
    edit::remove_key_comment(&mut t, &[Seg::key("r")]).unwrap();
    assert_eq!(t.emit(), "a = 1\nr {\n  b = 2\n}\n");
}

#[test]
fn comments_survive_every_other_edit_around_them() {
    let mut d = doc("# a\na = 1 # ta\n\n# b\nb = 2 # tb\n");
    d.set(&[Seg::key("a")], "10", &crate::LayoutOptions::default())
        .unwrap();
    d.insert_member(&[], "c", "3", None, &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), "# a\na = 10 # ta\n\n# b\nb = 2 # tb\nc = 3\n");
    assert_eq!(comments(&d, &[Seg::key("b")]), ("b".into(), "tb".into()));
}

#[test]
fn comments_read_by_path_mirror_the_writers() {
    let t = parse("# top\na = 1 # end\nr { # key\n  b = 2\n}\nc = 3\n").unwrap();
    assert_eq!(
        ast::leading_comment(&t, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("top")
    );
    assert_eq!(
        ast::trailing_comment(&t, &[Seg::key("a")])
            .unwrap()
            .as_deref(),
        Some("end")
    );
    assert_eq!(
        ast::key_comment(&t, &[Seg::key("r")]).unwrap().as_deref(),
        Some("key")
    );

    assert_eq!(ast::leading_comment(&t, &[Seg::key("c")]).unwrap(), None);
    assert_eq!(ast::trailing_comment(&t, &[Seg::key("c")]).unwrap(), None);
    assert!(
        ast::leading_comment(&t, &[Seg::key("zz")])
            .unwrap_err()
            .is_not_found()
    );
    assert_eq!(ast::key_comment(&t, &[Seg::key("a")]).unwrap(), None);
    assert_eq!(ast::leading_comment(&t, &[]).unwrap(), None);

    let mut t = t;
    edit::set_leading_comment(&mut t, &[Seg::key("c")], "new").unwrap();
    assert_eq!(
        ast::leading_comment(&t, &[Seg::key("c")])
            .unwrap()
            .as_deref(),
        Some("new")
    );
    edit::remove_leading_comment(&mut t, &[Seg::key("c")]).unwrap();
    assert_eq!(ast::leading_comment(&t, &[Seg::key("c")]).unwrap(), None);
}

#[test]
fn removing_a_comment_that_has_no_slot_succeeds() {
    let mut d = doc("a = 1\n");
    d.remove_key_comment(&[Seg::key("a")]).unwrap();
    assert_eq!(d.text(), "a = 1\n");

    assert!(matches!(
        d.remove_key_comment(&[Seg::key("zz")]),
        Err(EditError::NotFound(_))
    ));
}

#[test]
fn a_bare_marker_reads_as_an_empty_comment() {
    let mut d = doc("#\na = 1 #\n");
    let a = d.get(&[Seg::key("a")]).unwrap().unwrap();
    assert_eq!(a.leading_comment().as_deref(), Some(""));
    assert_eq!(a.trailing_comment().as_deref(), Some(""));
    d.set_trailing_comment(&[Seg::key("a")], "").unwrap();
    assert_eq!(d.text(), "#\na = 1 #\n");
}

#[test]
fn comment_readers_fail_for_an_item_that_does_not_resolve() {
    let (t, _) = crate::parse_recover("a = 1\nb = [1]\nk = 1\nk = 2\n");
    let readers = [
        ast::leading_comment,
        ast::trailing_comment,
        ast::key_comment,
    ];
    for read in readers {
        let e = read(&t, &[Seg::key("zz")]).unwrap_err();
        assert!(e.is_not_found());
        assert_eq!(e.to_string(), "nothing at $.\"zz\"");

        assert!(
            read(&t, &[Seg::key("a"), Seg::key("x")])
                .unwrap_err()
                .is_not_found()
        );

        assert!(
            read(&t, &[Seg::key("b"), Seg::Index(9)])
                .unwrap_err()
                .is_not_found()
        );

        assert!(!read(&t, &[Seg::key("k")]).unwrap_err().is_not_found());

        assert_eq!(read(&t, &[Seg::key("a")]).unwrap(), None);
    }
}

#[test]
fn a_replaced_leading_comment_keeps_its_marker() {
    let a = [Seg::key("a")];
    for (old, new) in [
        ("# old", "# new"),
        ("// old", "// new"),
        ("/* old */", "/* new */"),
    ] {
        let mut d = doc(&format!("{old}\na = 1\n"));
        d.set_leading_comment(&a, "new").unwrap();
        assert_eq!(d.text(), format!("{new}\na = 1\n"));
    }

    let mut d = doc("// old\na = 1\n");
    d.set_leading_comment(&a, "").unwrap();
    assert_eq!(d.text(), "//\na = 1\n");
    let mut d = doc("/* old */\na = 1\n");
    d.set_leading_comment(&a, "").unwrap();
    assert_eq!(d.text(), "/* */\na = 1\n");

    let mut d = doc("r {\n  // one\n  # two\n  /* three */\n  a = 1\n}\n");
    d.set_leading_comment(&[Seg::key("r"), Seg::key("a")], "x\ny")
        .unwrap();
    assert_eq!(d.text(), "r {\n  // x\n  // y\n  a = 1\n}\n");
    let mut d = doc("/* one */\n# two\na = 1\n");
    d.set_leading_comment(&a, "x\ny").unwrap();
    assert_eq!(d.text(), "/* x */\n/* y */\na = 1\n");

    let mut d = doc("a = 1\n");
    d.set_leading_comment(&a, "new").unwrap();
    assert_eq!(d.text(), "# new\na = 1\n");

    let mut d = doc("// far\n\na = 1\n");
    d.set_leading_comment(&a, "new").unwrap();
    assert_eq!(d.text(), "// far\n\n# new\na = 1\n");
}

#[test]
fn a_replaced_trailing_and_key_comment_keeps_its_marker() {
    for (old, new) in [
        ("# old", "# new"),
        ("// old", "// new"),
        ("/* old */", "/* new */"),
    ] {
        let mut d = doc(&format!("a = 1 {old}\n"));
        d.set_trailing_comment(&[Seg::key("a")], "new").unwrap();
        assert_eq!(d.text(), format!("a = 1 {new}\n"));
        let mut d = doc(&format!("r {{ {old}\n  a = 1\n}}\n"));
        d.set_key_comment(&[Seg::key("r")], "new").unwrap();
        assert_eq!(d.text(), format!("r {{ {new}\n  a = 1\n}}\n"));
    }
    let mut d = doc("a = 1 // old\nb = 2 /* old */\n");
    d.set_trailing_comment(&[Seg::key("a")], "").unwrap();
    d.set_trailing_comment(&[Seg::key("b")], "").unwrap();
    assert_eq!(d.text(), "a = 1 //\nb = 2 /* */\n");

    let mut d = doc("a = 1 /* x */ // y\n");
    d.set_trailing_comment(&[Seg::key("a")], "new").unwrap();
    assert_eq!(d.text(), "a = 1 /* new */\n");

    let mut d = doc("a = 1\nr {\n  b = 2\n}\n");
    d.set_trailing_comment(&[Seg::key("a")], "n").unwrap();
    d.set_key_comment(&[Seg::key("r")], "k").unwrap();
    assert_eq!(d.text(), "a = 1 # n\nr { # k\n  b = 2\n}\n");
}

#[test]
fn block_marker_refuses_text_it_cannot_hold() {
    let src = "/* old */\na = 1 /* t */\nr { /* k */\n  b = 2\n}\n";
    let mut d = doc(src);
    for r in [
        d.set_leading_comment(&[Seg::key("a")], "x */ y"),
        d.set_trailing_comment(&[Seg::key("a")], "x */ y"),
        d.set_key_comment(&[Seg::key("r")], "x */ y"),
    ] {
        let Err(e @ EditError::Comment(_)) = r else {
            panic!("{r:?}")
        };
        let EditError::Comment(ref c) = e else {
            unreachable!()
        };
        assert!(matches!(c.kind, CommentErrorKind::BlockClose));
        assert!(e.to_string().contains("`*/`"), "{e}");
    }
    assert_eq!(d.text(), src);

    let mut d = doc("// old\na = 1\n");
    d.set_leading_comment(&[Seg::key("a")], "x */ y").unwrap();
    assert_eq!(d.text(), "// x */ y\na = 1\n");
}

#[test]
fn reading_then_writing_a_comment_is_byte_identical_in_every_style() {
    for m in ["# x", "// x", "/* x */"] {
        let a = [Seg::key("a")];
        let r = [Seg::key("r")];
        let src = format!("{m}\n{m}\na = 1 {m}\nr {{ {m}\n  b = 2\n}}\n");
        let mut d = doc(&src);
        let n = d.get(&a).unwrap().unwrap();
        let (lead, trail) = (n.leading_comment().unwrap(), n.trailing_comment().unwrap());
        let Some(Node::Block(b)) = d.get(&r).unwrap() else {
            panic!()
        };
        let key = b.key_comment().unwrap();
        d.set_leading_comment(&a, &lead).unwrap();
        d.set_trailing_comment(&a, &trail).unwrap();
        d.set_key_comment(&r, &key).unwrap();
        assert_eq!(d.text(), src, "{m}");
    }
}

#[test]
fn removing_and_inserting_do_not_restyle_comments() {
    let src = "// lead\na = 1 // t\n\n/* b */\nb = 2 /* tb */\n";
    let mut d = doc(src);
    d.insert_member(&[], "c", "3", None, &crate::LayoutOptions::default())
        .unwrap();
    assert_eq!(d.text(), format!("{src}c = 3\n"));

    d.remove(&[Seg::key("a")]).unwrap();
    assert_eq!(d.text(), "/* b */\nb = 2 /* tb */\nc = 3\n");
    let mut d = doc(src);
    d.remove_with(
        &[Seg::key("b")],
        &crate::RemoveOptions {
            comment: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(d.text(), "// lead\na = 1 // t\n\n/* b */\n");
}

fn get_slot(d: &Document, path: &[Seg<'_>], slot: CommentSlot) -> String {
    match slot {
        CommentSlot::Leading => ast::leading_comment(d.tree(), path),
        CommentSlot::Key => ast::key_comment(d.tree(), path),
        _ => ast::trailing_comment(d.tree(), path),
    }
    .unwrap()
    .unwrap_or_default()
}

fn set_slot(d: &mut Document, path: &[Seg<'_>], slot: CommentSlot, text: &str) {
    match slot {
        CommentSlot::Leading => d.set_leading_comment(path, text),
        CommentSlot::Key => d.set_key_comment(path, text),
        _ => d.set_trailing_comment(path, text),
    }
    .unwrap();
}

#[test]
fn replacing_a_comment_keeps_its_padding_and_marker_spacing() {
    use CommentSlot::{Key, Leading, Trailing};
    let cases: &[(&str, &[&str], CommentSlot, &str, &str)] = &[
        (
            "a = 1   #   spaced\n",
            &["a"],
            Trailing,
            "y",
            "a = 1   # y\n",
        ),
        ("a = 1\t# tab\n", &["a"], Trailing, "y", "a = 1\t# y\n"),
        ("a = 1 #nospace\n", &["a"], Trailing, "bar", "a = 1 #bar\n"),
        ("a = 1 #\n", &["a"], Trailing, "bar", "a = 1 # bar\n"),
        ("a = 1  #\n", &["a"], Trailing, "bar", "a = 1  # bar\n"),
        ("a = 1  //\n", &["a"], Trailing, "bar", "a = 1  // bar\n"),
        (
            "a = 1  /**/\n",
            &["a"],
            Trailing,
            "bar",
            "a = 1  /* bar */\n",
        ),
        (
            "a = 1  /* */\n",
            &["a"],
            Trailing,
            "bar",
            "a = 1  /* bar */\n",
        ),
        (
            "r {  #\n  b = 2\n}\n",
            &["r"],
            Key,
            "y",
            "r {  # y\n  b = 2\n}\n",
        ),
        ("#\na = 1\n", &["a"], Leading, "y", "# y\na = 1\n"),
        (
            "#\n# x\na = 1\n",
            &["a"],
            Leading,
            "p\nq",
            "# p\n# q\na = 1\n",
        ),
        ("#\n#x\na = 1\n", &["a"], Leading, "p\nq", "#p\n#q\na = 1\n"),
        ("a = 1 /*x*/\n", &["a"], Trailing, "bar", "a = 1 /*bar*/\n"),
        (
            "a = 1  /* x */\n",
            &["a"],
            Trailing,
            "bar",
            "a = 1  /* bar */\n",
        ),
        ("a = 1 // x\n", &["a"], Trailing, "bar", "a = 1 // bar\n"),
        ("a = 1 //x\n", &["a"], Trailing, "bar", "a = 1 //bar\n"),
        (
            "r {   // x\n  b = 2\n}\n",
            &["r"],
            Key,
            "y",
            "r {   // y\n  b = 2\n}\n",
        ),
        (
            "r {#x\n  b = 2\n}\n",
            &["r"],
            Key,
            "y",
            "r {#y\n  b = 2\n}\n",
        ),
        (
            "//x\n//z\na = 1\n",
            &["a"],
            Leading,
            "p\nq",
            "//p\n//q\na = 1\n",
        ),
        ("  #x\n  a = 1\n", &["a"], Leading, "y", "  #y\n  a = 1\n"),
        ("/*x*/\na = 1\n", &["a"], Leading, "y", "/*y*/\na = 1\n"),
    ];
    for (src, p, slot, new, want) in cases {
        let path: Vec<Seg> = p.iter().map(|k| Seg::key(k)).collect();
        let mut d = doc(src);
        let got = get_slot(&d, &path, *slot);
        set_slot(&mut d, &path, *slot, &got);
        assert_eq!(d.text(), *src, "set(get()) {src:?}");
        let mut d = doc(src);
        set_slot(&mut d, &path, *slot, new);
        assert_eq!(d.text(), *want, "{src:?} -> {new:?}");
    }
}

#[test]
fn a_comment_added_after_a_removal_gets_the_default_padding() {
    let mut d = doc("a = 1    # x\nb = 2\n");
    d.remove_trailing_comment(&[Seg::key("a")]).unwrap();
    d.set_trailing_comment(&[Seg::key("a")], "x").unwrap();
    assert_eq!(d.text(), "a = 1 # x\nb = 2\n");
}

#[test]
fn a_fresh_comment_uses_the_default_convention() {
    let a = [Seg::key("a")];
    let mut d = doc("a = 1\n");
    d.set_trailing_comment(&a, "x").unwrap();
    assert_eq!(d.text(), "a = 1 # x\n");
    let mut d = doc("a = 1\n");
    d.set_trailing_comment(&a, "").unwrap();
    assert_eq!(d.text(), "a = 1 #\n");
    let mut d = doc("r {\n  b = 2\n}\n");
    d.set_key_comment(&[Seg::key("r")], "x").unwrap();
    assert_eq!(d.text(), "r { # x\n  b = 2\n}\n");
    let mut d = doc("r {\n  b = 2\n}\n");
    d.set_key_comment(&[Seg::key("r")], "").unwrap();
    assert_eq!(d.text(), "r { #\n  b = 2\n}\n");
    let mut d = doc("r {\n  b = 2\n}\n");
    d.set_leading_comment(&[Seg::key("r"), Seg::key("b")], "x\ny")
        .unwrap();
    assert_eq!(d.text(), "r {\n  # x\n  # y\n  b = 2\n}\n");
}

#[test]
fn set_of_get_is_byte_identical_with_trailing_spaces() {
    for src in [
        "a = 1 /* x  */\n",
        "a = 1 # x  \n",
        "a = 1 // x  \n",
        "a = 1 /*x */\n",
        "a = 1 /* x*/\n",
        "a = 1 #x\n",
    ] {
        let mut d = doc(src);
        let got = d
            .get(&[Seg::key("a")])
            .unwrap()
            .unwrap()
            .trailing_comment()
            .unwrap();
        d.set_trailing_comment(&[Seg::key("a")], &got).unwrap();
        assert_eq!(d.text(), src, "{src:?} read as {got:?}");
    }
    let d = doc("a = 1 /* x  */\nb = 2 # y  \n");
    let t = |k| {
        d.get(&[Seg::key(k)])
            .unwrap()
            .unwrap()
            .trailing_comment()
            .unwrap()
    };
    assert_eq!((t("a"), t("b")), ("x ".to_string(), "y  ".to_string()));
}
