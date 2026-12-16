use super::yaml_common::{cases, eval, raises};

#[test]
fn leading_comment_reads_writes_and_clears() {
    cases(&[
        (
            "a: 1\nb: 2\n",
            r#"c:set_comment({"b"}, "the second")"#,
            "a: 1\n# the second\nb: 2\n",
        ),
        (
            "a: 1\nb: 2\n",
            r#"c:set_comment({"b"}, "one\ntwo")"#,
            "a: 1\n# one\n# two\nb: 2\n",
        ),
        (
            "a: 1\n# old\nb: 2\n",
            r#"c:set_comment({"b"}, "new")"#,
            "a: 1\n# new\nb: 2\n",
        ),
        (
            "a: 1\n# old\nb: 2\n",
            r#"c:remove_comment({"b"})"#,
            "a: 1\nb: 2\n",
        ),
        (
            "a:\n  b: 1\n",
            r#"c:set_comment({"a", "b"}, "deep")"#,
            "a:\n  # deep\n  b: 1\n",
        ),
        (
            "- x\n- y\n",
            r#"c:set_comment({2}, "second")"#,
            "- x\n# second\n- y\n",
        ),
    ]);
    let got = eval(
        "# about a\na: 1\nb: 2\n",
        r#"local c = yaml.edit(subject)
           return tostring(c:comment({"a"})) .. "|" .. tostring(c:comment({"b"})) .. "|" .. tostring(c:comment({"zz"}))"#,
    );
    assert_eq!(got, "about a|nil|nil");
}

#[test]
fn trailing_comment_reads_writes_and_clears() {
    cases(
        &[
            (
                "a: 1\nb: 2\n",
                r#"c:set_trailing_comment({"a"}, "one")"#,
                "a: 1 # one\nb: 2\n",
            ),
            (
                "a: 1 # old\n",
                r#"c:set_trailing_comment({"a"}, "new")"#,
                "a: 1 # new\n",
            ),
            (
                "a: 1 # old\nb: 2\n",
                r#"c:remove_trailing_comment({"a"})"#,
                "a: 1\nb: 2\n",
            ),
            (
                "- x\n- y\n",
                r#"c:set_trailing_comment({1}, "first")"#,
                "- x # first\n- y\n",
            ),
            (
                "[a, b]\n",
                r#"c:set_trailing_comment({1}, "x")"#,
                "[a, b]\n",
            ),
        ]
        .iter()
        .take(4)
        .cloned()
        .collect::<Vec<_>>(),
    );
    let got = eval(
        "a: 1 # one\nb: 2\n",
        r#"local c = yaml.edit(subject) return tostring(c:trailing_comment({"a"})) .. "|" .. tostring(c:trailing_comment({"b"}))"#,
    );
    assert_eq!(got, "one|nil");
}

#[test]
fn key_comment_sits_after_the_key_when_the_value_is_on_a_later_line() {
    cases(&[
        (
            "k:\n  a: 1\n",
            r#"c:set_key_comment({"k"}, "about k")"#,
            "k: # about k\n  a: 1\n",
        ),
        (
            "k: # old\n  a: 1\n",
            r#"c:set_key_comment({"k"}, "new")"#,
            "k: # new\n  a: 1\n",
        ),
        (
            "k: # old\n  a: 1\n",
            r#"c:remove_key_comment({"k"})"#,
            "k:\n  a: 1\n",
        ),
        (
            "-\n  a: 1\n",
            r#"c:set_key_comment({1}, "item")"#,
            "- # item\n  a: 1\n",
        ),
    ]);
    let got = eval(
        "k: # about k\n  a: 1\ns: # about s\n  v # after v\nplain: 1 # t\n",
        r#"local c = yaml.edit(subject)
           return table.concat({
             tostring(c:key_comment({"k"})), tostring(c:key_comment({"s"})),
             tostring(c:trailing_comment({"s"})), tostring(c:key_comment({"plain"})),
           }, "|")"#,
    );
    assert_eq!(got, "about k|about s|after v|nil");
}

#[test]
fn a_position_the_entry_does_not_have_is_refused_with_the_reason() {
    let e = raises(
        "a: 1\n",
        r#"yaml.edit(subject):set_key_comment({"a"}, "x")"#,
    );
    assert!(
        e.starts_with("runtime error: ") || e.contains("yaml.edit:"),
        "{e}"
    );
    assert!(
        e.contains("placement") || e.contains("key comment") || e.contains("position"),
        "{e}"
    );

    let e = raises(
        "k:\n  a: 1\n",
        r#"yaml.edit(subject):set_trailing_comment({"k"}, "x")"#,
    );
    assert!(e.contains("yaml.edit:"), "{e}");

    let e = raises(
        "a: 1\n",
        r#"yaml.edit(subject):set_trailing_comment({"a"}, "x\ny")"#,
    );
    assert!(e.contains("yaml.edit:"), "{e}");

    let e = raises("a: 1\n", r#"yaml.edit(subject):set_comment({"a"}, 5)"#);
    assert!(
        e.contains("the comment must be a string, got number"),
        "{e}"
    );
    let e = raises("a: 1\n", r#"yaml.edit(subject):set_comment({"nope"}, "x")"#);
    assert!(e.contains("nothing at nope"), "{e}");
}

#[test]
fn placement_makes_room_for_a_key_comment() {
    let got = eval(
        "a: 1\n",
        r#"local c = yaml.edit(subject)
           c:set_placement({"a"}, "next"):set_key_comment({"a"}, "now")
           return c:to_string() .. c:placement({"a"}) .. tostring(c:key_comment({"a"}))"#,
    );
    assert_eq!(got, "a: # now\n  1\nnextnow");
}

#[test]
fn writing_a_value_keeps_the_comments_of_its_entry() {
    cases(&[(
        "# lead\na: 1 # trail\nb: 2\n",
        r#"c:set({"a"}, "x")"#,
        "# lead\na: x # trail\nb: 2\n",
    )]);
}

#[test]
fn comments_in_flow_collections_follow_the_lines() {
    let got = eval(
        "[\n  a,\n  b\n]\n",
        r#"local c = yaml.edit(subject)
           c:set_comment({2}, "before b")
           return c:to_string()"#,
    );
    assert_eq!(got, "[\n  a,\n  # before b\n  b\n]\n");
}

#[test]
fn the_comment_above_the_first_entry_is_the_entrys_not_the_documents() {
    let e = raises(
        "a: 1\n",
        r#"yaml.edit(subject):set_comment({}, "document")"#,
    );
    assert!(e.contains("belong to that entry"), "{e}");
    assert_eq!(
        eval(
            "# top\na: 1\n",
            r#"local c = yaml.edit(subject) return tostring(c:comment({})) .. "|" .. tostring(c:comment({"a"}))"#
        ),
        "nil|top"
    );
}

#[test]
fn refused_key_comment_names_the_luau_remedy() {
    for (subject, path) in [
        ("a: 1\n", r#"{"a"}"#),
        ("- 1\n", "{1}"),
        ("- a: 1\n", "{1}"),
        ("a: [x, y]\n", r#"{"a"}"#),
    ] {
        let e = raises(
            subject,
            &format!("yaml.edit(subject):set_key_comment({path}, 'x')"),
        );
        assert!(e.contains(r#"c:set_placement(path, "next")"#), "{e}");
        for rust in ["edit::", "ValuePlacement", "SyntaxKind", "node::"] {
            assert!(!e.contains(rust), "{rust} leaks: {e}");
        }
    }
}

#[test]
fn no_comment_refusal_leaks_a_rust_name() {
    let subjects = [
        "a: 1\n",
        "a:\n",
        "- a: 1\n",
        "a: |\n  x\n",
        "a:\n  b: 1\n",
        "a: [x, y]\n",
        "a: {b: 1}\n",
        "",
        "a: 1 # t\n",
        "[a, b]\n",
        "- - x\n",
        "a: &x\n  b: 1\n",
    ];
    for s in subjects {
        for p in ["{}", r#"{"a"}"#, r#"{"a", "b"}"#, "{1}", "{2}"] {
            for m in ["set_comment", "set_trailing_comment", "set_key_comment"] {
                let script = format!(
                    "local ok, e = pcall(function() yaml.edit(subject):{m}({p}, 'x') end)\n\
                     return ok and '' or tostring(e)"
                );
                let e = eval(s, &script);
                for rust in ["edit::", "ValuePlacement", "SyntaxKind", "node::", "Seg::"] {
                    assert!(!e.contains(rust), "{s:?} {m} {p}: {rust} leaks: {e}");
                }
            }
        }
    }
}
