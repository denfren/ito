use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::toml::register(&lua).unwrap();
    lua
}

fn run(src: &str) -> String {
    match lua().load(src).eval::<Value>() {
        Ok(Value::String(s)) => s.to_str().unwrap().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("ERR: {}", e.to_string().lines().next().unwrap_or("")),
    }
}

fn dump(doc: &str) -> String {
    run(&format!(
        r#"
        local function d(v, ind)
            if type(v) ~= "table" then return type(v) .. ":" .. tostring(v) end
            local keys = {{}}
            for k in v do table.insert(keys, k) end
            table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
            local out = {{}}
            for _, k in keys do table.insert(out, ind .. tostring(k) .. " = " .. d(v[k], ind .. "  ")) end
            return (getmetatable(v) ~= nil and "[array]" or "[table]") .. "\n" .. table.concat(out, "\n")
        end
        return d(toml.parse([=[{doc}]=]), "")
        "#
    ))
}

#[test]
fn parse_all_types() {
    insta::assert_snapshot!(dump(
        r#"
s = "str"
i = 42
h = 0xff
f = 1.5
b = true
dt = 1979-05-27T07:32:00Z
ld = 1979-05-27
lt = 07:32:00
odt = 1979-05-27 07:32:00.5+02:00
arr = [1, 2, 3]
empty = []
[tbl]
k = "v"
[[items]]
n = 1
[[items]]
n = 2
"#
    ));
}

#[test]
fn datetime_is_a_string_not_userdata() {
    insta::assert_snapshot!(run(
        r#"local d = toml.parse("d = 1979-05-27T07:32:00Z").d return type(d) .. " " .. d"#
    ));
}

#[test]
fn parse_error_has_line_and_column() {
    insta::assert_snapshot!(run(r#"return toml.parse("a = 1\nb = = 2\n")"#));
}

#[test]
fn parse_duplicate_key_error_and_option() {
    insta::assert_snapshot!(run(r#"return toml.parse("a = 1\na = 2\n")"#));
    insta::assert_snapshot!(run(
        r#"return tostring(toml.parse("a = 1\na = 2\n", {duplicate_keys = "last"}).a)"#
    ));
}

#[test]
fn parse_max_depth() {
    insta::assert_snapshot!(run(r#"return toml.parse("a = [[[1]]]", {max_depth = 2})"#));
}

#[test]
fn parse_bad_options() {
    insta::assert_snapshot!(run(r#"return toml.parse("", {bogus = 1})"#));
    insta::assert_snapshot!(run(r#"return toml.parse("", {max_depth = "x"})"#));
    insta::assert_snapshot!(run(r#"return toml.parse("", {duplicate_keys = "keep"})"#));
}

#[test]
fn to_string_sorted_and_nested() {
    insta::assert_snapshot!(run(
        r#"return toml.to_string({b = 1, a = {x = {1, 2}, y = "s"}, list = {{n = 1}, {n = 2}}})"#
    ));
}

#[test]
fn to_string_layout_options() {
    insta::assert_snapshot!(run(
        r#"return toml.to_string({a = 1, t = {b = 2}}, {indent = 4, blank_lines = false, pretty = true})"#
    ));
    insta::assert_snapshot!(
        run(r#"return toml.to_string({a = 1, t = {b = 2}}, {newline = "crlf"})"#)
            .replace("\r\n", "<CRLF>\n")
    );
}

#[test]
fn to_string_errors() {
    insta::assert_snapshot!(run(r#"return toml.to_string({a = {b = {1, null}}})"#));
    insta::assert_snapshot!(run(r#"return toml.to_string(table.array({1}))"#));
    insta::assert_snapshot!(run(r#"return toml.to_string("x")"#));
    insta::assert_snapshot!(run(r#"return toml.to_string({1, x = 2})"#));
    insta::assert_snapshot!(run(r#"return toml.to_string({}, {unknown = true})"#));
    insta::assert_snapshot!(run(r#"return toml.to_string({}, {indent = 100})"#));
    insta::assert_snapshot!(run(r#"return toml.to_string({}, {newline = "cr"})"#));
}

#[test]
fn round_trip_keeps_empty_array_and_string_dates() {
    insta::assert_snapshot!(run(
        r#"return toml.to_string(toml.parse("a = []\nd = 1979-05-27\n[t]\nb = 1\n"))"#
    ));
}
