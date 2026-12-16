use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::toml::register(&lua).unwrap();
    lua
}

const DOC: &str = r#"# build config
[package]
name = "x"   # the name
version = "1.0"

[deps]
b = 1
a = 2
"#;

fn run(body: &str) -> String {
    let src = format!("local c = toml.edit([=[{DOC}]=])\n{body}");
    match lua().load(&src).eval::<Value>() {
        Ok(Value::String(s)) => s.to_str().unwrap().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("ERR: {}", e.to_string().lines().next().unwrap_or("")),
    }
}

#[test]
fn untouched_text_is_returned_verbatim() {
    assert_eq!(run("return c:to_string()"), DOC);
}

#[test]
fn get_and_has() {
    insta::assert_snapshot!(run(r#"return table.concat({
            tostring(c:parse({"package", "name"})),
            tostring(c:parse({"package", "missing"})),
            tostring(c:has({"deps", "a"})),
            tostring(c:has({"deps", "zz"})),
            tostring(c:parse({"deps"}).b),
            tostring(next(c:parse({}))),
        }, "|")"#));
}

#[test]
fn set_replaces_and_adds_keeping_comments() {
    insta::assert_snapshot!(run(
        r#"c:set({"package", "version"}, "1.1"):set({"package", "edition"}, "2024"):set({"deps", "b"}, 10)
        return c:to_string()"#
    ));
}

#[test]
fn set_table_and_array() {
    insta::assert_snapshot!(run(r#"c:set({"servers"}, {{host = "a"}, {host = "b"}})
        c:set({"deps"}, {z = 1})
        return c:to_string()"#));
}

#[test]
fn set_raw_writes_a_datetime() {
    insta::assert_snapshot!(run(r#"c:set_raw({"package", "released"}, "1979-05-27")
        return c:to_string() .. "|" .. c:parse({"package", "released"})"#));
    insta::assert_snapshot!(run(r#"c:set_raw({"package", "x"}, "1 2")"#));
}

#[test]
fn set_null_is_refused() {
    insta::assert_snapshot!(run(r#"c:set({"package", "x"}, null)"#));
}

#[test]
fn insert_member_and_element() {
    insta::assert_snapshot!(run(r#"c:set({"list"}, {1, 3})
        c:insert({"list"}, 2, 2)
        c:insert({"list"}, nil, 4)
        c:insert({"deps"}, "first", 0, 1)
        c:insert_raw({"package"}, "when", "1979-05-27")
        return c:to_string()"#));
}

#[test]
fn remove_rename_move_sort() {
    insta::assert_snapshot!(run(r#"c:rename_key({"deps", "a"}, "alpha")
        c:move({"deps", "alpha"}, 2)
        c:sort({"deps"})
        c:remove({"package", "version"})
        return c:to_string()"#));
    insta::assert_snapshot!(run(
        r#"c:sort({"deps"}):sort({"deps"}, "desc") return c:to_string()"#
    ));
    insta::assert_snapshot!(run(
        r#"c:sort({"deps"}, function(a, b) return a < b end) return c:to_string()"#
    ));
    insta::assert_snapshot!(run(r#"c:sort({"deps"}, "up")"#));
}

#[test]
fn sort_comparator_error_leaves_text() {
    insta::assert_snapshot!(run(
        r#"local ok, e = pcall(function() c:sort({"deps"}, function() error("boom") end) end)
        return tostring(ok) .. " " .. tostring(c:to_string() == [=[{DOC}]=])"#
            .replace("{DOC}", DOC)
            .as_str()
    ));
}

#[test]
fn comments() {
    insta::assert_snapshot!(run(r#"c:set_comment({"deps", "b"}, "the b")
        c:set_trailing_comment({"deps", "a"}, "the a")
        c:remove_trailing_comment({"package", "name"})
        c:remove_comment({"package"})
        return c:to_string()"#));
}

#[test]
fn restyle() {
    insta::assert_snapshot!(run(r#"c:restyle({"deps"}, "inline") return c:to_string()"#));
    insta::assert_snapshot!(run(r#"c:restyle({"deps"}, "dotted") return c:to_string()"#));
    insta::assert_snapshot!(run(r#"c:restyle({"deps"}, "fancy")"#));
}

#[test]
fn layout_applies_to_later_writes() {
    insta::assert_snapshot!(run(
        r#"c:layout({indent = 4, blank_lines = false}):set({"other"}, {k = 1}) return c:to_string()"#
    ));
    insta::assert_snapshot!(run(r#"c:layout({bogus = 1})"#));
}

#[test]
fn chaining_returns_the_cursor() {
    insta::assert_snapshot!(run(
        r#"return tostring(c:set({"a"}, 1) == c) .. tostring(c:remove({"a"}) == c)"#
    ));
}

#[test]
fn errors_name_the_path_in_luau_terms() {
    insta::assert_snapshot!(run(r#"c:remove({"package", "nope"})"#));
    insta::assert_snapshot!(run(r#"c:set({"package", "name", "x"}, 1)"#));
    insta::assert_snapshot!(run(r#"c:set({"list", 1}, 1)"#));
    insta::assert_snapshot!(run(r#"c:insert({"deps"}, "a", 1)"#));
    insta::assert_snapshot!(run(r#"c:set({"deps", 0}, 1)"#));
    insta::assert_snapshot!(run(r#"c:set({1.5}, 1)"#));
    insta::assert_snapshot!(run(r#"c:set({true}, 1)"#));
}

#[test]
fn array_index_errors_are_one_based() {
    insta::assert_snapshot!(run(r#"c:set({"l"}, {1, 2}) c:remove({"l", 3})"#));
    insta::assert_snapshot!(run(r#"c:set({"l"}, {1, 2}) c:insert({"l"}, 5, 9)"#));
}

#[test]
fn failed_edit_leaves_text_unchanged() {
    insta::assert_snapshot!(run(r#"pcall(function() c:remove({"nope"}) end)
        return tostring(c:to_string() == [=[{DOC}]=])"#
        .replace("{DOC}", DOC)
        .as_str()));
}

#[test]
fn edit_parse_errors_and_options() {
    let l = lua();
    let e = l
        .load(r#"toml.edit("a = 1\nb = = 2\n")"#)
        .exec()
        .unwrap_err();
    insta::assert_snapshot!(e.to_string().lines().next().unwrap());
    let e = l
        .load(r#"toml.edit("a = 1", {pretty = true})"#)
        .exec()
        .unwrap_err();
    insta::assert_snapshot!(e.to_string().lines().next().unwrap());
}

#[test]
fn duplicate_keys_get_needs_option() {
    let l = lua();
    let e = l
        .load(r#"return toml.edit("a = 1\na = 2\n"):parse({"a"})"#)
        .exec()
        .unwrap_err();
    insta::assert_snapshot!(e.to_string().lines().next().unwrap());
    let v: i64 = l
        .load(r#"return toml.edit("a = 1\na = 2\n", {duplicate_keys = "last"}):parse({"a"})"#)
        .eval()
        .unwrap();
    assert_eq!(v, 2);
}

#[test]
fn no_key_comment_method() {
    insta::assert_snapshot!(run(r#"c:set_key_comment({"deps"}, "x")"#));
}

fn run_on(doc: &str, body: &str) -> String {
    let src = format!("local c = toml.edit([=[{doc}]=])\n{body}");
    match lua().load(&src).eval::<Value>() {
        Ok(Value::String(s)) => s.to_str().unwrap().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("ERR: {}", e.to_string().lines().next().unwrap_or("")),
    }
}

#[test]
fn set_never_creates_the_tables_above_the_key() {
    assert_eq!(
        run(r#"c:set({"x", "y", "z"}, 1)"#),
        "ERR: runtime error: toml.edit: nothing at x"
    );
    assert_eq!(
        run(r#"c:set({"deps", "y", "z"}, 1)"#),
        "ERR: runtime error: toml.edit: nothing at deps.y"
    );
    assert_eq!(
        run(r#"c:set_raw({"x", "z"}, "1")"#),
        "ERR: runtime error: toml.edit: nothing at x"
    );

    assert_eq!(
        run(r#"pcall(function() c:set({"x", "z"}, 1) end) return c:to_string()"#),
        DOC
    );

    assert_eq!(
        run_on(
            "a = 1\n",
            r#"c:insert({}, "x", {}):set({"x", "z"}, 1) return c:to_string()"#
        ),
        "a = 1\n\n[x]\nz = 1\n"
    );
}

#[test]
fn set_adds_the_last_key_of_an_existing_table() {
    for (doc, path, want) in [
        ("[x]\na = 1\n", r#"{"x", "z"}"#, "[x]\na = 1\nz = 1\n"),
        ("x.a = 1\n", r#"{"x", "z"}"#, "x.a = 1\nx.z = 1\n"),
        (
            "[x.y]\na = 1\n",
            r#"{"x", "z"}"#,
            "[x]\nz = 1\n\n[x.y]\na = 1\n",
        ),
        ("x = { a = 1 }\n", r#"{"x", "z"}"#, "x = { a = 1, z = 1 }\n"),
    ] {
        let got = run_on(doc, &format!("c:set({path}, 1) return c:to_string()"));
        assert_eq!(got, want, "{doc:?}");
    }

    let got = run_on(
        "[x.y]\na = 1\n",
        r#"c:set({"x", "y", "z"}, 1) return c:to_string()"#,
    );
    assert_eq!(got, "[x.y]\na = 1\nz = 1\n");
}
