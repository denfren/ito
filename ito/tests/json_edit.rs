use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::json::register(&lua).unwrap();
    ito::scripting::yaml::register(&lua).unwrap();
    lua
}

fn edit(subject: &str, opts: &str, body: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", subject).unwrap();
    let script = format!("local c = json.edit(subject, {opts}) {body} return c:to_string()");
    lua.load(&script)
        .eval::<String>()
        .unwrap_or_else(|e| panic!("eval failed: {e}\nscript:\n{script}"))
}

fn edit_err(subject: &str, opts: &str, body: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", subject).unwrap();
    let script = format!("local c = json.edit(subject, {opts}) {body} return c:to_string()");
    match lua.load(&script).eval::<String>() {
        Ok(v) => panic!("expected an error, got {v}\nscript:\n{script}"),
        Err(e) => e.to_string().lines().next().unwrap().to_string(),
    }
}

const DOC: &str = "{\n  // the service\n  \"name\": \"web\",\n  \"ports\": [80, 443],\n  \"tls\": {\"on\": true}\n}\n";

#[test]
fn untouched_is_byte_identical() {
    assert_eq!(edit(DOC, "nil", ""), DOC);
}

#[test]
fn set_keeps_comments_and_layout() {
    insta::assert_snapshot!(edit(
        DOC,
        "nil",
        r#"c:set({"name"}, "api"):set({"ports", 2}, 8443)"#
    ));
}

#[test]
fn set_adds_missing_key_with_table_value() {
    insta::assert_snapshot!(edit(
        DOC,
        "nil",
        r#"c:set({"limits"}, {cpu = 2, tags = table.array({"a"})})"#
    ));
}

#[test]
fn insert_member_and_element() {
    insta::assert_snapshot!(edit(
        DOC,
        "nil",
        r#"c:insert({}, "debug", true, 1):insert({"ports"}, 1, 22)"#
    ));
}

#[test]
fn insert_raw_and_set_raw_keep_spelling() {
    insta::assert_snapshot!(edit(
        DOC,
        "nil",
        r#"c:insert_raw({}, "ratio", "1.50"):set_raw({"ports", 1}, "81")"#
    ));
}

#[test]
fn remove_rename_move_sort() {
    insta::assert_snapshot!(edit(
        "{\"b\": 1, \"a\": 2, \"c\": [1, 2, 3]}",
        "nil",
        r#"c:remove({"c", 1}):rename_key({"b"}, "z"):move({"a"}, 3):sort({}, "desc")"#
    ));
}

#[test]
fn sort_with_comparator() {
    insta::assert_snapshot!(edit(
        "{\"bb\": 1, \"a\": 2, \"ccc\": 3}",
        "nil",
        r#"c:sort({}, function(x, y) return #x > #y end)"#
    ));
}

#[test]
fn get_has_and_nil() {
    let lua = lua();
    lua.globals().set("subject", DOC).unwrap();
    let out: String = lua
        .load(
            r#"
            local c = json.edit(subject)
            local t = c:parse({"tls"})
            return tostring(c:parse({"ports", 2})) .. " " .. tostring(t.on) .. " "
                .. tostring(c:parse({"nope"})) .. " " .. tostring(c:has({"name"}))
                .. " " .. tostring(c:has({"ports", 3})) .. " " .. tostring(c:parse({"x"}) == nil)
            "#,
        )
        .eval()
        .unwrap();
    insta::assert_snapshot!(out);
}

#[test]
fn comments_when_enabled() {
    insta::assert_snapshot!(edit(
        "{\n  \"a\": 1,\n  \"b\": 2\n}\n",
        "{comments = true}",
        r#"c:set_comment({"a"}, "first"):set_trailing_comment({"b"}, "last one"):remove_comment({"a"})"#
    ));
}

#[test]
fn layout_applies_to_later_writes() {
    insta::assert_snapshot!(edit(
        "{}",
        "nil",
        r#"c:layout({indent = 4}):set({"a"}, {b = {1}})"#
    ));
}

#[test]
fn error_comments_need_opt_in() {
    insta::assert_snapshot!(edit_err(DOC, "nil", r#"c:set_comment({"name"}, "x")"#));
}

#[test]
fn error_unknown_option() {
    insta::assert_snapshot!(edit_err(DOC, "{comment = true}", ""));
}

#[test]
fn error_syntax_position() {
    insta::assert_snapshot!(edit_err("{\"a\": }", "nil", ""));
}

#[test]
fn error_not_found_and_unchanged() {
    insta::assert_snapshot!(edit_err(DOC, "nil", r#"c:remove({"ports", 9})"#));
}

#[test]
fn error_key_exists() {
    insta::assert_snapshot!(edit_err(DOC, "nil", r#"c:insert({}, "name", 1)"#));
}

#[test]
fn error_wrong_kind() {
    insta::assert_snapshot!(edit_err(DOC, "nil", r#"c:insert({"name"}, "k", 1)"#));
}

#[test]
fn error_bad_path_element() {
    insta::assert_snapshot!(edit_err(DOC, "nil", r#"c:parse({"ports", 0})"#));
}

#[test]
fn error_invalid_raw_text_leaves_text_alone() {
    insta::assert_snapshot!(edit_err(DOC, "nil", r#"c:set_raw({"name"}, "{oops")"#));
}

#[test]
fn error_ambiguous_key() {
    insta::assert_snapshot!(edit_err("{\"a\":1,\"a\":2}", "nil", r#"c:set({"a"}, 3)"#));
}

#[test]
fn duplicate_keys_get_policy() {
    let lua = lua();
    let out: i64 = lua
        .load(r#"return json.edit('{"a":1,"a":2}', {duplicate_keys = "last"}):parse({"a"})"#)
        .eval()
        .unwrap();
    assert_eq!(out, 2);
}

#[test]
fn insert_keeps_compact_and_spaced_separators() {
    assert_eq!(
        edit(r#"{"a":1}"#, "nil", r#"c:insert({}, "b", 2)"#),
        r#"{"a":1,"b":2}"#
    );
    assert_eq!(
        edit("[1,2]", "nil", r#"c:insert({}, nil, 3):insert({}, 1, 0)"#),
        "[0,1,2,3]"
    );
    assert_eq!(
        edit(r#"{"a": 1, "b": 2}"#, "nil", r#"c:insert({}, "c", 3)"#),
        r#"{"a": 1, "b": 2, "c": 3}"#
    );
    assert_eq!(
        edit(
            "{\n  \"a\": {\"x\":1},\n  \"b\": [1,2]\n}",
            "nil",
            r#"c:insert({"a"}, "y", 2):insert({"b"}, nil, 3)"#
        ),
        "{\n  \"a\": {\"x\":1,\"y\":2},\n  \"b\": [1,2,3]\n}"
    );
}

#[test]
fn typed_string_keys_work_in_rename_key_and_insert() {
    assert_eq!(
        edit(r#"{"a":1}"#, "nil", r#"c:rename_key({"a"}, "b")"#),
        r#"{"b":1}"#
    );
    assert_eq!(
        edit(r#"{"a":1}"#, "nil", r#"c:insert({}, "b", 2)"#),
        r#"{"a":1,"b":2}"#
    );
    assert_eq!(
        edit(r#"{"a":1}"#, "nil", r#"c:insert_raw({}, "b", "2", 1)"#),
        r#"{"b":2,"a":1}"#
    );
}

#[test]
fn non_string_typed_keys_are_refused_like_in_paths() {
    let path = edit_err(r#"{"a":1}"#, "nil", "c:parse({yaml.int(1)})");
    assert!(path.contains("JSON keys are strings"), "{path}");
    for (body, who) in [
        ("c:rename_key({\"a\"}, yaml.int(1))", "rename_key"),
        ("c:insert({}, yaml.bool(true), 1)", "insert"),
        ("c:insert({}, yaml.null(), 1)", "insert"),
        ("c:insert_raw({}, yaml.float(1.5), \"1\")", "insert_raw"),
    ] {
        let e = edit_err(r#"{"a":1}"#, "nil", body);
        assert!(
            e.contains(&format!("json.edit: {who}: JSON keys are strings")),
            "{e}"
        );
    }
    let e = edit_err(r#"{"a":1}"#, "nil", r#"c:rename_key({"a"}, yaml.int(1))"#);
    assert!(e.contains("integer key 1"), "{e}");
    for body in [
        r#"c:rename_key({"a"}, {foo = 1})"#,
        r#"c:rename_key({"a"}, {})"#,
        r#"c:insert({}, {key = "b"}, 1)"#,
    ] {
        let e = edit_err(r#"{"a":1}"#, "nil", body);
        assert!(e.contains("string"), "{e}");
    }
}
