use crate::edit::{self, TriviaOptions};
use crate::tests::common::{comment, remove_comment, set_comment};
use crate::{CommentErrorKind, CommentSlot, EditError, Seg, Seg::Index, ast, parse};
use itocore::TriviaErrorKind;
use pretty_assertions::assert_eq;

const KEY: CommentSlot = CommentSlot::Key;

#[allow(non_snake_case)]
fn Key(k: &str) -> Seg<'_> {
    Seg::key(k)
}

fn v(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|s| s.to_string()).collect()
}

fn read(src: &str, path: &[Seg]) -> String {
    comment(&parse(src).unwrap(), path, KEY).unwrap()
}

fn set(src: &str, path: &[Seg], text: &str) -> String {
    let mut t = parse(src).unwrap();
    set_comment(&mut t, path, KEY, text).unwrap_or_else(|e| panic!("{e}"));
    let out = t.emit();
    parse(&out).unwrap_or_else(|e| panic!("invalid JSON {out:?}: {e}"));
    out
}

fn clear(src: &str, path: &[Seg]) -> String {
    let mut t = parse(src).unwrap();
    remove_comment(&mut t, path, KEY).unwrap();
    t.emit()
}

#[test]
fn opener_comment_of_an_object_member() {
    let src = "{\n  \"a\": { // about a\n    \"x\": 1\n  }\n}";
    assert_eq!(read(src, &[Key("a")]), "about a");
    assert_eq!(set(src, &[Key("a")], "new"), src.replace("about a", "new"));
    assert_eq!(
        clear(src, &[Key("a")]),
        "{\n  \"a\": {\n    \"x\": 1\n  }\n}"
    );
    let bare = "{\n  \"a\": {\n    \"x\": 1\n  }\n}";
    assert_eq!(set(bare, &[Key("a")], "hi"), src.replace("about a", "hi"));
    assert_eq!(set(bare, &[Key("a")], ""), src.replace(" about a", ""));
    assert_eq!(clear(bare, &[Key("a")]), bare, "nothing to clear");
}

#[test]
fn opener_comment_of_an_array_member() {
    let src = "{\n  \"a\": [ /* about a */\n    1\n  ]\n}";
    assert_eq!(read(src, &[Key("a")]), "about a", "block comments read too");
    assert_eq!(
        set(src, &[Key("a")], "x"),
        "{\n  \"a\": [ /* x */\n    1\n  ]\n}"
    );
}

#[test]
fn opener_comment_of_the_root() {
    assert_eq!(read("{ // top\n  \"a\": 1\n}", &[]), "top");
    assert_eq!(read("[ // top\n  1\n]", &[]), "top");
    assert_eq!(
        set("{\n  \"a\": 1\n}\n", &[], "top"),
        "{ // top\n  \"a\": 1\n}\n"
    );
    assert_eq!(clear("[ // top\n  1\n]\n", &[]), "[\n  1\n]\n");
}

#[test]
fn opener_comment_of_an_array_element() {
    let src = "[\n  [ // first\n    1\n  ],\n  { // second\n    \"a\": 1\n  },\n  3\n]";
    assert_eq!(read(src, &[Index(0)]), "first");
    assert_eq!(read(src, &[Index(1)]), "second");
    assert_eq!(
        set(src, &[Index(0)], "uno"),
        src.replace("first", "uno"),
        "the second element is not touched"
    );
    assert_eq!(read(src, &[Index(2)]), "", "a scalar has none");
}

#[test]
fn opener_comment_nested_and_next_to_other_slots() {
    let src = "{\n  // lead\n  \"a\": { // open a\n    \"b\": [ // open b\n      1\n    ] // trail b\n  } // trail a\n}";
    assert_eq!(read(src, &[Key("a")]), "open a");
    assert_eq!(read(src, &[Key("a"), Key("b")]), "open b");
    let out = set(src, &[Key("a"), Key("b")], "new b");
    assert_eq!(out, src.replace("open b", "new b"));
    let t = parse(src).unwrap();
    assert_eq!(
        comment(&t, &[Key("a")], CommentSlot::Leading).unwrap(),
        "lead"
    );
    assert_eq!(
        comment(&t, &[Key("a"), Key("b")], CommentSlot::Trailing).unwrap(),
        "trail b"
    );
    assert_eq!(
        comment(&t, &[Key("a")], CommentSlot::Trailing).unwrap(),
        "trail a"
    );
}

#[test]
fn opener_comment_with_crlf() {
    let src = "{\r\n  \"a\": { // c\r\n    \"x\": 1\r\n  }\r\n}\r\n";
    assert_eq!(read(src, &[Key("a")]), "c");
    assert_eq!(set(src, &[Key("a")], "d"), src.replace("// c", "// d"));
    assert_eq!(
        clear(src, &[Key("a")]),
        "{\r\n  \"a\": {\r\n    \"x\": 1\r\n  }\r\n}\r\n"
    );
}

#[test]
fn opener_comment_of_an_empty_container_and_the_gap_inside() {
    let src = "{\n  \"a\": [ // c\n    // inside\n  ]\n}";
    assert_eq!(read(src, &[Key("a")]), "c");
    let t = parse(src).unwrap();
    assert_eq!(
        ast::trivia_inside(&t, &[Key("a")]).unwrap().unwrap(),
        ["    // inside"],
        "the opener's line is not in the gap"
    );
}

#[test]
fn opener_comment_is_not_the_key_comment_when_the_value_starts_later() {
    let src = "{\n  \"a\": // key\n  [ // open\n    1\n  ]\n}";
    assert_eq!(read(src, &[Key("a")]), "key");
    assert_eq!(set(src, &[Key("a")], "k2"), src.replace("// key", "// k2"));
}

#[test]
fn opener_comment_where_there_is_no_slot() {
    for (src, path) in [
        ("{\"a\": {\"x\": 1}}", vec![Key("a")]),
        ("{\"a\": { \"x\": 1 }}", vec![Key("a")]),
        ("{\"a\": 1}", vec![Key("a")]),
        ("[1, [2]]", vec![Index(1)]),
        ("{ /* c */ \"a\": 1 }", vec![]),
        ("{}", vec![]),
        ("[1]", vec![Index(0)]),
    ] {
        assert_eq!(read(src, &path), "", "{src}");
        let mut t = parse(src).unwrap();
        let EditError::Comment(err) = set_comment(&mut t, &path, KEY, "x").unwrap_err() else {
            panic!("a comment error: {src}")
        };
        assert!(matches!(err.kind, CommentErrorKind::NoSlot { .. }), "{src}");
        assert_eq!(t.emit(), src, "a refused write changes nothing");
        remove_comment(&mut t, &path, KEY).unwrap();
        assert_eq!(t.emit(), src);
    }
}

#[test]
fn opener_comment_get_then_set_is_the_identity() {
    for src in [
        "{ // a\n  \"a\": 1\n}\n",
        "[ /* a */\n  1\n]\n",
        "{\r\n  \"k\": [ // a\r\n    1\r\n  ]\r\n}",
        "[\n  { //\n    \"x\": 1\n  }\n]",
    ] {
        let t = parse(src).unwrap();
        let path: Vec<Seg> = if src.contains("\"k\"") {
            vec![Key("k")]
        } else if src.starts_with("[\n") {
            vec![Index(0)]
        } else {
            vec![]
        };
        let text = comment(&t, &path, KEY).unwrap();
        let out = set(src, &path, &text);

        assert_eq!(out, src, "{src}");
    }
}

fn comma(src: &str, path: &[Seg]) -> Option<Vec<String>> {
    ast::trivia_comma(&parse(src).unwrap(), path).unwrap()
}

fn set_comma(src: &str, path: &[Seg], lines: &[&str]) -> Result<String, EditError> {
    let mut t = parse(src).unwrap();
    edit::set_trivia_comma(&mut t, path, &v(lines))?;
    parse(&t.emit()).unwrap_or_else(|e| panic!("invalid JSON {:?}: {e}", t.emit()));
    Ok(t.emit())
}

fn trivia_kind(e: EditError) -> TriviaErrorKind {
    match e {
        EditError::Trivia(t) => t.kind,
        other => panic!("not a trivia error: {other}"),
    }
}

#[test]
fn comma_gap_with_a_block_comment() {
    let src = "[1 /* c */ , 2]";
    assert_eq!(comma(src, &[Index(0)]).unwrap(), v(&[" /* c */ "]));
    assert_eq!(
        set_comma(src, &[Index(0)], &[" /* d */ "]).unwrap(),
        "[1 /* d */ , 2]"
    );
    assert_eq!(set_comma(src, &[Index(0)], &[]).unwrap(), "[1, 2]");
    assert_eq!(comma("[1, 2]", &[Index(0)]).unwrap(), v(&[]));
    assert_eq!(
        set_comma("[1, 2]", &[Index(0)], &[" /* n */"]).unwrap(),
        "[1 /* n */, 2]"
    );

    let o = "{\"a\": 1 /* c */, \"b\": 2}";
    assert_eq!(comma(o, &[Key("a")]).unwrap(), v(&[" /* c */"]));
}

#[test]
fn comma_gap_with_a_line_comment_and_newline() {
    let src = "[\n  1 // c\n  , 2\n]";
    assert_eq!(comma(src, &[Index(0)]).unwrap(), v(&[" // c", "  "]));
    assert_eq!(
        set_comma(src, &[Index(0)], &[" // d", "  "]).unwrap(),
        "[\n  1 // d\n  , 2\n]"
    );
    assert_eq!(
        set_comma(src, &[Index(0)], &["", "  // own line", "  "]).unwrap(),
        "[\n  1\n  // own line\n  , 2\n]"
    );

    let e = set_comma(src, &[Index(0)], &[" // d"]).unwrap_err();
    assert!(matches!(
        trivia_kind(e),
        TriviaErrorKind::SwallowsFollowing { line: 1, .. }
    ));

    let t = parse(src).unwrap();
    assert_eq!(
        comment(&t, &[Index(0)], CommentSlot::Trailing).unwrap(),
        "c"
    );
}

#[test]
fn comma_gap_in_leading_comma_style() {
    let src = "{ \"a\": 1\n, \"b\": 2\n, \"c\": 3\n}";
    assert_eq!(comma(src, &[Key("a")]).unwrap(), v(&["", ""]));
    assert_eq!(comma(src, &[Key("b")]).unwrap(), v(&["", ""]));
    assert_eq!(comma(src, &[Key("c")]), None, "no comma after the last");
    assert_eq!(
        set_comma(src, &[Key("a")], &["  // why", ""]).unwrap(),
        "{ \"a\": 1  // why\n, \"b\": 2\n, \"c\": 3\n}"
    );

    for key in ["a", "b"] {
        let got = comma(src, &[Key(key)]).unwrap();
        let got: Vec<&str> = got.iter().map(String::as_str).collect();
        assert_eq!(set_comma(src, &[Key(key)], &got).unwrap(), src);
    }
}

#[test]
fn comma_gap_of_the_last_item() {
    let src = "[1, 2]";
    assert_eq!(comma(src, &[Index(1)]), None);
    let e = set_comma(src, &[Index(1)], &[" "]).unwrap_err();
    assert_eq!(trivia_kind(e), TriviaErrorKind::NoGap);

    assert_eq!(
        ast::trivia_after(&parse("[1, 2 /* z */]").unwrap(), &[Index(1)])
            .unwrap()
            .unwrap(),
        v(&[" /* z */"])
    );

    assert_eq!(comma("1", &[]), None, "a document value has no comma");
    let t = parse("[1]").unwrap();
    assert!(
        ast::trivia_comma(&t, &[Index(5)])
            .unwrap_err()
            .is_not_found()
    );
}

#[test]
fn comma_gap_in_compact_json() {
    let src = "{\"a\":1,\"b\":2}";
    assert_eq!(comma(src, &[Key("a")]).unwrap(), v(&[]));
    assert_eq!(
        set_comma(src, &[Key("a")], &[" "]).unwrap(),
        "{\"a\":1 ,\"b\":2}"
    );
    assert_eq!(
        set_comma(src, &[Key("a")], &["/*c*/"]).unwrap(),
        "{\"a\":1/*c*/,\"b\":2}"
    );

    for lines in [&["// c"][..], &["", ""][..]] {
        let e = set_comma(src, &[Key("a")], lines).unwrap_err();
        assert_eq!(trivia_kind(e), TriviaErrorKind::NoGap, "{lines:?}");
    }

    assert_eq!(
        set_comma("[1\n, 2]", &[Index(0)], &["", "  "]).unwrap(),
        "[1\n  , 2]"
    );
}

#[test]
fn comma_gap_strict_mode_takes_whitespace_only() {
    let strict = TriviaOptions::default().with_comments(false);
    let mut t = parse("[1 , 2]").unwrap();
    let e =
        edit::set_trivia_comma_with(&mut t, &[Index(0)], &v(&["/* c */"]), &strict).unwrap_err();
    assert!(matches!(
        trivia_kind(e),
        TriviaErrorKind::CommentsDisabled { .. }
    ));
    assert_eq!(t.emit(), "[1 , 2]");
    edit::set_trivia_comma_with(&mut t, &[Index(0)], &v(&["   "]), &strict).unwrap();
    assert_eq!(t.emit(), "[1   , 2]");
}

#[test]
fn comma_gap_refuses_what_is_not_trivia() {
    let src = "[1 , 2]";
    let e = set_comma(src, &[Index(0)], &[" 3 "]).unwrap_err();
    assert!(matches!(trivia_kind(e), TriviaErrorKind::NotTrivia { .. }));
    let e = set_comma(src, &[Index(0)], &[","]).unwrap_err();
    assert!(matches!(trivia_kind(e), TriviaErrorKind::NotTrivia { .. }));
    let e = set_comma(src, &[Index(0)], &["a\nb"]).unwrap_err();
    assert_eq!(trivia_kind(e), TriviaErrorKind::LineBreak);
    let e = set_comma(src, &[Index(0)], &["/* open"]).unwrap_err();
    assert!(matches!(trivia_kind(e), TriviaErrorKind::NotTrivia { .. }));
}

#[test]
fn comma_gap_with_crlf() {
    let src = "[\r\n  1 // c\r\n  , 2\r\n]";
    assert_eq!(comma(src, &[Index(0)]).unwrap(), v(&[" // c", "  "]));
    assert_eq!(
        set_comma(src, &[Index(0)], &[" // d", "  "]).unwrap(),
        "[\r\n  1 // d\r\n  , 2\r\n]"
    );
}

#[test]
fn comma_gap_and_gap_after_are_different_gaps() {
    let src = "[1 /* a */ , /* b */ 2]";
    let t = parse(src).unwrap();
    assert_eq!(
        ast::trivia_comma(&t, &[Index(0)]).unwrap().unwrap(),
        v(&[" /* a */ "])
    );
    assert_eq!(
        ast::trivia_after(&t, &[Index(0)]).unwrap().unwrap(),
        v(&[" /* b */ "])
    );
}
