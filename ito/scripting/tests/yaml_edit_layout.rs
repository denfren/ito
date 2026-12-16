use super::yaml_common::{cases, eval, raises};

#[test]
fn new_text_follows_the_documents_own_layout() {
    cases(&[
        (
            "a:\n    b: 1\n",
            r#"c:insert({"a"}, "c", {d = 1})"#,
            "a:\n    b: 1\n    c:\n        d: 1\n",
        ),
        (
            "a:\n- 1\n",
            r#"c:insert({}, "b", {2})"#,
            "a:\n- 1\nb:\n- 2\n",
        ),
        (
            "a:\n  - 1\n",
            r#"c:insert({}, "b", {2})"#,
            "a:\n  - 1\nb:\n  - 2\n",
        ),
        ("{ a: 1 }\n", r#"c:insert({}, "b", 2)"#, "{ a: 1, b: 2 }\n"),
        (
            "a: 'x'\n",
            r#"c:insert({}, "b", "y z")"#,
            "a: 'x'\nb: y z\n",
        ),
    ]);
}

#[test]
fn layout_overrides_the_sampled_widths_for_later_writes() {
    cases(&[
        (
            "a: 1\n",
            r#"c:layout({indent = 4}):set({"b"}, {c = {d = 1}})"#,
            "a: 1\nb:\n    c:\n        d: 1\n",
        ),
        (
            "a: 1\n",
            r#"c:layout({indent = 4, seq_indent = 0}):set({"b"}, {c = {1}})"#,
            "a: 1\nb:\n    c:\n    - 1\n",
        ),
        (
            "a: 1\n",
            r#"c:layout({indent = 3}):insert({}, "b", {x = 1})"#,
            "a: 1\nb:\n   x: 1\n",
        ),
        (
            "a:\n  b: 1\n",
            r#"c:layout({indent = 4}):layout({}):insert({"a"}, "c", {d = 1})"#,
            "a:\n  b: 1\n  c:\n    d: 1\n",
        ),
        (
            "a: 1\n",
            r#"c:layout({newline = "crlf"}):insert({}, "b", 2)"#,
            "a: 1\nb: 2\r\n",
        ),
    ]);
    for width in 1..=9 {
        let got = eval(
            "a: 1\n",
            &format!(
                r#"local c = yaml.edit(subject) c:layout({{indent = {width}}}):set({{"b"}}, {{c = 1}}) return c:to_string()"#
            ),
        );
        assert_eq!(got, format!("a: 1\nb:\n{}c: 1\n", " ".repeat(width)));
    }
}

#[test]
fn layout_options_are_checked_at_the_call() {
    for (opts, want) in [
        (
            "{indent = 0}",
            "yaml.edit: layout: indent 0 cannot be written",
        ),
        (
            "{seq_indent = 10}",
            "yaml.edit: layout: seq_indent 10 is too wide",
        ),
        (
            "{width = 4}",
            "yaml.edit: layout: bad option `width` (expected `indent`: integer >= 0, `newline`",
        ),
        ("{indent = \"4\"}", "yaml.edit: layout: bad option `indent`"),
        ("{newline = \"cr\"}", "bad option `newline`"),
        ("{pretty = true}", "bad option `pretty`"),
        ("4", "options must be a table"),
    ] {
        let e = raises("a: 1\n", &format!("yaml.edit(subject):layout({opts})"));
        assert!(e.contains(want), "{opts}: {e}");
    }
}

#[test]
fn reindent_rewrites_the_whole_document() {
    cases(&[
        (
            "a:\n    b: 1\n",
            r#"c:reindent({indent = 2})"#,
            "a:\n  b: 1\n",
        ),
        (
            "a:\n  b:\n  - 1\n",
            r#"c:reindent({indent = 4, seq_indent = 2})"#,
            "a:\n    b:\n      - 1\n",
        ),
        (
            "a:\n    b: 1\n",
            r#"c:layout({indent = 2}):reindent()"#,
            "a:\n  b: 1\n",
        ),
    ]);
    let e = raises("a: 1\n", r#"yaml.edit(subject):reindent({indent = 0})"#);
    assert!(
        e.contains("yaml.edit: reindent: indent 0 cannot be written"),
        "{e}"
    );
}

#[test]
fn fixers_rewrite_and_report() {
    for (subject, fixer, want, changed) in [
        (
            "a: yes\nb: No\n",
            "yaml11_bool_to_yaml12",
            "a: true\nb: false\n",
            2,
        ),
        ("a: 0755\n", "yaml11_octal_to_quoted", "a: '0755'\n", 1),
        (
            "a: 1:30\n",
            "yaml11_sexagesimal_to_quoted",
            "a: '1:30'\n",
            1,
        ),
        ("a: yes\n", "quote_yaml11_bool", "a: 'yes'\n", 1),
        (
            "a: on\nb: 0755\n",
            "quote_yaml11_hazards",
            "a: 'on'\nb: '0755'\n",
            2,
        ),
        (
            "a: 1   \nb: 2\n",
            "trim_trailing_whitespace",
            "a: 1\nb: 2\n",
            1,
        ),
        ("a: \"x\"\nb: \"z\"\n", "unquote_scalars", "a: x\nb: z\n", 2),
        ("a: \"x y\"\n", "prefer_single_quotes", "a: 'x y'\n", 1),
    ] {
        let got = eval(
            subject,
            &format!(
                r#"local c = yaml.edit(subject) local r = c:fix("{fixer}") return c:to_string() .. "|" .. r.changed"#
            ),
        );
        assert_eq!(got, format!("{want}|{changed}"), "{fixer} on {subject:?}");
    }
}

#[test]
fn a_clean_document_is_no_change_and_skipped_places_are_listed() {
    let got = eval(
        "a: 1\nb:\n  c: 2\n",
        r#"local c = yaml.edit(subject)
           local r = c:fix("trim_trailing_whitespace")
           return c:to_string() .. r.changed .. #r.skipped"#,
    );
    assert_eq!(got, "a: 1\nb:\n  c: 2\n00");
    let got = eval(
        "a: yes\nb: >\n  yes\n",
        r#"local c = yaml.edit(subject)
           local r = c:fix("yaml11_bool_to_yaml12")
           return c:to_string() .. "|" .. r.changed .. "|" .. #r.skipped"#,
    );
    assert!(got.starts_with("a: true\n"), "{got}");
    let e = raises("a: 1\n", r#"yaml.edit(subject):fix("polish")"#);
    assert!(e.contains("fix: unknown fixer `polish`"), "{e}");
}
