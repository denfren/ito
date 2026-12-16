use crate::edit::{insert_element, insert_member, remove, set};
use crate::{ParseErrorKind, ParseOptions, Seg, Value, ast, parse, parse_recover_with, parse_with};
use pretty_assertions::assert_eq;

fn lax() -> ParseOptions {
    ParseOptions::default().with_allow_trailing_commas(true)
}

const SAMPLE: &str =
    "{\n  \"a\": [1, 2, 3,],\n  \"b\": {\"c\": 1,},\n  \"d\": [],\n  \"e\": {},\n}\n";

#[test]
fn strict_by_default() {
    let e = parse(SAMPLE).unwrap_err();
    assert_eq!(e.message, "trailing comma is not allowed");
    assert!(matches!(e.kind, ParseErrorKind::Syntax));
    assert!(!ParseOptions::default().allow_trailing_commas);
    assert!(parse("[1,]").is_err());
    assert!(parse("{\"a\":1,}").is_err());
}

#[test]
fn accepted_and_round_trips() {
    let t = parse_with(SAMPLE, &lax()).unwrap();
    assert_eq!(t.emit(), SAMPLE);
    for s in [
        "[1,]",
        "[1, /* c */ ]",
        "{\"a\": 1, // c\n}",
        "[[1,],]",
        "[\n  1,\n  2,\n]",
    ] {
        assert_eq!(parse_with(s, &lax()).unwrap().emit(), s, "{s:?}");
    }
}

#[test]
fn still_rejects_commas_without_an_item() {
    for s in [
        "[,]",
        "[1,,]",
        "{,}",
        "{\"a\":1,,}",
        "[,1]",
        "{\"a\":1 ,, \"b\":2}",
    ] {
        assert!(parse_with(s, &lax()).is_err(), "{s:?}");
    }
}

#[test]
fn decodes_like_the_strict_text() {
    let t = parse_with(SAMPLE, &lax()).unwrap();
    let v = Value::from_tree(&t).unwrap();
    let strict = Value::parse("{\"a\":[1,2,3],\"b\":{\"c\":1},\"d\":[],\"e\":{}}").unwrap();
    assert_eq!(v, strict);
    assert!(
        ast::get(&t, &[Seg::key("a"), Seg::Index(2)])
            .unwrap()
            .is_some()
    );
    assert!(
        ast::get(&t, &[Seg::key("a"), Seg::Index(3)])
            .unwrap()
            .is_none()
    );
}

#[test]
fn recovery_reports_nothing_when_allowed() {
    let (_, errs) = parse_recover_with(SAMPLE, &lax());
    assert!(errs.is_empty(), "{errs:?}");
    let (_, errs) = parse_recover_with(SAMPLE, &ParseOptions::default());
    assert_eq!(errs.len(), 3);
}

fn edited(src: &str, f: impl FnOnce(&mut crate::SyntaxTree)) -> String {
    let mut t = parse_with(src, &lax()).unwrap();
    f(&mut t);
    let out = t.emit();
    parse_with(&out, &lax()).unwrap_or_else(|e| panic!("invalid {out:?}: {e}"));
    out
}

#[test]
fn append_keeps_the_trailing_comma() {
    let d = Default::default();
    assert_eq!(
        edited("[1, 2,]", |t| insert_element(t, &[], "3", None, &d)
            .unwrap()),
        "[1, 2, 3,]"
    );
    assert_eq!(
        edited("[\n  1,\n  2,\n]", |t| insert_element(
            t,
            &[],
            "3",
            None,
            &d
        )
        .unwrap()),
        "[\n  1,\n  2,\n  3,\n]"
    );
    assert_eq!(
        edited("{\n  \"a\": 1, // one\n}", |t| insert_member(
            t,
            &[],
            "b",
            "2",
            None,
            &d
        )
        .unwrap()),
        "{\n  \"a\": 1, // one\n  \"b\": 2,\n}"
    );
    assert_eq!(
        edited("{\"a\": 1,}", |t| insert_member(t, &[], "b", "2", None, &d)
            .unwrap()),
        "{\"a\": 1, \"b\": 2,}"
    );
}

#[test]
fn insert_in_the_middle_and_without_trailing_comma_unchanged() {
    let d = Default::default();
    assert_eq!(
        edited("[1, 2,]", |t| insert_element(t, &[], "9", Some(0), &d)
            .unwrap()),
        "[9, 1, 2,]"
    );

    assert_eq!(
        edited("[1, 2]", |t| insert_element(t, &[], "3", None, &d).unwrap()),
        "[1, 2, 3]"
    );
}

#[test]
fn set_and_remove_work_on_trailing_comma_trees() {
    let d = Default::default();
    assert_eq!(
        edited("[1, 2,]", |t| set(t, &[Seg::Index(1)], "5", &d).unwrap()),
        "[1, 5,]"
    );
    let out = edited("[\n  1,\n  2,\n]", |t| remove(t, &[Seg::Index(1)]).unwrap());
    assert_eq!(out, "[\n  1,\n]");
    let out = edited("[1, 2,]", |t| remove(t, &[Seg::Index(0)]).unwrap());
    assert_eq!(out, "[2,]");
}

#[test]
fn a_strict_tree_stays_strict_under_edits() {
    let mut t = parse("[1, 2]").unwrap();
    insert_element(&mut t, &[], "3", None, &Default::default()).unwrap();
    assert_eq!(t.emit(), "[1, 2, 3]");
    assert!(!t.parse_options().allow_trailing_commas);
}
