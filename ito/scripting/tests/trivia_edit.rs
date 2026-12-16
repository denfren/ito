use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::json::register(&lua).unwrap();
    crate::scripting::yaml::register(&lua).unwrap();
    crate::scripting::toml::register(&lua).unwrap();
    crate::scripting::hcl::register(&lua).unwrap();
    lua
}

const FORMATS: [&str; 4] = ["yaml", "json", "toml", "hcl"];

fn open_expr(fmt: &str) -> String {
    match fmt {
        "json" => "json.edit(subject, { comments = true })".into(),
        "hcl" => "hcl.edit(subject)".into(),
        f => format!("{f}.edit(subject)"),
    }
}

fn run(fmt: &str, text: &str, body: &str) -> Result<String, String> {
    run_with(&open_expr(fmt), text, body)
}

fn run_with(open: &str, text: &str, body: &str) -> Result<String, String> {
    let lua = lua();
    lua.globals().set("subject", text).unwrap();
    let script = format!("local c = {open}\n{body}");
    lua.load(&script).eval::<String>().map_err(|e| {
        let e = e.to_string();
        let line = e.lines().next().unwrap_or("");
        line.trim_start_matches("runtime error: ").to_string()
    })
}

fn ok(fmt: &str, text: &str, body: &str) -> String {
    run(fmt, text, body).unwrap_or_else(|e| panic!("[{fmt}] {e}\n{body}"))
}

fn err(fmt: &str, text: &str, body: &str) -> String {
    match run(fmt, text, body) {
        Ok(v) => panic!("[{fmt}] expected an error, got {v:?}\n{body}"),
        Err(e) => e,
    }
}

fn doc(fmt: &str, spec: &str) -> String {
    let toks: Vec<&str> = spec.split_whitespace().collect();
    let expanded: Vec<&str> = toks
        .iter()
        .flat_map(|t| {
            if t.chars().all(|c| c == 'b') {
                vec!["b"; t.len()]
            } else {
                vec![*t]
            }
        })
        .collect();
    let last_item = expanded
        .iter()
        .rposition(|t| t.chars().all(|c| c.is_ascii_uppercase()))
        .unwrap();
    let mut out = String::new();
    if fmt == "json" {
        out.push_str("{\n");
    }
    for (i, t) in expanded.iter().enumerate() {
        if *t == "b" {
            out.push('\n');
        } else if let Some(c) = t.strip_prefix('#') {
            let marker = if fmt == "json" { "//" } else { "#" };
            let pad = if fmt == "json" { "  " } else { "" };
            out.push_str(&format!("{pad}{marker} {c}\n"));
        } else {
            let k = t.to_lowercase();
            match fmt {
                "yaml" => out.push_str(&format!("{k}: 1\n")),
                "hcl" => out.push_str(&format!("{k} = 1\n")),
                "toml" => out.push_str(&format!("[{k}]\nx = 1\n")),
                _ => out.push_str(&format!(
                    "  \"{k}\": 1{}\n",
                    if i == last_item { "" } else { "," }
                )),
            }
        }
    }
    if fmt == "json" {
        out.push_str("}\n");
    }
    out
}

const READ: &str = r#"return table.concat(c:trivia_before({"b"}), "|") .. ";" .. table.concat(c:trivia_after({"a"}), "|") .. ";" .. table.concat(c:trivia_after({"b"}), "|") .. ";" .. table.concat(c:trivia_before({"a"}), "|")"#;

#[test]
fn a_gap_reads_as_lines_and_both_sides_name_the_same_one() {
    for fmt in FORMATS {
        let text = doc(fmt, "#h A b #B B #E");
        let (pad, marker) = if fmt == "json" {
            ("  ", "//")
        } else {
            ("", "#")
        };
        let m = |c: &str| format!("{pad}{marker} {c}");
        let want = format!("|{b};|{b};{e};{h}", b = m("B"), e = m("E"), h = m("h"));
        assert_eq!(ok(fmt, &text, READ), want, "{fmt}");
    }
}

#[test]
fn set_writes_the_lines_and_empty_is_no_trivia() {
    for fmt in FORMATS {
        let text = doc(fmt, "A B");
        let marker = if fmt == "json" { "  //" } else { "#" };
        let set = format!(
            r#"c:set_trivia_before({{"b"}}, {{"{marker} a", "", "{marker} b"}}) return c:to_string()"#
        );
        assert_eq!(ok(fmt, &text, &set), doc(fmt, "A #a b #b B"), "{fmt}");
        let clear = r#"c:set_trivia_before({"b"}, {}) return c:to_string()"#;
        assert_eq!(
            ok(fmt, &doc(fmt, "A b #x B"), clear),
            doc(fmt, "A B"),
            "{fmt}"
        );

        let marker = if fmt == "json" { "  //" } else { "#" };
        let after =
            format!(r#"c:set_trivia_after({{"a"}}, {{"{marker} z"}}) return c:to_string()"#);
        assert_eq!(ok(fmt, &text, &after), doc(fmt, "A #z B"), "{fmt}");
    }
}

#[test]
fn set_of_get_is_the_identity_and_returns_the_cursor() {
    for fmt in FORMATS {
        let text = doc(fmt, "#h A b #x b B bb #y C b #z");
        let body = r#"
            for _, p in ipairs({ {"a"}, {"b"}, {"c"} }) do
              for _, k in ipairs({ "trivia_before", "trivia_after" }) do
                local got = c[k](c, p)
                c["set_" .. k](c, p, got)
              end
            end
            return c:to_string()"#;
        assert_eq!(ok(fmt, &text, body), text, "{fmt}");
    }
}

#[test]
fn no_gap_and_nothing_there_read_as_nil_and_an_empty_gap_as_empty() {
    for fmt in FORMATS {
        let text = doc(fmt, "A B");

        let body = r#"return tostring(#c:trivia_before({"a"})) .. tostring(c:trivia_inside({"a"})) .. tostring(c:trivia_before({"nope"}))"#;
        assert_eq!(ok(fmt, &text, body), "0nilnil", "{fmt}");
    }
}

#[test]
fn an_ambiguous_path_raises_on_a_trivia_read_as_on_a_comment_read() {
    for (fmt, text) in [
        ("yaml", "a: 1\nd: 1\nd: 2\n"),
        ("json", "{\"a\": 1,\n\"d\": 1,\n\"d\": 2}"),
        ("hcl", "a = 1\nd = 1\nd = 2\n"),
    ] {
        let e = err(fmt, text, r#"return tostring(c:trivia_before({"d"}))"#);
        assert!(e.contains("more than once"), "{fmt}: {e}");

        assert_eq!(
            ok(fmt, text, r#"return tostring(#c:trivia_before({3}))"#),
            "0",
            "{fmt}"
        );
    }
}

#[test]
fn trivia_of_an_empty_container_is_inside() {
    let cases = [
        ("yaml", "a: {\n  # c\n}\n", r#"{"a"}"#, "  # c"),
        (
            "json",
            "{\n  \"a\": [\n    // c\n  ]\n}\n",
            r#"{"a"}"#,
            "    // c",
        ),
        ("hcl", "a {\n  # c\n}\n", r#"{{"a"}}"#, "  # c"),
        ("toml", "# only\n", "{}", "# only"),
    ];
    for (fmt, text, path, line) in cases {
        let body = format!(r#"return table.concat(c:trivia_inside({path}), "|")"#);
        assert_eq!(ok(fmt, text, &body), line, "{fmt}");
    }

    let out = ok(
        "toml",
        "",
        r##"c:set_trivia_inside({}, {"# hi", "", "# there"}) return c:to_string()"##,
    );
    assert_eq!(out, "# hi\n\n# there\n");
}

#[test]
fn refused_writes_are_luau_errors_with_the_cause() {
    for fmt in FORMATS {
        let text = doc(fmt, "A B");
        let e = err(fmt, &text, r#"c:set_trivia_before({"b"}, {"b = 3"})"#);
        assert!(
            e.contains("cannot set trivia") && e.contains("line 1") && e.contains("column 1"),
            "{fmt}: {e}"
        );
        let e = err(fmt, &text, r##"c:set_trivia_before({"b"}, {"# a\n# b"})"##);
        assert!(e.contains("line break"), "{fmt}: {e}");
        let e = err(fmt, &text, r##"c:set_trivia_before({"b"}, "# a")"##);
        assert!(
            e.contains("set_trivia_before: expected (path, lines)") && e.contains("got string"),
            "{fmt}: {e}"
        );
        let e = err(fmt, &text, r##"c:set_trivia_before({"b"}, {"# a", 3})"##);
        assert!(e.contains("entry 2 is a number"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:set_trivia_before({"b"})"#);
        assert!(e.contains("the lines are missing"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:set_trivia_before({"b"}, nil)"#);
        assert!(e.contains("the lines are missing"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:trivia_before({"b"}, {})"#);
        assert!(
            e.contains("unexpected argument #2 (takes at most 1)"),
            "{fmt}: {e}"
        );
    }
}

#[test]
fn a_blank_line_after_a_keep_scalar_changes_the_value() {
    let e = err(
        "yaml",
        "a: |+\n  x\n",
        r#"c:set_trivia_after({"a"}, {"", ""})"#,
    );
    assert!(
        e.contains("cannot set trivia") && e.contains("content"),
        "{e}"
    );
}

#[test]
fn strict_json_takes_blank_lines_but_no_comment_lines() {
    let text = "{\n  \"a\": 1,\n  \"b\": 2\n}\n";
    let open = "json.edit(subject)";
    let ok_ = run_with(
        open,
        text,
        r#"c:set_trivia_before({"b"}, {""}) return c:to_string()"#,
    );
    assert_eq!(ok_.unwrap(), "{\n  \"a\": 1,\n\n  \"b\": 2\n}\n");
    let e = run_with(open, text, r#"c:set_trivia_before({"b"}, {"// x"})"#).unwrap_err();
    assert_eq!(e, "json.edit: comments need { comments = true }");

    let e = run_with(open, text, r#"c:set_comment({"b"}, "x")"#).unwrap_err();
    assert_eq!(e, "json.edit: comments need { comments = true }");
}

#[test]
fn yaml_documents_are_addressed_like_everywhere_else() {
    let text = "a: 1\n# end\n---\n# top\nb: 2\n";
    let body = r##"
        local d2 = c:document(2)
        local out = table.concat(d2:trivia_before({}), "|") .. ";" .. table.concat(c:document(1):trivia_after({}), "|")
        d2:set_trivia_before({}, {"# moved"})
        return out .. ";" .. c:to_string()"##;
    assert_eq!(
        ok("yaml", text, body),
        "# end;# end;a: 1\n# moved\n---\n# top\nb: 2\n"
    );

    let body = r#"return table.concat(c:trivia_after({}), "|")"#;
    assert_eq!(ok("yaml", text, body), "# end");
}

#[test]
fn comments_read_set_and_remove_are_three_methods() {
    for fmt in FORMATS {
        let text = doc(fmt, "A B");
        let body = r#"
            c:set_comment({"b"}, "about b")
            local a = tostring(c:comment({"b"}))
            c:remove_comment({"b"})
            c:remove_comment({"b"}) -- not there: succeeds
            return a .. "|" .. tostring(c:comment({"b"})) .. "|" .. c:to_string()"#;
        assert_eq!(ok(fmt, &text, body), format!("about b|nil|{text}"), "{fmt}");

        let e = err(fmt, &text, r#"c:comment({"b"}, "x")"#);
        assert!(
            e.contains("unexpected argument #2 (takes at most 1)"),
            "{fmt}: {e}"
        );
        let e = err(fmt, &text, r#"c:set_comment({"b"}, nil)"#);
        assert!(e.contains("use remove_comment"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:set_comment({"b"})"#);
        assert!(e.contains("use remove_comment"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:set_comment({"b"}, 5)"#);
        assert!(
            e.contains("the comment must be a string, got number"),
            "{fmt}: {e}"
        );
        let e = err(fmt, &text, r#"c:remove_comment({"b"}, "x")"#);
        assert!(
            e.contains("unexpected argument #2 (takes at most 1)"),
            "{fmt}: {e}"
        );
    }
}

const REMOVE_CASES: [(&str, &str, &str); 11] = [
    ("A b B b C", "", "A b C"),
    ("A bb B bb C", "", "A b C"),
    ("A b #B B b C", "", "A b C"),
    ("#h b #B B C", "", "#h b C"),
    ("A bb B bb C", r#"{ blank_before = "remove" }"#, "A b C"),
    (
        "A bb B bb C",
        r#"{ blank_before = "remove", blank_after = "remove" }"#,
        "A C",
    ),
    ("A b #B B b C", "{ comment = false }", "A b #B b C"),
    ("A b B", "", "A"),
    ("A b B b", "", "A b"),
    ("B b C", "", "C"),
    ("b B b C", "", "b C"),
];

#[test]
fn remove_options_follow_the_plan_table() {
    for fmt in FORMATS {
        for (before, opts, after) in REMOVE_CASES {
            let body = format!(
                r#"c:remove({{"b"}}, {}) return c:to_string()"#,
                if opts.is_empty() { "nil" } else { opts }
            );
            assert_eq!(
                ok(fmt, &doc(fmt, before), &body),
                doc(fmt, after),
                "[{fmt}] {before} {opts}"
            );
        }
    }
}

#[test]
fn remove_false_leaves_a_side_alone() {
    for fmt in FORMATS {
        let body = r#"c:remove({"b"}, { blank_before = false }) return c:to_string()"#;
        assert_eq!(
            ok(fmt, &doc(fmt, "A bb B bb C"), body),
            doc(fmt, "A bb b C"),
            "{fmt}"
        );
        let body = r#"c:remove({"b"}, { blank_before = false, blank_after = false, comment = false }) return c:to_string()"#;
        assert_eq!(
            ok(fmt, &doc(fmt, "A bb #B B bb C"), body),
            doc(fmt, "A bb #B bb C"),
            "{fmt}"
        );
    }
}

#[test]
fn remove_options_are_checked() {
    for fmt in FORMATS {
        let text = doc(fmt, "A B");
        let e = err(fmt, &text, r#"c:remove({"b"}, { keep_comments = true })"#);
        assert!(
            e.contains("bad option `keep_comments`")
                && e.contains(r#"`blank_before`: "collapse" | "remove" | false"#)
                && e.contains("`comment`: boolean"),
            "{fmt}: {e}"
        );
        let e = err(fmt, &text, r#"c:remove({"b"}, { blank_after = true })"#);
        assert!(e.contains("bad option `blank_after`"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:remove({"b"}, { blank_after = "all" })"#);
        assert!(e.contains("bad option `blank_after`"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:remove({"b"}, 3)"#);
        assert!(e.contains("options must be a table"), "{fmt}: {e}");
        let e = err(fmt, &text, r#"c:remove({"b"}, {}, 3)"#);
        assert!(
            e.contains("unexpected argument #3 (takes at most 2)"),
            "{fmt}: {e}"
        );
    }
}

#[test]
fn json_key_comment_is_also_the_comment_after_an_opener() {
    let text = "{\n  \"a\": { // open\n    \"x\": [ // inner\n      1\n    ]\n  }\n}\n";
    let body = r#"
        local out = c:key_comment({"a"}) .. "|" .. c:key_comment({"a", "x"})
        c:set_key_comment({"a"}, "new")
        c:remove_key_comment({"a", "x"})
        return out .. "|" .. c:to_string()"#;
    assert_eq!(
        ok("json", text, body),
        "open|inner|{\n  \"a\": { // new\n    \"x\": [\n      1\n    ]\n  }\n}\n"
    );

    let body = r#"return c:key_comment({}) .. "|" .. c:key_comment({1})"#;
    assert_eq!(
        ok("json", "[ // top\n  [ // el\n    1\n  ]\n]", body),
        "top|el"
    );

    let e = err(
        "json",
        "{\"a\": {\"x\": 1}}",
        r#"c:set_key_comment({"a"}, "x")"#,
    );
    assert!(e.contains("no line end after"), "{e}");
    let body = r#"return tostring(c:key_comment({"a"}))"#;
    assert_eq!(ok("json", "{\"a\": {\"x\": 1}}", body), "nil");
}

#[test]
fn json_trivia_comma_reads_sets_and_refuses() {
    let open = "json.edit(subject, { comments = true })";
    let text = "[1 /* c */ , 2]";
    let body = r#"
        local g = c:trivia_comma({1})
        c:set_trivia_comma({1}, {" /* d */ "})
        return table.concat(g, "|") .. ";" .. c:to_string() .. ";" .. tostring(c:trivia_comma({2}))"#;
    assert_eq!(
        run_with(open, text, body).unwrap(),
        " /* c */ ;[1 /* d */ , 2];nil"
    );

    let text = "[\n  1 // c\n  , 2\n]";
    let body = r#"return table.concat(c:trivia_comma({1}), "|")"#;
    assert_eq!(run_with(open, text, body).unwrap(), " // c|  ");
    let e = run_with(open, text, r#"c:set_trivia_comma({1}, {" // d"})"#).unwrap_err();
    assert!(e.contains("swallow the comma"), "{e}");

    let e = run_with(open, "[1, 2]", r#"c:set_trivia_comma({2}, {" "})"#).unwrap_err();
    assert!(e.contains("no comma follows"), "{e}");

    let strict = "json.edit(subject)";
    assert_eq!(
        run_with(
            strict,
            "[1 , 2]",
            r#"c:set_trivia_comma({1}, {"  "}) return c:to_string()"#
        )
        .unwrap(),
        "[1  , 2]"
    );
    let e = run_with(strict, "[1 , 2]", r#"c:set_trivia_comma({1}, {"/* x */"})"#).unwrap_err();
    assert_eq!(e, "json.edit: comments need { comments = true }");

    for fmt in ["yaml", "toml", "hcl"] {
        let e = err(fmt, &doc(fmt, "A B"), r#"c:trivia_comma({"a"})"#);
        assert!(e.contains("trivia_comma"), "{fmt}: {e}");
    }
}

fn with_duplicate(fmt: &str) -> &'static str {
    match fmt {
        "yaml" => "a: 1\nd: 1\nd: 2\n",
        "json" => "{\"a\": 1,\n\"d\": 1,\n\"d\": 2}",
        _ => "a = 1\nd = 1\nd = 2\n",
    }
}

#[test]
fn a_missing_path_and_a_path_through_a_scalar_read_nil_in_every_format() {
    let methods = [
        "comment",
        "trailing_comment",
        "key_comment",
        "trivia_before",
        "trivia_after",
        "trivia_inside",
    ];
    for fmt in FORMATS {
        let text = with_duplicate(fmt);
        for m in methods {
            if fmt == "toml" && m == "key_comment" {
                continue;
            }

            for path in [
                r#"{"zzz"}"#,
                r#"{"a", "b"}"#,
                r#"{"a", 7}"#,
                r#"{"zzz", "b"}"#,
            ] {
                let body = format!("return tostring(c:{m}({path}))");
                assert_eq!(ok(fmt, text, &body), "nil", "{fmt} {m} {path}");
            }
        }
    }
}

#[test]
fn an_ambiguous_key_raises_on_every_comment_and_trivia_read() {
    let methods = [
        "comment",
        "trailing_comment",
        "key_comment",
        "trivia_before",
        "trivia_after",
        "trivia_inside",
    ];
    for fmt in FORMATS {
        let text = with_duplicate(fmt);
        for m in methods {
            if fmt == "toml" && m == "key_comment" {
                continue;
            }
            let body = format!(r#"return tostring(c:{m}({{"d"}}))"#);
            let e = err(fmt, text, &body);
            assert!(e.contains("more than once"), "{fmt} {m}: {e}");
        }
    }
}

#[test]
fn a_resolved_item_without_a_comment_reads_nil() {
    for fmt in FORMATS {
        let text = with_duplicate(fmt);
        for m in ["comment", "trailing_comment", "key_comment"] {
            if fmt == "toml" && m == "key_comment" {
                continue;
            }
            let body = format!(r#"return tostring(c:{m}({{"a"}}))"#);
            assert_eq!(ok(fmt, text, &body), "nil", "{fmt} {m}");
        }
    }
}

#[test]
fn replacing_a_comment_keeps_its_style_in_hcl_and_json() {
    let cases = [
        ("hcl", "// old\na = 1\n", "// new\na = 1\n"),
        ("hcl", "/* old */\na = 1\n", "/* new */\na = 1\n"),
        ("hcl", "# old\na = 1\n", "# new\na = 1\n"),
        (
            "json",
            "{\n  // old\n  \"a\": 1\n}\n",
            "{\n  // new\n  \"a\": 1\n}\n",
        ),
        (
            "json",
            "{\n  /* old */\n  \"a\": 1\n}\n",
            "{\n  /* new */\n  \"a\": 1\n}\n",
        ),
    ];
    for (fmt, text, want) in cases {
        let path = r#"{"a"}"#;
        let got = ok(
            fmt,
            text,
            &format!(r#"c:set_comment({path}, "new") return c:to_string()"#),
        );
        assert_eq!(got, want, "{fmt}");

        let body = format!(r#"c:set_comment({path}, c:comment({path})) return c:to_string()"#);
        assert_eq!(ok(fmt, text, &body), text, "{fmt} round trip");
    }

    let t = "a = 1 // t\nr { /* k */\n  b = 2\n}\n";
    let body = r#"c:set_trailing_comment({"a"}, "x") c:set_key_comment({{"r"}}, "y") return c:to_string()"#;
    assert_eq!(ok("hcl", t, body), "a = 1 // x\nr { /* y */\n  b = 2\n}\n");
    let t = "{\n  \"a\": 1, /* t */\n  \"b\": 2\n}\n";
    let body = r#"c:set_trailing_comment({"a"}, "x") return c:to_string()"#;
    assert_eq!(
        ok("json", t, body),
        "{\n  \"a\": 1, /* x */\n  \"b\": 2\n}\n"
    );

    assert_eq!(
        ok(
            "hcl",
            "a = 1\n",
            r#"c:set_comment({"a"}, "n") return c:to_string()"#
        ),
        "# n\na = 1\n"
    );

    let e = err(
        "hcl",
        "/* o */\na = 1\n",
        r#"c:set_comment({"a"}, "x */ y")"#,
    );
    assert!(e.contains("`*/`") && e.contains("would end"), "{e}");

    for fmt in ["yaml", "toml"] {
        let t = "a = 1 # old\n";
        let t = if fmt == "yaml" { "a: 1 # old\n" } else { t };
        let body = r#"c:set_trailing_comment({"a"}, "new") return c:to_string()"#;
        assert!(ok(fmt, t, body).contains("# new"), "{fmt}");
    }
}

#[test]
fn comment_writers_keep_the_white_space_of_the_replaced_comment() {
    let trailing = [
        ("yaml", "a: 1   #   spaced\nb: 2\n", "a: 1   # bar\nb: 2\n"),
        ("yaml", "a: 1\t#nospace\nb: 2\n", "a: 1\t#bar\nb: 2\n"),
        ("yaml", "a: 1  #\nb: 2\n", "a: 1  # bar\nb: 2\n"),
        ("toml", "a = 1  #\nb = 2\n", "a = 1  # bar\nb = 2\n"),
        ("hcl", "a = 1  //\nb = 2\n", "a = 1  // bar\nb = 2\n"),
        ("hcl", "a = 1  /* */\nb = 2\n", "a = 1  /* bar */\nb = 2\n"),
        (
            "json",
            "{\n  \"a\": 1,  //\n  \"b\": 2\n}\n",
            "{\n  \"a\": 1,  // bar\n  \"b\": 2\n}\n",
        ),
        (
            "json",
            "{\n  \"a\": 1,  /**/\n  \"b\": 2\n}\n",
            "{\n  \"a\": 1,  /* bar */\n  \"b\": 2\n}\n",
        ),
        (
            "toml",
            "a = 1   #   spaced\nb = 2\n",
            "a = 1   # bar\nb = 2\n",
        ),
        ("toml", "a = 1\t#nospace\nb = 2\n", "a = 1\t#bar\nb = 2\n"),
        (
            "hcl",
            "a = 1   //   spaced\nb = 2\n",
            "a = 1   // bar\nb = 2\n",
        ),
        (
            "hcl",
            "a = 1\t/*nospace*/\nb = 2\n",
            "a = 1\t/*bar*/\nb = 2\n",
        ),
        (
            "json",
            "{\n  \"a\": 1,   //   spaced\n  \"b\": 2\n}\n",
            "{\n  \"a\": 1,   // bar\n  \"b\": 2\n}\n",
        ),
        (
            "json",
            "{\n  \"a\": 1,\t/*nospace*/\n  \"b\": 2\n}\n",
            "{\n  \"a\": 1,\t/*bar*/\n  \"b\": 2\n}\n",
        ),
    ];
    for (fmt, text, want) in trailing {
        let same =
            r#"c:set_trailing_comment({"a"}, c:trailing_comment({"a"})) return c:to_string()"#;
        let got = ok(fmt, text, same);
        assert_eq!(got, text, "{fmt} round trip");
        let body = r#"c:set_trailing_comment({"a"}, "bar") return c:to_string()"#;
        assert_eq!(ok(fmt, text, body), want, "{fmt}");
    }

    for (fmt, text, want) in [
        ("yaml", "#\na: 1\n", "# bar\na: 1\n"),
        ("toml", "#\na = 1\n", "# bar\na = 1\n"),
        ("hcl", "//\na = 1\n", "// bar\na = 1\n"),
        (
            "json",
            "{\n  //\n  \"a\": 1\n}\n",
            "{\n  // bar\n  \"a\": 1\n}\n",
        ),
        ("yaml", "#x\na: 1\n", "#bar\na: 1\n"),
        ("toml", "#x\na = 1\n", "#bar\na = 1\n"),
        ("hcl", "//x\na = 1\n", "//bar\na = 1\n"),
        (
            "json",
            "{\n  //x\n  \"a\": 1\n}\n",
            "{\n  //bar\n  \"a\": 1\n}\n",
        ),
    ] {
        let body = r#"c:set_comment({"a"}, "bar") return c:to_string()"#;
        assert_eq!(ok(fmt, text, body), want, "{fmt}");
        let same = r#"c:set_comment({"a"}, c:comment({"a"})) return c:to_string()"#;
        assert_eq!(ok(fmt, text, same), text, "{fmt} leading round trip");
    }
}
