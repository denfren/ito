use crate::CommentSlot::{Leading, Trailing};
use crate::ast::{self, AstNode, Node};
use crate::tests::common::{remove_comment, set_comment};
use crate::{CommentErrorKind, CommentSlot, EditError, Seg, Seg::Index, edit, parse};

const KEY: CommentSlot = CommentSlot::Key;
use pretty_assertions::assert_eq;

#[allow(non_snake_case)]
fn Key(k: &str) -> Seg<'_> {
    Seg::key(k)
}

fn read(src: &str, path: &[Seg], pos: crate::CommentSlot) -> String {
    crate::tests::common::comment(&parse(src).unwrap(), path, pos).unwrap()
}

fn set(src: &str, path: &[Seg], pos: crate::CommentSlot, text: &str) -> String {
    let mut t = parse(src).unwrap();
    set_comment(&mut t, path, pos, text).unwrap_or_else(|e| panic!("{e}"));
    let out = t.emit();
    parse(&out).unwrap_or_else(|e| panic!("invalid JSON {out:?}: {e}"));
    out
}

fn clear(src: &str, path: &[Seg], pos: crate::CommentSlot) -> String {
    let mut t = parse(src).unwrap();
    remove_comment(&mut t, path, pos).unwrap_or_else(|e| panic!("{e}"));
    t.emit()
}

#[test]
fn read_leading() {
    let src = "{\n  // one\n  // two\n  \"a\": 1,\n  /* block */\n  \"b\": 2,\n\n  // detached\n\n  // attached\n  \"c\": 3\n}";
    assert_eq!(read(src, &[Key("a")], Leading), "one\ntwo");
    assert_eq!(read(src, &[Key("b")], Leading), "block");
    assert_eq!(read(src, &[Key("c")], Leading), "attached");
    assert_eq!(read("[\n  1\n]", &[Index(0)], Leading), "");

    assert_eq!(read("// head\n// more\n{}", &[], Leading), "head\nmore");
    assert_eq!(read("\u{feff}// head\n[]", &[], Leading), "head");
    assert_eq!(
        read("// head\n\n[]", &[], Leading),
        "",
        "blank line detaches"
    );

    assert_eq!(read("[1, 2]", &[Index(1)], Leading), "");
    assert_eq!(read("// c\n[1, 2]", &[Index(1)], Leading), "");
}

#[test]
fn read_trailing() {
    let src = "{\n  \"a\": 1, // after a\n  \"b\": 2 /* after b */\n}";
    assert_eq!(read(src, &[Key("a")], Trailing), "after a");
    assert_eq!(read(src, &[Key("b")], Trailing), "after b");
    assert_eq!(
        read("[1, 2]", &[Index(0)], Trailing),
        "",
        "same line as the next item"
    );
    assert_eq!(
        read("{\"a\": 1}", &[Key("a")], Trailing),
        "",
        "closer on the same line"
    );
    assert_eq!(read("[1] // end\n", &[], Trailing), "end");
    assert_eq!(read("[1] // end", &[], Trailing), "end");
    assert_eq!(read("[\n  1 // one\n]", &[Index(0)], Trailing), "one");
}

#[test]
fn read_key_comment() {
    let src = "{\n  \"a\": // about the value\n    [1],\n  \"b\": 2 // not a key comment\n}";
    assert_eq!(read(src, &[Key("a")], KEY), "about the value");
    assert_eq!(read(src, &[Key("b")], KEY), "", "value on the key's line");
    assert_eq!(read("[1]", &[Index(0)], KEY), "", "elements have no key");
}

#[test]
fn read_by_handle() {
    let tree =
        parse("{\n  // lead\n  \"a\": 1, // trail\n  \"b\": [\n    // el\n    2\n  ]\n}").unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let a = o.get("a").unwrap().unwrap();
    assert_eq!(a.leading_comment().as_deref(), Some("lead"));
    assert_eq!(a.trailing_comment().as_deref(), Some("trail"));
    assert_eq!(a.key_comment(), None);
    let Some(Node::Array(arr)) = o.get("b").unwrap().unwrap().value() else {
        panic!()
    };
    let el = arr.elements().next().unwrap();
    assert_eq!(el.leading_comment().as_deref(), Some("el"));
    assert_eq!(el.trailing_comment(), None);
}

#[test]
fn read_of_a_missing_path_is_the_path_error() {
    use crate::PathError;
    let tree = parse("[1]").unwrap();
    assert!(matches!(
        crate::tests::common::comment_opt(&tree, &[Index(5)], Leading),
        Err(PathError::IndexOutOfRange(_))
    ));
    assert!(matches!(
        crate::tests::common::comment_opt(&tree, &[Key("a")], Leading),
        Err(PathError::WrongKind(_))
    ));

    let tree = parse(r#"{"a": 1, "a": 2}"#).unwrap();
    assert!(matches!(
        crate::tests::common::comment_opt(&tree, &[Key("b")], Trailing),
        Err(PathError::NotFound(_))
    ));
    assert!(matches!(
        crate::tests::common::comment_opt(&tree, &[Key("a")], Trailing),
        Err(PathError::AmbiguousKey(_))
    ));

    assert_eq!(
        crate::tests::common::comment_opt(&tree, &[Index(1)], Trailing),
        Ok(None)
    );
}

#[test]
fn absent_and_bare_comments_are_told_apart() {
    let src = "{\n  //\n  \"a\": 1, //\n  \"b\": // \n    2,\n  \"c\": 3\n}";
    let tree = parse(src).unwrap();
    let read = |path: &[Seg], slot| crate::tests::common::comment_opt(&tree, path, slot).unwrap();
    assert_eq!(read(&[Key("a")], Leading).as_deref(), Some(""));
    assert_eq!(read(&[Key("a")], Trailing).as_deref(), Some(""));
    assert_eq!(read(&[Key("b")], KEY).as_deref(), Some(""));
    assert_eq!(read(&[Key("c")], Leading), None);
    assert_eq!(read(&[Key("c")], Trailing), None);
    assert_eq!(read(&[Key("a")], KEY), None, "no such slot");

    for (path, slot, want) in [
        (
            Key("c"),
            Leading,
            "{\n  //\n  \"a\": 1, //\n  \"b\": // \n    2,\n  //\n  \"c\": 3\n}",
        ),
        (
            Key("c"),
            Trailing,
            "{\n  //\n  \"a\": 1, //\n  \"b\": // \n    2,\n  \"c\": 3 //\n}",
        ),
    ] {
        let mut t = parse(src).unwrap();
        set_comment(&mut t, &[path], slot, "").unwrap();
        assert_eq!(t.emit(), want);
        assert_eq!(
            crate::tests::common::comment_opt(&t, &[path], slot)
                .unwrap()
                .as_deref(),
            Some("")
        );

        remove_comment(&mut t, &[path], slot).unwrap();
        assert_eq!(t.emit(), src);
        assert_eq!(
            crate::tests::common::comment_opt(&t, &[path], slot).unwrap(),
            None
        );
    }
}

#[test]
fn set_leading_adds_replaces_and_clears() {
    let src = "{\n  \"a\": 1,\n  \"b\": 2\n}\n";
    let with = set(src, &[Key("b")], Leading, "about b");
    assert_eq!(with, "{\n  \"a\": 1,\n  // about b\n  \"b\": 2\n}\n");

    let twice = set(&with, &[Key("b")], Leading, "line one\n\nline three");
    assert_eq!(
        twice,
        "{\n  \"a\": 1,\n  // line one\n  //\n  // line three\n  \"b\": 2\n}\n"
    );
    assert_eq!(read(&twice, &[Key("b")], Leading), "line one\n\nline three");

    assert_eq!(clear(&twice, &[Key("b")], Leading), src);
    assert_eq!(
        set(&twice, &[Key("b")], Leading, ""),
        "{\n  \"a\": 1,\n  //\n  \"b\": 2\n}\n"
    );

    let src = "[\n  // x\n  1, // one\n  // y\n  2\n]";
    assert_eq!(
        set(src, &[Index(1)], Leading, "why"),
        "[\n  // x\n  1, // one\n  // why\n  2\n]"
    );
}

#[test]
fn set_leading_on_the_document_value() {
    assert_eq!(set("{}", &[], Leading, "top"), "// top\n{}");
    assert_eq!(set("// old\n{}", &[], Leading, "new"), "// new\n{}");
    assert_eq!(
        set("\u{feff}[]\r\n", &[], Leading, "bom"),
        "\u{feff}// bom\r\n[]\r\n"
    );
    assert_eq!(clear("// old\n{}", &[], Leading), "{}");
    assert_eq!(
        set("// keep\n\n[]", &[], Leading, "new"),
        "// keep\n\n// new\n[]",
        "a detached comment stays"
    );
}

#[test]
fn set_leading_uses_the_documents_line_breaks() {
    assert_eq!(
        set("{\r\n  \"a\": 1\r\n}", &[Key("a")], Leading, "x\ny"),
        "{\r\n  // x\r\n  // y\r\n  \"a\": 1\r\n}"
    );
}

#[test]
fn set_trailing_adds_replaces_and_clears() {
    let src = "{\n  \"a\": 1,\n  \"b\": 2\n}\n";
    let with = set(src, &[Key("a")], Trailing, "one");
    assert_eq!(with, "{\n  \"a\": 1, // one\n  \"b\": 2\n}\n");
    assert_eq!(
        set(&with, &[Key("a")], Trailing, "uno"),
        "{\n  \"a\": 1, // uno\n  \"b\": 2\n}\n"
    );
    assert_eq!(clear(&with, &[Key("a")], Trailing), src);
    assert_eq!(
        set(&with, &[Key("a")], Trailing, ""),
        "{\n  \"a\": 1, //\n  \"b\": 2\n}\n"
    );

    assert_eq!(
        set(src, &[Key("b")], Trailing, "two"),
        "{\n  \"a\": 1,\n  \"b\": 2 // two\n}\n"
    );

    assert_eq!(set("[1]\n", &[], Trailing, "end"), "[1] // end\n");
    assert_eq!(set("[1]", &[], Trailing, "end"), "[1] // end");

    assert_eq!(
        set("[\n  1, /* old */\n  2\n]", &[Index(0)], Trailing, "new"),
        "[\n  1, /* new */\n  2\n]"
    );
}

#[test]
fn set_key_comment() {
    let src = "{\n  \"a\":\n    [1]\n}";
    let with = set(src, &[Key("a")], KEY, "about the array");
    assert_eq!(with, "{\n  \"a\": // about the array\n    [1]\n}");
    assert_eq!(read(&with, &[Key("a")], KEY), "about the array");
    assert_eq!(clear(&with, &[Key("a")], KEY), src);

    let both = set(&with, &[Key("a")], Trailing, "end");
    assert_eq!(both, "{\n  \"a\": // about the array\n    [1] // end\n}");
    assert_eq!(read(&both, &[Key("a")], KEY), "about the array");
    assert_eq!(read(&both, &[Key("a")], Trailing), "end");
}

#[test]
fn positions_that_do_not_exist() {
    let cases: &[(&str, &[Seg], crate::CommentSlot)] = &[
        ("[1, 2]", &[Index(0)], Trailing),
        ("[1, 2]", &[Index(1)], Leading),
        ("{\"a\": 1}", &[Key("a")], Trailing),
        ("{\"a\": 1}", &[Key("a")], KEY),
        ("[1]", &[Index(0)], KEY),
    ];
    for &(src, path, pos) in cases {
        let mut t = parse(src).unwrap();
        let EditError::Comment(err) = set_comment(&mut t, path, pos, "x").unwrap_err() else {
            panic!("a comment error")
        };
        assert!(
            matches!(err.kind, CommentErrorKind::NoSlot { .. }),
            "{src} {pos:?}"
        );
        assert_eq!(t.emit(), src, "a refused write changes nothing");

        remove_comment(&mut t, path, pos).unwrap();
        assert_eq!(t.emit(), src);
    }
}

#[test]
fn line_breaks_in_one_line_comments_are_refused() {
    let mut t = parse("{\n  \"a\":\n  1\n}").unwrap();
    for pos in [Trailing, KEY] {
        let EditError::Comment(err) = set_comment(&mut t, &[Key("a")], pos, "a\nb").unwrap_err()
        else {
            panic!("a comment error")
        };
        assert_eq!(err.kind, CommentErrorKind::LineBreak);
    }

    let EditError::Comment(err) = set_comment(&mut t, &[Key("a")], Leading, "a\rb").unwrap_err()
    else {
        panic!("a comment error")
    };
    assert_eq!(err.kind, CommentErrorKind::LineBreak);
    assert_eq!(t.emit(), "{\n  \"a\":\n  1\n}");
    set_comment(&mut t, &[Key("a")], Leading, "a\r\nb").unwrap();
    assert_eq!(t.emit(), "{\n  // a\n  // b\n  \"a\":\n  1\n}");
}

#[test]
fn handles_go_stale_after_an_edit() {
    let mut tree = parse("{\n  \"a\": 1,\n  \"b\": 2\n}").unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let b = o.get("b").unwrap().unwrap();
    b.set_leading_comment(&mut tree, "fresh").unwrap();

    let err = b.set_trailing_comment(&mut tree, "stale").unwrap_err();
    assert_eq!(err.kind, CommentErrorKind::StaleHandle);

    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let b = o.get("b").unwrap().unwrap();
    assert_eq!(b.leading_comment().as_deref(), Some("fresh"));
    b.set_trailing_comment(&mut tree, "now").unwrap();
    assert_eq!(
        tree.emit(),
        "{\n  \"a\": 1,\n  // fresh\n  \"b\": 2 // now\n}"
    );
    b.syntax();
}

#[test]
fn handle_api_round_trip() {
    let mut tree = parse("{\n  \"a\": [\n    1,\n    2\n  ]\n}").unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let a = o.get("a").unwrap().unwrap();
    a.set_leading_comment(&mut tree, "top").unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let a = o.get("a").unwrap().unwrap();

    a.set_key_comment(&mut tree, "opens").unwrap();
    assert_eq!(a.key_comment(), None, "the handle is of the older tree");
    a.remove_key_comment(&mut tree).unwrap_err();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let a = o.get("a").unwrap().unwrap();
    assert_eq!(a.key_comment().as_deref(), Some("opens"));
    a.remove_key_comment(&mut tree).unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let a = o.get("a").unwrap().unwrap();
    a.remove_leading_comment(&mut tree).unwrap();
    assert_eq!(tree.emit(), "{\n  \"a\": [\n    1,\n    2\n  ]\n}");
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let Some(Node::Array(arr)) = o.get("a").unwrap().unwrap().value() else {
        panic!()
    };
    let first = arr.elements().next().unwrap();
    first.set_trailing_comment(&mut tree, "one").unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let Some(Node::Array(arr)) = o.get("a").unwrap().unwrap().value() else {
        panic!()
    };
    let first = arr.elements().next().unwrap();
    assert_eq!(first.trailing_comment().as_deref(), Some("one"));
    first.set_leading_comment(&mut tree, "uno").unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let Some(Node::Array(arr)) = o.get("a").unwrap().unwrap().value() else {
        panic!()
    };
    let first = arr.elements().next().unwrap();
    first.remove_leading_comment(&mut tree).unwrap();
    let Some(Node::Object(o)) = ast::get(&tree, &[]).unwrap() else {
        panic!()
    };
    let Some(Node::Array(arr)) = o.get("a").unwrap().unwrap().value() else {
        panic!()
    };
    arr.elements()
        .next()
        .unwrap()
        .remove_trailing_comment(&mut tree)
        .unwrap();
    assert_eq!(tree.emit(), "{\n  \"a\": [\n    1,\n    2\n  ]\n}");
}

#[test]
fn comments_survive_every_other_edit() {
    let src = "{\n  // lead a\n  \"a\": 1, // trail a\n  // lead b\n  \"b\": 2 // trail b\n}\n";
    let mut t = parse(src).unwrap();
    crate::edit::set(&mut t, &[Key("a")], "10", &Default::default()).unwrap();
    crate::edit::insert_member(&mut t, &[], "c", "3", None, &Default::default()).unwrap();
    for (key, lead, trail) in [("a", "lead a", "trail a"), ("b", "lead b", "trail b")] {
        assert_eq!(
            crate::tests::common::comment(&t, &[Key(key)], Leading).unwrap(),
            lead
        );
        assert_eq!(
            crate::tests::common::comment(&t, &[Key(key)], Trailing).unwrap(),
            trail
        );
    }
}

#[test]
fn comment_readers_fail_for_an_item_that_does_not_resolve() {
    use crate::{Seg, ast, parse};
    let t = parse("{\"a\": 1, \"b\": [1], \"k\": 1, \"k\": 2}").unwrap();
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
fn a_replaced_comment_keeps_its_marker() {
    assert_eq!(
        set("[\n  1, // old\n  2\n]", &[Index(0)], Trailing, "new"),
        "[\n  1, // new\n  2\n]"
    );
    assert_eq!(
        set("[\n  1, /* old */\n  2\n]", &[Index(0)], Trailing, ""),
        "[\n  1, /* */\n  2\n]"
    );

    assert_eq!(
        set(
            "[\n  /* old */\n  // older\n  1\n]",
            &[Index(0)],
            Leading,
            "a\nb"
        ),
        "[\n  /* a */\n  /* b */\n  1\n]"
    );
    assert_eq!(
        set(
            "[\n  // old\n  /* older */\n  1\n]",
            &[Index(0)],
            Leading,
            "a\nb"
        ),
        "[\n  // a\n  // b\n  1\n]"
    );

    assert_eq!(
        set("{\n  \"a\": /* old */\n    [1]\n}", &[Key("a")], KEY, "new"),
        "{\n  \"a\": /* new */\n    [1]\n}"
    );

    assert_eq!(set("[1\n]", &[Index(0)], Trailing, "n"), "[1 // n\n]");
}

#[test]
fn block_marker_refuses_text_it_cannot_hold() {
    let mut t = parse("[\n  1, /* old */\n  2\n]").unwrap();
    let e = set_comment(&mut t, &[Index(0)], Trailing, "a */ b").unwrap_err();
    assert!(
        matches!(
            e,
            EditError::Comment(ref c) if matches!(c.kind, CommentErrorKind::BlockClose)
        ),
        "{e:?}"
    );
    assert!(e.to_string().contains("`*/`"), "{e}");
    assert_eq!(t.emit(), "[\n  1, /* old */\n  2\n]");

    assert_eq!(
        set("[\n  1, // old\n  2\n]", &[Index(0)], Trailing, "a */ b"),
        "[\n  1, // a */ b\n  2\n]"
    );
}

#[test]
fn reading_then_writing_a_comment_is_byte_identical_in_both_styles() {
    for src in [
        "[\n  1, // note\n  2\n]",
        "[\n  1, /* note */\n  2\n]",
        "[\n  // a\n  // b\n  1\n]",
        "[\n  /* a */\n  /* b */\n  1\n]",
        "{\n  \"a\": // k\n    [1]\n}",
        "{\n  \"a\": /* k */\n    [1]\n}",
    ] {
        let slots = if src.starts_with('{') {
            vec![(vec![Key("a")], KEY)]
        } else {
            vec![(vec![Index(0)], Leading), (vec![Index(0)], Trailing)]
        };
        for (path, slot) in slots {
            let t = parse(src).unwrap();
            let Some(text) = crate::tests::common::comment_opt(&t, &path, slot).unwrap() else {
                continue;
            };
            assert_eq!(set(src, &path, slot, &text), src, "{src:?} {slot:?}");
        }
    }
}

#[test]
fn removing_and_inserting_do_not_restyle_comments() {
    use crate::edit;
    let src = "{\n  /* a */\n  \"a\": 1, // ta\n  // b\n  \"b\": 2 /* tb */\n}\n";
    let mut t = parse(src).unwrap();
    edit::remove(&mut t, &[Key("a")]).unwrap();
    assert_eq!(t.emit(), "{\n  // b\n  \"b\": 2 /* tb */\n}\n");
    let mut t = parse(src).unwrap();
    edit::remove_with(&mut t, &[Key("b")], &crate::RemoveOptions::ITEM_ONLY).unwrap();
    assert!(t.emit().contains("/* a */") && t.emit().contains("// ta"));
}

#[test]
fn replacing_a_comment_keeps_its_padding_and_marker_spacing() {
    let a = [Key("a")];

    let cases: &[(&str, CommentSlot, &str, &str)] = &[
        (
            "{\n  \"a\": 1,   // x\n  \"b\": 2\n}\n",
            Trailing,
            "y",
            "{\n  \"a\": 1,   // y\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1,\t// x\n  \"b\": 2\n}\n",
            Trailing,
            "y",
            "{\n  \"a\": 1,\t// y\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1,//x\n  \"b\": 2\n}\n",
            Trailing,
            "y",
            "{\n  \"a\": 1,//y\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1, //x\n  \"b\": 2\n}\n",
            Trailing,
            "bar",
            "{\n  \"a\": 1, //bar\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1, /*x*/\n  \"b\": 2\n}\n",
            Trailing,
            "bar",
            "{\n  \"a\": 1, /*bar*/\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1,  /* x */\n  \"b\": 2\n}\n",
            Trailing,
            "bar",
            "{\n  \"a\": 1,  /* bar */\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1,  //\n  \"b\": 2\n}\n",
            Trailing,
            "bar",
            "{\n  \"a\": 1,  // bar\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1,  /**/\n  \"b\": 2\n}\n",
            Trailing,
            "bar",
            "{\n  \"a\": 1,  /* bar */\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1,  /* */\n  \"b\": 2\n}\n",
            Trailing,
            "bar",
            "{\n  \"a\": 1,  /* bar */\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\":  //\n  1\n}\n",
            KEY,
            "y",
            "{\n  \"a\":  // y\n  1\n}\n",
        ),
        (
            "//\n{\n  \"a\": 1\n}\n",
            Leading,
            "y",
            "// y\n{\n  \"a\": 1\n}\n",
        ),
        (
            "//\n//x\n{\n  \"a\": 1\n}\n",
            Leading,
            "p\nq",
            "//p\n//q\n{\n  \"a\": 1\n}\n",
        ),
        (
            "{\n  \"a\":   // x\n  1\n}\n",
            KEY,
            "y",
            "{\n  \"a\":   // y\n  1\n}\n",
        ),
        (
            "{\n  \"a\": {  //x\n    \"c\": 1\n  }\n}\n",
            KEY,
            "y",
            "{\n  \"a\": {  //y\n    \"c\": 1\n  }\n}\n",
        ),
        (
            "//x\n{\n  \"a\": 1\n}\n",
            Leading,
            "y",
            "//y\n{\n  \"a\": 1\n}\n",
        ),
        (
            "{\n  //x\n  //z\n  \"a\": 1\n}\n",
            Leading,
            "p\nq",
            "{\n  //p\n  //q\n  \"a\": 1\n}\n",
        ),
        (
            "{\n  /*x*/\n  \"a\": 1\n}\n",
            Leading,
            "y",
            "{\n  /*y*/\n  \"a\": 1\n}\n",
        ),
    ];
    for (src, slot, new, want) in cases {
        let path: &[Seg] = if *slot == Leading && src.starts_with("//") {
            &[]
        } else {
            &a
        };
        let t = parse(src).unwrap();
        let got = crate::tests::common::comment(&t, path, *slot).unwrap();
        let mut t = parse(src).unwrap();
        set_comment(&mut t, path, *slot, &got).unwrap();
        assert_eq!(t.emit(), *src, "set(get()) {src:?}");
        let mut t = parse(src).unwrap();
        set_comment(&mut t, path, *slot, new).unwrap();
        assert_eq!(t.emit(), *want, "{src:?} -> {new:?}");
    }
}

#[test]
fn a_comment_added_after_a_removal_gets_the_default_padding() {
    let src = "{\n  \"a\": 1,    // x\n  \"b\": 2\n}\n";
    let mut t = parse(src).unwrap();
    edit::remove_trailing_comment(&mut t, &[Key("a")]).unwrap();
    edit::set_trailing_comment(&mut t, &[Key("a")], "x").unwrap();
    assert_eq!(t.emit(), "{\n  \"a\": 1, // x\n  \"b\": 2\n}\n");
}

#[test]
fn a_fresh_comment_uses_the_default_convention() {
    let src = "{\n  \"a\": 1,\n  \"o\": {\n    \"b\": 2\n  }\n}\n";
    let a = [Key("a")];
    assert_eq!(
        set(src, &a, Trailing, "x"),
        "{\n  \"a\": 1, // x\n  \"o\": {\n    \"b\": 2\n  }\n}\n"
    );
    assert_eq!(
        set(src, &a, Trailing, ""),
        "{\n  \"a\": 1, //\n  \"o\": {\n    \"b\": 2\n  }\n}\n"
    );
    assert_eq!(
        set(src, &[Key("o")], KEY, "x"),
        "{\n  \"a\": 1,\n  \"o\": { // x\n    \"b\": 2\n  }\n}\n"
    );
    assert_eq!(
        set(src, &[Key("o"), Key("b")], Leading, "x\ny"),
        "{\n  \"a\": 1,\n  \"o\": {\n    // x\n    // y\n    \"b\": 2\n  }\n}\n"
    );
}
