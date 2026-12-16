use super::yaml_common::{cases, edited, eval, raises};

#[test]
fn untouched_text_is_returned_byte_for_byte() {
    let text = "# c\r\na:   1   # x\r\n\r\nb: [ 1,2 ]\r\n";
    assert_eq!(eval(text, "return yaml.edit(subject):to_string()"), text);
    assert_eq!(eval(text, "return tostring(yaml.edit(subject))"), text);
}

#[test]
fn get_and_has() {
    let got = eval(
        "a: 1\nb: {c: [x, y]}\nn:\nz: ~\n1: one\n",
        r#"
        local c = yaml.edit(subject)
        local out = {}
        local function add(v) table.insert(out, tostring(v)) end
        add(c:parse({"a"}))
        add(c:parse({"b", "c", 2}))
        add(c:parse({"b", "c"})[1])
        add(c:parse({"nope"}))
        add(c:parse({"n"}) == null)
        add(c:has({"n"}))
        add(c:has({"z"}))
        add(c:has({"nope"}))
        add(c:has({"b", "c", 3}))
        add(c:has({}))
        add(c:parse({"b"}).c[2])
        add(c:parse({3}) == null)
        return table.concat(out, ",")
        "#,
    );
    assert_eq!(got, "1,y,x,nil,true,true,true,false,false,true,y,true");
}

#[test]
fn get_converts_like_parse_and_follows_the_edit_options() {
    let got = eval(
        "a: &x [1]\nb: *x\nc: !Ref t\n",
        r#"
        local c = yaml.edit(subject, {tags = "strip"})
        return yaml.to_string(c:parse({"b"})) .. c:parse({"c"})
        "#,
    );
    assert_eq!(got, "- 1\nt");
    let e = raises("a: !Ref t\n", r#"yaml.edit(subject):parse({"a"})"#);
    assert!(
        e.contains("yaml.edit: the tag !Ref has no Luau form at `a`")
            && e.contains("tags = \"strip\""),
        "{e}"
    );
    let e = raises("a: 1\na: 2\n", r#"yaml.edit(subject):parse({"a"})"#);
    assert!(
        e.contains("key \"a\" occurs more than once at the root (entry 1 and entry 2)"),
        "{e}"
    );

    assert_eq!(
        eval(
            "a: 1\na: 2\n",
            r#"return tostring(yaml.edit(subject):parse({2}))"#
        ),
        "2"
    );
}

#[test]
fn keys_with_dots_are_keys_not_paths() {
    let got = eval(
        "a.b: 1\na:\n  b: 2\n",
        r#"return yaml.edit(subject):parse({"a.b"}) .. "," .. yaml.edit(subject):parse({"a", "b"})"#,
    );
    assert_eq!(got, "1,2");
}

#[test]
fn set_replaces_and_adds_the_last_key() {
    cases(&[
        (
            "a: 1 # keep\nb: 2\n",
            r#"c:set({"a"}, "x")"#,
            "a: x # keep\nb: 2\n",
        ),
        (
            "a: 1\n",
            r#"c:set({"b"}, {1, 2})"#,
            "a: 1\nb:\n  - 1\n  - 2\n",
        ),
        ("a: 1\n", r#"c:set({"a"}, {k = true})"#, "a:\n  k: true\n"),
        ("a: [1, 2]\n", r#"c:set({"a", 2}, 9)"#, "a: [1, 9]\n"),
        ("a: 1\n", r#"c:set({"a"}, null)"#, "a: null\n"),
        ("a: 1\n", r#"c:set({"a"}, "1")"#, "a: '1'\n"),
        (
            "a: 1\n",
            r#"c:set({"a"}, "it's: here")"#,
            "a: 'it''s: here'\n",
        ),
        ("a: 1\n", r#"c:set({}, {z = 1})"#, "z: 1\n"),
        (
            "a: 1\n",
            r#"c:set({"a"}, 2):set({"b"}, 3):remove({"a"})"#,
            "b: 3\n",
        ),
    ]);

    let e = raises("a: 1\n", r#"yaml.edit(subject):set({"x", "y"}, 1)"#);
    assert_eq!(
        e.lines()
            .next()
            .unwrap()
            .trim_start_matches("runtime error: "),
        "yaml.edit: nothing at x"
    );
}

#[test]
fn set_raw_takes_yaml_text_as_it_is() {
    cases(&[
        ("a: 1\n", r#"c:set_raw({"a"}, "[1, 2]")"#, "a: [1, 2]\n"),
        ("a: 1\n", r#"c:set_raw({"a"}, "'quoted'")"#, "a: 'quoted'\n"),
        (
            "a: 1\n",
            r#"c:set_raw({"a"}, "&x {k: v}")"#,
            "a: &x {k: v}\n",
        ),
    ]);
    let e = raises("a: 1\n", r#"yaml.edit(subject):set_raw({"a"}, "[1, 2")"#);
    assert!(e.contains("yaml.edit:"), "{e}");

    let kept = eval(
        "a: 1\n",
        r#"local c = yaml.edit(subject) pcall(function() c:set_raw({"a"}, "[1, 2") end) return c:to_string()"#,
    );
    assert_eq!(kept, "a: 1\n");
}

#[test]
fn insert_into_mappings() {
    cases(&[
        (
            "outer:\n  a: 1\n",
            r#"c:insert({"outer"}, "b", 2)"#,
            "outer:\n  a: 1\n  b: 2\n",
        ),
        (
            "a: 1\nc: 3\n",
            r#"c:insert({}, "b", 2, 2)"#,
            "a: 1\nb: 2\nc: 3\n",
        ),
        (
            "a: 1\nc: 3\n",
            r#"c:insert({}, "z", 0, 3)"#,
            "a: 1\nc: 3\nz: 0\n",
        ),
        (
            "a: 1\n",
            r#"c:insert({}, "b", {x = 1, w = {2}})"#,
            "a: 1\nb:\n  w:\n    - 2\n  x: 1\n",
        ),
        (
            "{a: 1, b: 2}\n",
            r#"c:insert({}, "c", 3)"#,
            "{a: 1, b: 2, c: 3}\n",
        ),
        (
            "{a: 1,b: 2}\n",
            r#"c:insert({}, "c", 3)"#,
            "{a: 1,b: 2,c: 3}\n",
        ),
        (
            "a: 1\n",
            r#"c:insert_raw({}, "b", "[1, 2]")"#,
            "a: 1\nb: [1, 2]\n",
        ),
        ("a: 1\r\n", r#"c:insert({}, "b", 2)"#, "a: 1\r\nb: 2\r\n"),
    ]);
    let e = raises("a: 1\n", r#"yaml.edit(subject):insert({}, "a", 2)"#);
    assert!(e.contains("yaml.edit:") && e.contains("a"), "{e}");
    let e = raises("a: 1\n", r#"yaml.edit(subject):insert({}, "b", 2, 5)"#);
    assert!(
        e.contains("index 5 is out of range for the 1 items at the root"),
        "{e}"
    );
    let e = raises("a: 1\n", r#"yaml.edit(subject):insert({}, "b", 2, 0)"#);
    assert!(e.contains("`at` must be an integer >= 1"), "{e}");
}

#[test]
fn insert_into_sequences() {
    cases(&[
        ("- a\n- b\n", r#"c:insert({}, nil, "c")"#, "- a\n- b\n- c\n"),
        ("- a\n- c\n", r#"c:insert({}, 2, "b")"#, "- a\n- b\n- c\n"),
        ("- a\n", r#"c:insert({}, 1, "z")"#, "- z\n- a\n"),
        (
            "k:\n  - 1\n",
            r#"c:insert({"k"}, 2, {x = 1})"#,
            "k:\n  - 1\n  - x: 1\n",
        ),
        ("[a, b]\n", r#"c:insert({}, nil, "c")"#, "[a, b, c]\n"),
        ("[a,b]\n", r#"c:insert({}, nil, "c")"#, "[a,b,c]\n"),
        ("- a\n", r#"c:insert({}, nil, "true")"#, "- a\n- 'true'\n"),
        ("- a\n", r#"c:insert_raw({}, 1, "[x]")"#, "- [x]\n- a\n"),
    ]);
    let e = raises("- a\n", r#"yaml.edit(subject):insert({}, 5, "z")"#);
    assert!(
        e.contains("index 5 is out of range for the 1 items at the root"),
        "{e}"
    );
    let e = raises("- a\n", r#"yaml.edit(subject):insert({}, "k", "z")"#);
    assert!(
        e.contains("the root: expected a mapping, found a sequence"),
        "{e}"
    );
    let e = raises("a: 1\n", r#"yaml.edit(subject):insert({}, 1, "z")"#);
    assert!(
        e.contains("the root: expected a sequence, found a mapping"),
        "{e}"
    );
    let e = raises("- a\n", r#"yaml.edit(subject):insert({}, nil, "z", 1)"#);
    assert!(e.contains("`at` is for mapping keys"), "{e}");
}

#[test]
fn remove_entries_and_items() {
    cases(&[
        ("a: 1\nb: 2\nc: 3\n", r#"c:remove({"b"})"#, "a: 1\nc: 3\n"),
        ("a: 1\nb: 2\n", r#"c:remove({2})"#, "a: 1\n"),
        ("- a\n- b\n- c\n", r#"c:remove({2})"#, "- a\n- c\n"),
        ("a: [1, 2, 3]\n", r#"c:remove({"a", 1})"#, "a: [2, 3]\n"),
        (
            "a: 1 # gone\n# stays\nb: 2\n",
            r#"c:remove({"a"})"#,
            "# stays\nb: 2\n",
        ),
        (
            "a:\n  b: 1\n  c: 2\n",
            r#"c:remove({"a", "b"}):remove({"a", "c"})"#,
            "a: {}\n",
        ),
    ]);
    let e = raises("a: 1\n", r#"yaml.edit(subject):remove({})"#);
    assert!(
        e.contains("the root of a document cannot be removed"),
        "{e}"
    );
    let e = raises("a: 1\n", r#"yaml.edit(subject):remove({"b"})"#);
    assert!(e.contains("yaml.edit: nothing at b"), "{e}");
    let e = raises("- 1\n", r#"yaml.edit(subject):remove({4})"#);
    assert!(
        e.contains("index 4 is out of range for the 1 items at the root"),
        "{e}"
    );
}

#[test]
fn rename_key() {
    cases(&[
        (
            "old: 1 # kept\nother: 2\n",
            r#"c:rename_key({"old"}, "new")"#,
            "new: 1 # kept\nother: 2\n",
        ),
        ("'q': 1\n", r#"c:rename_key({"q"}, "r")"#, "'r': 1\n"),
        (
            "a:\n  b: 1\n",
            r#"c:rename_key({"a", "b"}, "c")"#,
            "a:\n  c: 1\n",
        ),
        ("a: 1\n", r#"c:rename_key({"a"}, "true")"#, "'true': 1\n"),
    ]);
    let e = raises(
        "a: 1\nb: 2\n",
        r#"yaml.edit(subject):rename_key({"a"}, "b")"#,
    );
    assert!(e.contains("yaml.edit:") && e.contains("already"), "{e}");

    cases(&[("k: 1\nk: 2\n", r#"c:rename_key({2}, "j")"#, "k: 1\nj: 2\n")]);
}

#[test]
fn move_within_the_parent() {
    cases(&[
        (
            "a: 1\nb: 2\nc: 3\n",
            r#"c:move({"c"}, 1)"#,
            "c: 3\na: 1\nb: 2\n",
        ),
        (
            "a: 1\nb: 2\nc: 3\n",
            r#"c:move({"a"}, 3)"#,
            "b: 2\nc: 3\na: 1\n",
        ),
        (
            "# about a\na: 1 # one\nb: 2\n",
            r#"c:move({"a"}, 2)"#,
            "b: 2\n# about a\na: 1 # one\n",
        ),
        ("- a\n- b\n- c\n", r#"c:move({1}, 3)"#, "- b\n- c\n- a\n"),
        ("[a, b, c]\n", r#"c:move({3}, 1)"#, "[c, a, b]\n"),
        ("a: 1\nb: 2\n", r#"c:move({"a"}, 1)"#, "a: 1\nb: 2\n"),
    ]);
    let e = raises("a: 1\nb: 2\n", r#"yaml.edit(subject):move({"a"}, 3)"#);
    assert!(e.contains("out of range"), "{e}");
    let e = raises("a: 1\n", r#"yaml.edit(subject):move({}, 1)"#);
    assert!(e.contains("the root has no position"), "{e}");
}

#[test]
fn sort_by_order_or_comparator() {
    cases(&[
        ("b: 1\na: 2\nc: 0\n", r#"c:sort({})"#, "a: 2\nb: 1\nc: 0\n"),
        (
            "b: 1\na: 2\nc: 0\n",
            r#"c:sort({}, "asc")"#,
            "a: 2\nb: 1\nc: 0\n",
        ),
        (
            "b: 1\na: 2\nc: 0\n",
            r#"c:sort({}, "desc")"#,
            "c: 0\nb: 1\na: 2\n",
        ),
        (
            "# about b\nb: 1\na: 2\n",
            r#"c:sort({})"#,
            "a: 2\n# about b\nb: 1\n",
        ),
        (
            "k:\n  y: 1\n  x: 2\n",
            r#"c:sort({"k"})"#,
            "k:\n  x: 2\n  y: 1\n",
        ),
        ("- 3\n- 1\n- 2\n", r#"c:sort({})"#, "- 1\n- 2\n- 3\n"),
        (
            "ccc: 1\na: 2\nbb: 3\n",
            r#"c:sort({}, function(a, b) return #a < #b end)"#,
            "a: 2\nbb: 3\nccc: 1\n",
        ),
    ]);
    let e = raises("b: 1\n", r#"yaml.edit(subject):sort({}, "sideways")"#);
    assert!(
        e.contains(
            "yaml.edit: sort: bad order `sideways` (expected \"asc\", \"desc\" or a function)"
        ),
        "{e}"
    );

    let got = eval(
        "b: 1\na: 2\n",
        r#"local c = yaml.edit(subject)
           local ok, err = pcall(function() c:sort({}, function() error("boom") end) end)
           return tostring(ok) .. tostring(err):match("boom") .. c:to_string()"#,
    );
    assert_eq!(got, "falseboomb: 1\na: 2\n");
}

#[test]
fn a_path_stays_valid_across_edits_unlike_a_node_handle() {
    let got = edited(
        "a: 1\nb: 2\nc: 3\n",
        r#"c:remove({"a"}):set({"c"}, 30):insert({}, "a", 0, 1)"#,
    );
    assert_eq!(got, "a: 0\nb: 2\nc: 30\n");
    let got = edited("- a\n- b\n- c\n", r#"c:remove({1}) c:set({1}, "B")"#);
    assert_eq!(got, "- B\n- c\n");
}

#[test]
fn bad_paths_are_reported() {
    for (script, want) in [
        (
            r#"yaml.edit(subject):parse("a.b")"#,
            "bad path (got string)",
        ),
        (
            r#"yaml.edit(subject):parse({true})"#,
            "element 1 is of type boolean",
        ),
        (
            r#"yaml.edit(subject):parse({0})"#,
            "element 1 is 0; a position is an integer >= 1",
        ),
        (
            r#"yaml.edit(subject):parse({a = 1})"#,
            "keys that are not 1..n",
        ),
        (
            r#"yaml.edit(subject):parse({"a", {document = 1}})"#,
            "element 2 is {document = n}, which is not a path step",
        ),
    ] {
        let e = raises("a: 1\n", script);
        assert!(
            e.contains("yaml.edit: get: bad path") && e.contains(want),
            "{script}: {e}"
        );
    }
}

#[test]
fn edit_errors_carry_the_luau_path() {
    let e = raises(
        "a:\n  b:\n    - 1\n",
        r#"yaml.edit(subject):insert({"a", "b", 1}, "k", 1)"#,
    );
    assert!(
        e.contains("a.b[1]: expected a mapping, found a scalar"),
        "{e}"
    );

    assert_eq!(
        eval(
            "a: 1\n",
            r#"return tostring(yaml.edit(subject):parse({"a", "b", "c"}))"#
        ),
        "nil"
    );
    let e = raises("a: 1\n", r#"yaml.edit(subject):remove({"x y", 2})"#);
    assert!(e.contains(r#"nothing at ["x y"]"#), "{e}");
}

#[test]
fn parse_errors_of_edit_carry_line_and_column() {
    let e = raises("", "yaml.edit('a: 1\\nb: [')");
    assert!(
        e.contains("yaml.edit: ") && e.contains("at line 2, column"),
        "{e}"
    );
    let e = raises("", "yaml.edit('a: 1', {max_depth = 0})");
    assert!(e.contains("nesting deeper than 0 levels"), "{e}");
}

#[test]
fn get_and_has_honour_duplicate_keys() {
    let t = "a: 1\nk: 1\nk: 2\nk: 3\nn:\n  x: 1\n  x: 2\n";
    for (mode, k, x) in [("first", "1", "1"), ("last", "3", "2")] {
        let got = eval(
            t,
            &format!(
                "local c = yaml.edit(subject, {{duplicate_keys = '{mode}'}})\n\
                 return tostring(c:parse({{'k'}})) .. tostring(c:parse({{'n', 'x'}})) .. \
                 tostring(c:has({{'k'}})) .. tostring(c:parse({{3}})) .. tostring(c:parse({{'a'}}))"
            ),
        );
        assert_eq!(got, format!("{k}{x}true21"), "{mode}");
    }

    let got = eval(
        "k:\n  y: 1\nk:\n  y: 2\n",
        "return tostring(yaml.edit(subject, {duplicate_keys = 'last'}):parse({'k', 'y'}))",
    );
    assert_eq!(got, "2");
}

#[test]
fn duplicate_keys_default_still_errors_and_edits_stay_ambiguous() {
    let t = "k: 1\nk: 2\n";
    let e = raises(t, "yaml.edit(subject):parse({'k'})");
    assert!(
        e.contains("\"k\"") && e.contains("entry 1 and entry 2"),
        "{e}"
    );
    let e = raises(t, "yaml.edit(subject):has({'k'})");
    assert!(e.contains("more than once"), "{e}");
    let e = raises(
        t,
        "yaml.edit(subject, {duplicate_keys = 'last'}):set({'k'}, 9)",
    );
    assert!(e.contains("more than once"), "{e}");
}
