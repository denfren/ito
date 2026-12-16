use crate::edit::{self, TextEdit};
use crate::{Document, EditError, LayoutError, LayoutOptions, ParseOptions, Seg, Value, parse};
use pretty_assertions::assert_eq;

use Seg::Index as I;

#[allow(non_snake_case)]
fn K(s: &str) -> Seg<'_> {
    Seg::key(s)
}

fn on_tree(src: &str, f: impl FnOnce(&mut crate::SyntaxTree) -> Result<(), EditError>) -> String {
    let mut t = parse(src).unwrap();
    f(&mut t).unwrap();
    t.emit()
}

fn on_doc(src: &str, f: impl FnOnce(&mut Document) -> Result<(), EditError>) -> String {
    let mut d = Document::parse_recover(src);
    f(&mut d).unwrap();
    assert_eq!(Document::parse_recover(d.text()).text(), d.text());
    assert_eq!(
        d.structure_errors(),
        Document::parse_recover(d.text()).structure_errors()
    );
    d.text().to_string()
}

fn tree_err(
    src: &str,
    f: impl FnOnce(&mut crate::SyntaxTree) -> Result<(), EditError>,
) -> EditError {
    let mut t = parse(src).unwrap();
    let e = f(&mut t).unwrap_err();
    assert_eq!(t.emit(), src, "a refused edit leaves the tree untouched");
    e
}

#[test]
fn set_adds_a_missing_last_key_and_appends_at_the_length() {
    assert_eq!(
        on_tree("a = 1\n", |t| edit::set(
            t,
            &[K("b")],
            "2",
            &crate::LayoutOptions::default()
        )),
        "a = 1\nb = 2\n"
    );
    assert_eq!(
        on_tree("t = [1]\n", |t| edit::set(
            t,
            &[K("t"), I(1)],
            "2",
            &crate::LayoutOptions::default()
        )),
        "t = [1, 2]\n"
    );
    assert!(matches!(
        tree_err("a = 1\n", |t| edit::set(
            t,
            &[],
            "2",
            &crate::LayoutOptions::default()
        )),
        EditError::WrongKind(_)
    ));
}

#[test]
fn set_and_set_with_replace_a_value() {
    let src = "a = 1 # keep\nb = [1,\n 2]\n";
    assert_eq!(
        on_tree(src, |t| edit::set(
            t,
            &[K("a")],
            "\"x\"",
            &crate::LayoutOptions::default()
        )),
        "a = \"x\" # keep\nb = [1,\n 2]\n"
    );
    assert_eq!(
        on_doc(src, |d| d.set(
            &[K("a")],
            "\"x\"",
            &crate::LayoutOptions::default()
        )),
        "a = \"x\" # keep\nb = [1,\n 2]\n"
    );

    let l = LayoutOptions::default()
        .with_indent(4)
        .with_newline(crate::Newline::CrLf);
    let got = on_tree("a = 1\n", |t| edit::set(t, &[K("a")], "{\nk = 1\n}", &l));
    assert!(got.starts_with("a = {"), "{got:?}");
    let got = on_doc("a = 1\n", |d| d.set(&[K("a")], "{\nk = 1\n}", &l));
    assert!(got.starts_with("a = {"), "{got:?}");
}

#[test]
fn set_value_and_set_value_with() {
    let v = Value::from_iter([("k", 1), ("two words", 2)]);
    let want = "a = {\n  k = 1\n  \"two words\" = 2\n}\n";
    assert_eq!(
        on_tree("a = 1\n", |t| edit::set(
            t,
            &[K("a")],
            &v,
            &crate::LayoutOptions::default()
        )),
        want
    );
    assert_eq!(
        on_doc("a = 1\n", |d| d.set(
            &[K("a")],
            &v,
            &crate::LayoutOptions::default()
        )),
        want
    );
    let l = LayoutOptions::default().with_indent(4);
    let want = "a = {\n    k = 1\n    \"two words\" = 2\n}\n";
    assert_eq!(
        on_tree("a = 1\n", |t| edit::set(t, &[K("a")], &v, &l)),
        want
    );
    assert_eq!(on_doc("a = 1\n", |d| d.set(&[K("a")], &v, &l)), want);

    assert_eq!(
        on_tree("a = 1\n", |t| edit::set(
            t,
            &[K("a")],
            &Value::from("${x}\n"),
            &crate::LayoutOptions::default()
        )),
        "a = \"$${x}\\n\"\n"
    );
}

#[test]
fn insert_member_variants() {
    let src = "a = 1\nb = 2\n";
    assert_eq!(
        on_tree(src, |t| edit::insert_member(
            t,
            &[],
            "c",
            "3",
            None,
            &crate::LayoutOptions::default()
        )),
        "a = 1\nb = 2\nc = 3\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_member(
            &[],
            "c",
            "3",
            Some(1),
            &crate::LayoutOptions::default()
        )),
        "a = 1\nc = 3\nb = 2\n"
    );
    assert_eq!(
        on_tree(src, |t| edit::insert_member(
            t,
            &[],
            "c",
            "3",
            Some(0),
            &crate::LayoutOptions::default()
        )),
        "c = 3\na = 1\nb = 2\n"
    );

    let l = LayoutOptions::default().with_newline(crate::Newline::CrLf);
    assert_eq!(
        on_tree(src, |t| edit::insert_member(t, &[], "c", "3", None, &l)),
        "a = 1\nb = 2\nc = 3\r\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_member(&[], "c", "3", None, &l)),
        "a = 1\nb = 2\nc = 3\r\n"
    );

    assert_eq!(
        on_tree("o = { a = 1 }\n", |t| edit::insert_member(
            t,
            &[K("o")],
            "b",
            "2",
            None,
            &crate::LayoutOptions::default()
        )),
        "o = { a = 1, b = 2 }\n"
    );
    assert_eq!(
        on_tree("o = {\n  a = 1\n}\n", |t| edit::insert_member(
            t,
            &[K("o")],
            "b",
            "2",
            None,
            &crate::LayoutOptions::default()
        )),
        "o = {\n  a = 1\n  b = 2\n}\n"
    );

    assert_eq!(
        on_tree("b {\n  a = 1\n}\n", |t| edit::insert_member(
            t,
            &[K("b")],
            "c",
            "2",
            None,
            &crate::LayoutOptions::default()
        )),
        "b {\n  a = 1\n  c = 2\n}\n"
    );
}

#[test]
fn insert_member_value_variants() {
    let v = Value::Array(vec![1.into(), 2.into()]);
    let src = "a = 1\n";
    let want = "a = 1\nl = [1, 2]\n";
    assert_eq!(
        on_tree(src, |t| edit::insert_member(
            t,
            &[],
            "l",
            &v,
            None,
            &crate::LayoutOptions::default()
        )),
        want
    );
    assert_eq!(
        on_doc(src, |d| d.insert_member(
            &[],
            "l",
            &v,
            None,
            &crate::LayoutOptions::default()
        )),
        want
    );
    let l = LayoutOptions::default().with_align_equals(true);
    let src = "aaa = 1\n";
    let got = on_tree(src, |t| edit::insert_member(t, &[], "b", &v, None, &l));
    assert_eq!(got, "aaa = 1\nb   = [1, 2]\n");
    let got = on_doc(src, |d| d.insert_member(&[], "b", &v, None, &l));
    assert_eq!(got, "aaa = 1\nb   = [1, 2]\n");
}

#[test]
fn insert_element_variants() {
    let src = "t = [1, 3]\n";
    assert_eq!(
        on_tree(src, |t| edit::insert_element(
            t,
            &[K("t")],
            "2",
            Some(1),
            &crate::LayoutOptions::default()
        )),
        "t = [1, 2, 3]\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_element(
            &[K("t")],
            "4",
            None,
            &crate::LayoutOptions::default()
        )),
        "t = [1, 3, 4]\n"
    );
    assert_eq!(
        on_tree("t = []\n", |t| edit::insert_element(
            t,
            &[K("t")],
            "1",
            None,
            &crate::LayoutOptions::default()
        )),
        "t = [1]\n"
    );
    let multi = "t = [\n  1,\n  2,\n]\n";
    assert_eq!(
        on_tree(multi, |t| edit::insert_element(
            t,
            &[K("t")],
            "3",
            None,
            &crate::LayoutOptions::default()
        )),
        "t = [\n  1,\n  2,\n  3,\n]\n"
    );
    let l = LayoutOptions::default().with_indent(4);
    assert_eq!(
        on_tree("t = [\n  1,\n]\n", |t| edit::insert_element(
            t,
            &[K("t")],
            "2",
            None,
            &l
        )),
        "t = [\n  1,\n  2,\n]\n",
        "a neighbour's indentation wins over the option"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_element(&[K("t")], "9", Some(0), &l)),
        "t = [9, 1, 3]\n"
    );
}

#[test]
fn insert_element_value_variants() {
    let src = "t = [1]\n";
    assert_eq!(
        on_tree(src, |t| edit::insert_element(
            t,
            &[K("t")],
            &Value::from("x"),
            None,
            &crate::LayoutOptions::default()
        )),
        "t = [1, \"x\"]\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_element(
            &[K("t")],
            &Value::Null,
            Some(0),
            &crate::LayoutOptions::default()
        )),
        "t = [null, 1]\n"
    );
    let l = LayoutOptions::default();
    assert_eq!(
        on_tree(src, |t| edit::insert_element(
            t,
            &[K("t")],
            &Value::from(true),
            None,
            &l
        )),
        "t = [1, true]\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_element(
            &[K("t")],
            &Value::from(true),
            None,
            &l
        )),
        "t = [1, true]\n"
    );
}

#[test]
fn insert_item_variants() {
    let src = "a = 1\n";
    assert_eq!(
        on_tree(src, |t| edit::insert_item(
            t,
            &[],
            "b = 2",
            None,
            &crate::LayoutOptions::default()
        )),
        "a = 1\nb = 2\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_item(
            &[],
            "blk \"x\" {\n  k = 1\n}",
            Some(0),
            &crate::LayoutOptions::default()
        )),
        "blk \"x\" {\n  k = 1\n}\na = 1\n"
    );
    let l = LayoutOptions::default().with_newline(crate::Newline::CrLf);
    assert_eq!(
        on_tree("b {\n  a = 1\n}\n", |t| edit::insert_item(
            t,
            &[K("b")],
            "c = 2",
            None,
            &l
        )),
        "b {\n  a = 1\n  c = 2\r\n}\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_item(&[], "b = 2", None, &l)),
        "a = 1\nb = 2\r\n"
    );
}

const KEEP: crate::RemoveOptions = crate::RemoveOptions {
    comment: false,
    blank_before: crate::BlankPolicy::Collapse,
    blank_after: crate::BlankPolicy::Collapse,
};

#[test]
fn remove_takes_the_comment_lines_above_unless_comment_is_false() {
    let src = "# about a\na = 1 # why\nb = 2\n";
    assert_eq!(on_tree(src, |t| edit::remove(t, &[K("a")])), "b = 2\n");
    assert_eq!(on_doc(src, |d| d.remove(&[K("a")])), "b = 2\n");
    assert_eq!(
        on_tree(src, |t| edit::remove_with(t, &[K("a")], &KEEP)),
        "# about a\nb = 2\n"
    );
    assert_eq!(
        on_doc(src, |d| d.remove_with(&[K("a")], &KEEP)),
        "# about a\nb = 2\n"
    );
}

#[test]
fn rename_key_variants() {
    let src = "a = 1\nb {\n  x = 1\n}\no = { k = 1 }\n";
    assert_eq!(
        on_tree(src, |t| edit::rename_key(t, &[K("a")], "z")),
        "z = 1\nb {\n  x = 1\n}\no = { k = 1 }\n"
    );
    assert_eq!(
        on_doc(src, |d| d.rename_key(&[K("b")], "blk")),
        "a = 1\nblk {\n  x = 1\n}\no = { k = 1 }\n"
    );
    assert_eq!(
        on_tree(src, |t| edit::rename_key(t, &[K("o"), K("k")], "kk")),
        "a = 1\nb {\n  x = 1\n}\no = { kk = 1 }\n"
    );
}

#[test]
fn move_member_and_move_element_variants() {
    let src = "a = 1\nb = 2\nc = 3\n";
    assert_eq!(
        on_tree(src, |t| edit::move_member(
            t,
            &[K("a")],
            2,
            &crate::LayoutOptions::default()
        )),
        "b = 2\nc = 3\na = 1\n"
    );
    assert_eq!(
        on_doc(src, |d| d.move_member(
            &[K("c")],
            0,
            &crate::LayoutOptions::default()
        )),
        "c = 3\na = 1\nb = 2\n"
    );
    assert_eq!(
        on_tree(src, |t| edit::move_member(
            t,
            &[K("b")],
            1,
            &crate::LayoutOptions::default()
        )),
        src,
        "a no-op move"
    );
    let l = LayoutOptions::default().with_newline(crate::Newline::CrLf);
    let got = on_tree(src, |t| edit::move_member(t, &[K("a")], 2, &l));
    assert!(got.starts_with("b = 2\nc = 3\na = 1"), "{got:?}");
    let got = on_doc(src, |d| d.move_member(&[K("a")], 1, &l));
    assert!(got.starts_with("b = 2\na = 1"), "{got:?}");

    assert_eq!(
        on_tree("o = { a = 1, b = 2 }\n", |t| edit::move_member(
            t,
            &[K("o"), K("a")],
            1,
            &crate::LayoutOptions::default()
        )),
        "o = { b = 2, a = 1 }\n"
    );

    assert_eq!(
        on_tree("t = [1, 2, 3]\n", |t| edit::move_element(
            t,
            &[K("t"), I(0)],
            2,
            &crate::LayoutOptions::default()
        )),
        "t = [2, 3, 1]\n"
    );
    assert_eq!(
        on_doc("t = [1, 2, 3]\n", |d| d.move_element(
            &[K("t"), I(2)],
            0,
            &crate::LayoutOptions::default()
        )),
        "t = [3, 1, 2]\n"
    );
    assert!(matches!(
        tree_err("t = [1, 2, 3]\n", |t| edit::move_member(
            t,
            &[K("t"), I(0)],
            1,
            &crate::LayoutOptions::default()
        )),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        tree_err("a = 1\nb = 2\n", |t| edit::move_element(
            t,
            &[K("a")],
            1,
            &crate::LayoutOptions::default()
        )),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        tree_err("a = 1\nb = 2\n", |t| edit::move_member(
            t,
            &[],
            1,
            &crate::LayoutOptions::default()
        )),
        EditError::WrongKind(_)
    ));
}

#[test]
fn apply_installs_text_edits() {
    let src = "a = 1\nb = 2\n";
    let edits = vec![
        TextEdit {
            start: 4,
            end: 5,
            text: "10".into(),
        },
        TextEdit {
            start: 10,
            end: 11,
            text: "20".into(),
        },
    ];
    assert_eq!(
        on_tree(src, |t| edit::apply(t, edits.clone())),
        "a = 10\nb = 20\n"
    );
    assert_eq!(on_doc(src, |d| d.apply(edits.clone())), "a = 10\nb = 20\n");

    let t = parse(src).unwrap();
    let plan = edit::plan::set(src, &t, &[K("a")], "5", &LayoutOptions::default()).unwrap();
    assert_eq!(on_tree(src, |t| edit::apply(t, plan)), "a = 5\nb = 2\n");
}

#[test]
fn apply_refuses_overlapping_out_of_range_and_breaking_edits() {
    let src = "a = 1\nb = 2\n";
    let e = |start, end, text: &str| TextEdit {
        start,
        end,
        text: text.into(),
    };
    for edits in [
        vec![e(0, 3, "x"), e(2, 4, "y")],
        vec![e(0, 999, "")],
        vec![e(5, 2, "")],
    ] {
        assert!(matches!(
            tree_err(src, |t| edit::apply(t, edits)),
            EditError::InvalidEdits { .. }
        ),);
    }

    let mut t = parse("a = \"é\"\n").unwrap();
    assert!(matches!(
        edit::apply(&mut t, vec![e(6, 7, "")]).unwrap_err(),
        EditError::InvalidEdits { .. }
    ));

    let err = tree_err(src, |t| edit::apply(t, vec![e(4, 5, "{")]));
    assert!(matches!(err, EditError::WouldBreak { .. }), "{err:?}");
    let mut d = Document::parse_recover(src);
    assert!(matches!(
        d.apply(vec![e(4, 5, "{")]),
        Err(EditError::WouldBreak { .. })
    ));
    assert_eq!(d.text(), src);

    let err = tree_err(src, |t| edit::apply(t, vec![e(4, 5, "\"\\q\"")]));
    assert!(matches!(err, EditError::WouldBreak { .. }), "{err:?}");
}

#[test]
fn apply_may_fix_a_broken_document() {
    let mut d = Document::parse_recover("a = 1\nb = \"\\q\"\n");
    assert!(!d.diagnostics().is_empty());
    d.apply(vec![TextEdit {
        start: 10,
        end: 14,
        text: "\"ok\"".into(),
    }])
    .unwrap();
    assert_eq!(d.text(), "a = 1\nb = \"ok\"\n");
    assert!(d.diagnostics().is_empty());
}

#[test]
fn edit_errors() {
    let src = "a = 1\na = 2\nt = [1]\nb {\n}\nobj = { k = 1 }\n";
    let err = |f: &dyn Fn(&mut crate::SyntaxTree) -> Result<(), EditError>| {
        let mut t = parse(src).unwrap();
        let e = f(&mut t).unwrap_err();
        assert_eq!(t.emit(), src);
        e
    };
    assert_eq!(
        err(&|t| edit::set(t, &[K("zz"), K("y")], "1", &crate::LayoutOptions::default())),
        EditError::NotFound(crate::NotFound::new(vec![crate::SegBuf::from("zz")]))
    );
    assert_eq!(
        err(&|t| edit::remove(t, &[K("zz")])).to_string(),
        "nothing at $.\"zz\""
    );
    assert_eq!(
        err(&|t| edit::set(t, &[K("a")], "1", &crate::LayoutOptions::default())),
        EditError::AmbiguousKey(crate::AmbiguousKey::new(
            vec![],
            "a",
            crate::Occurrence::new(0, crate::TextRange::new(0.into(), 5.into())),
            crate::Occurrence::new(1, crate::TextRange::new(6.into(), 11.into())),
        ))
    );
    assert!(matches!(
        err(&|t| edit::insert_member(t, &[], "obj", "1", None, &crate::LayoutOptions::default())),
        EditError::KeyExists(e) if e.key == crate::KeyBuf::from("obj") && e.path.is_empty()
    ));
    assert!(matches!(
        err(&|t| edit::insert_member(t, &[K("obj")], "k", "1", None, &crate::LayoutOptions::default())),
        EditError::KeyExists(e) if e.key == crate::KeyBuf::from("k")
    ));
    assert!(matches!(
        err(&|t| edit::insert_element(t, &[K("t")], "1", Some(5), &crate::LayoutOptions::default())),
        EditError::IndexOutOfRange(e) if e.index == 5 && e.len == 1
    ));
    assert!(matches!(
        err(&|t| edit::insert_element(t, &[K("obj")], "1", None, &crate::LayoutOptions::default())),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        err(&|t| edit::insert_member(
            t,
            &[K("t")],
            "k",
            "1",
            None,
            &crate::LayoutOptions::default()
        )),
        EditError::WrongKind(_)
    ));
    assert!(matches!(
        err(&|t| edit::set(t, &[K("t")], "1 2", &crate::LayoutOptions::default())),
        EditError::InvalidInput(_)
    ));
    assert!(matches!(
        err(&|t| edit::insert_item(
            t,
            &[],
            "x = 1\ny = 2",
            None,
            &crate::LayoutOptions::default()
        )),
        EditError::InvalidInput(_)
    ));
    assert!(matches!(
        err(&|t| edit::set(t, &[K("t")], "}", &crate::LayoutOptions::default())),
        EditError::InvalidInput(_)
    ));
    assert_eq!(
        err(&|t| edit::rename_key(t, &[K("obj")], "two words")),
        EditError::InvalidInput(crate::InvalidInput::name(
            "two words",
            "a name here must be an identifier"
        ))
    );
    assert_eq!(
        err(&|t| edit::insert_member(
            t,
            &[],
            "no good",
            "1",
            None,
            &crate::LayoutOptions::default()
        )),
        EditError::InvalidInput(crate::InvalidInput::name(
            "no good",
            "a name here must be an identifier"
        ))
    );
    assert_eq!(err(&|t| edit::remove(t, &[])), EditError::RemoveRoot);
    assert_eq!(
        err(&|t| edit::set(
            t,
            &[K("obj")],
            "1",
            &LayoutOptions::default().with_indent(999)
        )),
        EditError::Layout(LayoutError::TooWide(
            crate::TooWide::check("indent", 999, 16).unwrap_err()
        ))
    );
    assert!(matches!(
        err(&|t| edit::move_member(t, &[K("obj")], 99, &crate::LayoutOptions::default())),
        EditError::IndexOutOfRange(_)
    ));
}

#[test]
fn a_path_through_an_unparsable_value_is_unparsable_value() {
    let src = "a = {\nb = 1\n";
    let mut d = Document::parse_recover(src);
    let e = d
        .set(&[K("a"), K("b")], "2", &crate::LayoutOptions::default())
        .unwrap_err();
    assert!(matches!(e, EditError::UnparsableValue { .. }), "{e:?}");
    assert_eq!(d.text(), src);
}

#[test]
fn edit_errors_display_and_classify() {
    use crate::{Classify, ErrorClass};
    let mut t = parse("a = 1\na = 2\nb = 1\n")
        .unwrap_or_else(|_| crate::parse_recover("a = 1\na = 2\nb = 1\n").0);
    let plain = LayoutOptions::default();
    let e = edit::set(&mut t, &[K("a")], "1", &plain).unwrap_err();
    assert_eq!(e.class(), ErrorClass::Ambiguous);
    assert!(e.to_string().contains("entry 0"), "{e}");
    let e = edit::rename_key(&mut t, &[K("b")], "a b").unwrap_err();
    assert_eq!(e.class(), ErrorClass::InvalidInput);
    assert!(e.to_string().contains("identifier"), "{e}");
    let e = edit::remove(&mut t, &[]).unwrap_err();
    assert!(e.to_string().contains("cannot be removed"));
    let e = edit::insert_member(&mut t, &[], "b", "1", None, &plain).unwrap_err();
    assert_eq!(e.class(), ErrorClass::Conflict);
    assert_eq!(e.to_string(), "key \"b\" already exists at $");

    let e = edit::set(
        &mut t,
        &[crate::Seg::Key(crate::Key::Integer(1))],
        "1",
        &plain,
    )
    .unwrap_err();
    assert!(matches!(e, EditError::UnsupportedKey(_)), "{e:?}");
    assert_eq!(e.class(), ErrorClass::InvalidInput);
}

#[test]
fn the_planners_use_the_options_the_tree_was_parsed_with() {
    let src = "a = 1\n";
    let plain = LayoutOptions::default();
    let deep = "((((1))))";
    let t = parse(src).unwrap();
    assert!(edit::plan::set(src, &t, &[K("a")], deep, &plain).is_ok());
    let shallow = ParseOptions::default().with_max_depth(3);
    let t = crate::parse_with(src, &shallow).unwrap();
    let r = edit::plan::set(src, &t, &[K("a")], deep, &plain);
    assert!(matches!(r, Err(EditError::InvalidInput(_))), "{r:?}");

    let mut t = crate::parse_with(src, &shallow).unwrap();
    assert!(edit::set(&mut t, &[K("a")], deep, &plain).is_err());
    assert_eq!(t.parse_options(), &shallow);
}

#[test]
fn a_document_edits_with_the_options_it_was_parsed_with() {
    let shallow = ParseOptions::default().with_max_depth(3);
    let mut d = Document::parse_recover_with("a = 1\n", &shallow);
    assert_eq!(d.options(), &shallow);
    let e = d
        .set(&[K("a")], "((((1))))", &crate::LayoutOptions::default())
        .unwrap_err();
    assert!(matches!(e, EditError::InvalidInput(_)), "{e:?}");
    assert_eq!(d.text(), "a = 1\n");
    let mut roomy = Document::parse_recover("a = 1\n");
    roomy
        .set(&[K("a")], "((((1))))", &crate::LayoutOptions::default())
        .unwrap();
}

#[test]
fn document_parse_strict_and_strict_with() {
    assert!(Document::parse("a = 1\n").is_ok());
    assert!(Document::parse("a = \n").is_err());
    let o = ParseOptions::default().with_max_depth(1);
    assert!(Document::parse_with("a {\n}\n", &o).is_ok());
    assert!(Document::parse_with("a {\nb {\n}\n}\n", &o).is_err());
}

#[test]
fn document_accessors() {
    let d = Document::parse_recover("a = 1\n???\n");
    assert_eq!(d.text(), "a = 1\n???\n");
    assert_eq!(d.tree().emit(), d.text());
    assert_eq!(d.structure_errors().len(), 1);
    assert_eq!(d.diagnostics().len(), 1);
    let _ = d.root();
    assert_eq!(d.body().attributes_named("a").count(), 1);
    assert!(d.value().is_err());
    assert!(d.get(&[K("a")]).unwrap().is_some());
    assert!(d.get(&[K("nope")]).unwrap().is_none());
    let ok = Document::parse_recover("a = 1\n");
    assert_eq!(ok.value().unwrap(), Value::from_iter([("a", 1)]));
    let dup = Document::parse_recover("a = 1\na = 2\n");
    assert!(dup.value().is_err());
    let last = crate::DecodeOptions::default().with_duplicate_keys(crate::DuplicateKeys::Last);
    assert_eq!(dup.value_with(&last).unwrap(), Value::from_iter([("a", 2)]));
}

#[test]
fn a_planner_that_trips_over_a_broken_document_is_refused_not_an_internal_error() {
    let mut d = Document::parse_recover("k{c=");
    let e = d
        .insert_member(&[], "zz", "1", None, &crate::LayoutOptions::default())
        .unwrap_err();
    assert!(matches!(e, EditError::Unrepresentable(_)), "{e:?}");
    assert_eq!(
        crate::Classify::class(&e),
        crate::ErrorClass::Unrepresentable
    );
    assert_eq!(d.text(), "k{c=");
}

#[test]
fn template_parse_of_the_wrong_kind_of_text_keeps_the_text() {
    use crate::ast::Template;
    for (text, heredoc) in [
        ("", true),
        ("x", true),
        ("é", false),
        ("", false),
        ("abc", false),
    ] {
        let kind = if heredoc {
            crate::ast::TemplateKind::Heredoc
        } else {
            crate::ast::TemplateKind::Quoted
        };
        let t = Template::parse(text, kind);
        assert_eq!(t.tree().emit(), text);
        assert!(!t.errors().is_empty(), "{text:?}");
    }
}

#[test]
fn a_byte_order_mark_stays_first_and_does_not_block_edits() {
    let src = "\u{FEFF}a = 1\nb = 2\n";
    assert_eq!(
        on_doc(src, |d| d.insert_member(
            &[],
            "n",
            "0",
            Some(0),
            &crate::LayoutOptions::default()
        )),
        "\u{FEFF}n = 0\na = 1\nb = 2\n"
    );
    assert_eq!(
        on_doc(src, |d| d.insert_item(
            &[],
            "n = 0",
            Some(0),
            &crate::LayoutOptions::default()
        )),
        "\u{FEFF}n = 0\na = 1\nb = 2\n"
    );
    assert_eq!(on_doc(src, |d| d.remove(&[K("a")])), "\u{FEFF}b = 2\n");
    assert_eq!(
        on_doc(src, |d| d.move_member(
            &[K("a")],
            1,
            &crate::LayoutOptions::default()
        )),
        "\u{FEFF}b = 2\na = 1\n"
    );
    assert_eq!(
        on_doc(src, |d| d.set_leading_comment(&[K("a")], "note")),
        "\u{FEFF}# note\na = 1\nb = 2\n"
    );
}

#[test]
fn a_byte_order_mark_before_a_comment_survives_removal_and_rewriting() {
    let src = "\u{FEFF}# about a\na = 1\nb = 2\n";
    assert_eq!(on_doc(src, |d| d.remove(&[K("a")])), "\u{FEFF}b = 2\n");
    assert_eq!(
        on_doc(src, |d| d.set_leading_comment(&[K("a")], "new")),
        "\u{FEFF}# new\na = 1\nb = 2\n"
    );
    assert_eq!(
        on_doc(src, |d| d.remove_leading_comment(&[K("a")])),
        "\u{FEFF}a = 1\nb = 2\n"
    );

    assert_eq!(
        on_doc(src, |d| d.insert_member(
            &[],
            "n",
            "0",
            Some(0),
            &crate::LayoutOptions::default()
        )),
        "\u{FEFF}n = 0\n# about a\na = 1\nb = 2\n"
    );
}

#[test]
fn planners_produce_what_the_edit_functions_produce() {
    use edit::plan;
    let src = "# about a\na = 1 # t\nb = [1, 2]\no = { k = 1 }\nblk \"x\" {\n  c = 3\n}\n";
    let l = LayoutOptions::default().with_indent(4);
    let o = &l;
    let v = Value::from_iter([("n", 1)]);
    let tree = parse(src).unwrap();

    let case = |name: &str,
                plan: plan::Plan,
                run: &dyn Fn(&mut crate::SyntaxTree) -> Result<(), EditError>| {
        let mut planned = parse(src).unwrap();
        edit::apply(&mut planned, plan.unwrap_or_else(|e| panic!("{name}: {e}"))).unwrap();
        let mut direct = parse(src).unwrap();
        run(&mut direct).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(planned.emit(), direct.emit(), "{name}");
        assert_ne!(planned.emit(), src, "{name} changed nothing");
    };

    case("set", plan::set(src, &tree, &[K("a")], "2", o), &|t| {
        edit::set(t, &[K("a")], "2", &l)
    });
    case("set_value", plan::set(src, &tree, &[K("a")], &v, o), &|t| {
        edit::set(t, &[K("a")], &v, &l)
    });
    case(
        "insert_member",
        plan::insert_member(src, &tree, &[], "z", "1", None, o),
        &|t| edit::insert_member(t, &[], "z", "1", None, &l),
    );
    case(
        "insert_member_value",
        plan::insert_member(src, &tree, &[K("o")], "z", &Value::from(1), Some(0), o),
        &|t| edit::insert_member(t, &[K("o")], "z", &Value::from(1), Some(0), &l),
    );
    case(
        "insert_element",
        plan::insert_element(src, &tree, &[K("b")], "3", None, o),
        &|t| edit::insert_element(t, &[K("b")], "3", None, &l),
    );
    case(
        "insert_element_value",
        plan::insert_element(src, &tree, &[K("b")], &Value::from("s"), Some(1), o),
        &|t| edit::insert_element(t, &[K("b")], &Value::from("s"), Some(1), &l),
    );
    case(
        "insert_item",
        plan::insert_item(src, &tree, &[], "z = 1", Some(0), o),
        &|t| edit::insert_item(t, &[], "z = 1", Some(0), &l),
    );
    case("remove", plan::remove(src, &tree, &[K("a")]), &|t| {
        edit::remove(t, &[K("a")])
    });
    case(
        "remove_with_comment_false",
        plan::remove_with(src, &tree, &[K("a")], &KEEP),
        &|t| edit::remove_with(t, &[K("a")], &KEEP),
    );
    case(
        "rename_key",
        plan::rename_key(src, &tree, &[K("a")], "z"),
        &|t| edit::rename_key(t, &[K("a")], "z"),
    );
    case(
        "move_member",
        plan::move_member(src, &tree, &[K("a")], 2, o),
        &|t| edit::move_member(t, &[K("a")], 2, &l),
    );
    case(
        "sort_members",
        plan::sort_members(src, &tree, &[], edit::SortOrder::Descending, o),
        &|t| edit::sort_members(t, &[], edit::SortOrder::Descending, &l),
    );
    case(
        "set_leading_comment",
        plan::set_leading_comment(src, &tree, &[K("b")], "new"),
        &|t| edit::set_leading_comment(t, &[K("b")], "new"),
    );
    case(
        "remove_leading_comment",
        plan::remove_leading_comment(src, &tree, &[K("a")]),
        &|t| edit::remove_leading_comment(t, &[K("a")]),
    );
    case(
        "set_trailing_comment",
        plan::set_trailing_comment(src, &tree, &[K("b")], "new"),
        &|t| edit::set_trailing_comment(t, &[K("b")], "new"),
    );
    case(
        "remove_trailing_comment",
        plan::remove_trailing_comment(src, &tree, &[K("a")]),
        &|t| edit::remove_trailing_comment(t, &[K("a")]),
    );
    case(
        "set_key_comment",
        plan::set_key_comment(src, &tree, &[K("blk"), K("x")], "kc"),
        &|t| edit::set_key_comment(t, &[K("blk"), K("x")], "kc"),
    );

    let with_key = "blk \"x\" { # kc\n  c = 3\n}\n";
    let t = parse(with_key).unwrap();
    let edits = plan::remove_key_comment(with_key, &t, &[K("blk"), K("x")]).unwrap();
    let mut planned = parse(with_key).unwrap();
    edit::apply(&mut planned, edits).unwrap();
    let mut direct = parse(with_key).unwrap();
    edit::remove_key_comment(&mut direct, &[K("blk"), K("x")]).unwrap();
    assert_eq!(planned.emit(), direct.emit());
    assert_eq!(planned.emit(), "blk \"x\" {\n  c = 3\n}\n");

    assert_eq!(t.emit(), with_key);
    assert_eq!(tree.emit(), src);
}
