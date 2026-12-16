use mlua::{Lua, LuaSerdeExt};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::json::register(&lua).unwrap();
    lua
}

fn eval(script: &str) -> String {
    lua()
        .load(script)
        .eval::<String>()
        .unwrap_or_else(|e| panic!("eval failed: {e}\nscript:\n{script}"))
}

fn eval_err(script: &str) -> String {
    match lua().load(script).eval::<mlua::Value>() {
        Ok(_) => panic!("expected an error\nscript:\n{script}"),
        Err(e) => e.to_string().lines().next().unwrap().to_string(),
    }
}

#[test]
fn round_trip_with_null_and_empty_array() {
    insta::assert_snapshot!(eval(
        r#"return json.to_string(json.parse('{"b":[],"a":null,"c":{"d":[1,2.5,"x",true]}}'))"#
    ));
}

#[test]
fn pretty_output() {
    insta::assert_snapshot!(eval(
        r#"return json.to_string({name = "web", ports = {80, 443}, tls = {}}, {pretty = true})"#
    ));
}

#[test]
fn indent_and_crlf() {
    insta::assert_snapshot!(
        eval(r#"return json.to_string({a = {1}}, {indent = 4, newline = "crlf"})"#)
            .replace('\r', "<CR>")
    );
}

#[test]
fn json_lines() {
    insta::assert_snapshot!(eval(
        r#"
        local rows = json.parse('{"n":1}\n\n{"n":2}\n', {documents = true})
        return #rows .. " " .. json.to_string(rows, {documents = true})
        "#
    ));
}

#[test]
fn comments_are_accepted() {
    insta::assert_snapshot!(eval(
        "return json.to_string(json.parse('// head\\n{\"a\": /* x */ 1}'))"
    ));
}

#[test]
fn error_bad_option() {
    insta::assert_snapshot!(eval_err("return json.parse('1', {nope = true})"));
}

#[test]
fn error_wrong_option_type() {
    insta::assert_snapshot!(eval_err("return json.to_string({}, {pretty = 'yes'})"));
}

#[test]
fn error_syntax_has_line_and_column() {
    insta::assert_snapshot!(eval_err("return json.parse('{\\n  \"a\": ,\\n}')"));
}

#[test]
fn error_duplicate_key() {
    insta::assert_snapshot!(eval_err(r#"return json.parse('{"x":{"a":1,"a":2}}')"#));
}

#[test]
fn duplicate_key_policies() {
    insta::assert_snapshot!(eval(
        r#"
        local t = '{"a":1,"b":0,"a":2}'
        local first = json.parse(t, {duplicate_keys = "first"}).a
        local last = json.parse(t, {duplicate_keys = "last"}).a
        return first .. " " .. last
        "#
    ));
}

#[test]
fn error_depth() {
    insta::assert_snapshot!(eval_err("return json.parse('[[[1]]]', {max_depth = 2})"));
}

#[test]
fn error_number_out_of_range() {
    insta::assert_snapshot!(eval_err("return json.parse('{\"a\":[1e999]}')"));
}

#[test]
fn error_nan_names_path() {
    insta::assert_snapshot!(eval_err("return json.to_string({a = {0/0}})"));
}

#[test]
fn error_mixed_table() {
    insta::assert_snapshot!(eval_err("return json.to_string({a = {1, x = 2}})"));
}

#[test]
fn error_indent_too_wide() {
    insta::assert_snapshot!(eval_err("return json.to_string({}, {indent = 99})"));
}

#[test]
fn null_survives() {
    let lua = lua();
    let v: bool = lua
        .load("return json.parse('[null]')[1] == null")
        .eval()
        .unwrap();
    assert!(v);
    let _ = lua.null();
}
