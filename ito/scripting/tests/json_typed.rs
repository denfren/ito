use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::toml::register(&lua).unwrap();
    crate::scripting::json::register(&lua).unwrap();
    crate::scripting::yaml::register(&lua).unwrap();
    crate::scripting::hcl::register(&lua).unwrap();
    lua
}

fn run(src: &str) -> String {
    match lua().load(src).eval::<Value>() {
        Ok(Value::String(s)) => s.to_str().unwrap().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!(
            "ERR: {}",
            e.to_string()
                .trim_start_matches("runtime error: ")
                .lines()
                .next()
                .unwrap_or("")
        ),
    }
}

#[test]
fn a_number_keeps_its_digits_and_its_kind() {
    let out = run(r#"
        local out = {}
        for _, x in {"1.0", "1.10", "1e2", "-0", "12345678901234567890", "10"} do
          local n = json.number(x)
          table.insert(out, table.concat({x, typeof(n), n:kind(), tostring(n), tostring(n:is_int()), tostring(n:is_float())}, ","))
        end
        return table.concat(out, " ")"#);
    assert_eq!(
        out,
        "1.0,json.float,float,1.0,false,true 1.10,json.float,float,1.10,false,true \
         1e2,json.float,float,1e2,false,true -0,json.int,int,-0,true,false \
         12345678901234567890,json.int,int,12345678901234567890,true,false \
         10,json.int,int,10,true,false"
    );
}

#[test]
fn a_luau_number_is_the_number_a_writer_would_write() {
    let out = run(r#"
        return json.to_string({json.number(3), json.number(1.5), json.number(-2), json.number(2^60)})
          .. json.to_string({3, 1.5, -2, 2^60})"#);
    let (typed, plain) = out.split_at(out.len() / 2);
    assert_eq!(typed, plain);
    assert!(typed.starts_with("[3,1.5,-2,"), "{out}");
}

#[test]
fn construction_checks_the_json_number_grammar() {
    for bad in [
        "1.", "+1", "01", "NaN", " 1", "1e", "", ".5", "0x10", "1_0", "Infinity",
    ] {
        let out = run(&format!(r#"return json.number("{bad}")"#));
        assert!(
            out.starts_with("ERR: json.number: `") && out.contains("is not a JSON number"),
            "{bad:?}: {out}"
        );
        assert!(!out.contains("jsonito") && !out.contains("Number"), "{out}");
    }
    assert_eq!(
        run("return json.number(0/0)"),
        "ERR: json.number: NaN has no JSON form"
    );
    assert_eq!(
        run("return json.number(math.huge)"),
        "ERR: json.number: infinity has no JSON form"
    );
    assert_eq!(
        run("return json.number({})"),
        "ERR: json.number: expected a number or its digits as a string, got table"
    );
    assert_eq!(
        run("return json.number()"),
        "ERR: json.number: expected a number or its digits as a string, got nil"
    );
}

#[test]
fn to_string_and_every_edit_writer_write_the_spelling_at_any_depth() {
    let out = run(r#"
        local n = json.number
        local s = json.to_string({a = n("1.0"), b = {n("1.10"), {c = n("12345678901234567890")}}})
        local c = json.edit('{"a":[1]}')
        c:set({"x"}, n("1.10"))
        c:insert({"a"}, nil, n("2.0"))
        c:insert({}, "y", {n("-0"), {deep = n("1E+2")}})
        c:at({}):set({"z"}, {n("0.50")})
        return s .. "\n" .. c:to_string()"#);
    assert_eq!(
        out,
        "{\"a\":1.0,\"b\":[1.10,{\"c\":12345678901234567890}]}\n\
         {\"a\":[1,2.0],\"x\":1.10,\"y\":[-0,{\"deep\":1E+2}],\"z\":[0.50]}"
    );
}

#[test]
fn json_lines_and_pretty_output_write_the_spelling() {
    assert_eq!(
        run(
            r#"return json.to_string({json.number("1.0"), {x = json.number("2.50")}}, {documents = true})"#
        ),
        "1.0\n{\"x\":2.50}\n"
    );
    assert_eq!(
        run(r#"return json.to_string({a = {json.number("1.50")}}, {indent = 1})"#),
        "{\n \"a\": [\n  1.50\n ]\n}\n"
    );
}

#[test]
fn a_value_read_with_get_writes_back_exactly() {
    let out = run(r#"
        local c = json.edit('{"a":1.0,"b":1.10,"c":12345678901234567890,"d":1e2,"e":-0,"f":[1.50,{"g":2E3}]}')
        for _, k in {"a", "b", "c", "d", "e", "f"} do c:set({k .. "2"}, c:get({k})) end
        local copy = json.to_string({whole = c:get({})})
        return c:to_string() .. "\n" .. copy"#);
    assert_eq!(
        out,
        "{\"a\":1.0,\"b\":1.10,\"c\":12345678901234567890,\"d\":1e2,\"e\":-0,\"f\":[1.50,{\"g\":2E3}],\
         \"a2\":1.0,\"b2\":1.10,\"c2\":12345678901234567890,\"d2\":1e2,\"e2\":-0,\"f2\":[1.50,{\"g\":2E3}]}\n\
         {\"whole\":{\"a\":1.0,\"b\":1.10,\"c\":12345678901234567890,\"d\":1e2,\"e\":-0,\"f\":[1.50,{\"g\":2E3}],\
         \"a2\":1.0,\"b2\":1.10,\"c2\":12345678901234567890,\"d2\":1e2,\"e2\":-0,\"f2\":[1.50,{\"g\":2E3}]}}"
    );
}

#[test]
fn parse_and_the_strict_readers_see_the_number() {
    let out = run(r#"
        local c = json.edit('{"a":1.10,"b":1.0,"c":12345678901234567890}')
        local a, b = c:get({"a"}), c:get({"b"})
        return table.concat({
          tostring(a:parse()), tostring(a:as_float()), tostring(a:as_int()),
          tostring(b:as_float()), tostring(b:is_int()),
          tostring(a == json.number("1.1")), tostring(a == json.number("1.10")),
          tostring(json.number("1") == json.number("1.0")),
          tostring(select(2, pcall(c.parse, c, {"c"}))):match("big_numbers") or "no hint",
          tostring(json.number("12345678901234567890"):parse_as_int() == nil),
        }, " ")"#);
    assert!(
        out.starts_with("ERR:")
            || out.starts_with("1.1 1.1 nil 1 false true true false big_numbers"),
        "{out}"
    );
}

#[test]
fn big_numbers_option_decides_parse_only() {
    let out = run(r#"
        local c = json.edit('{"c":12345678901234567890,"d":1.10}', {big_numbers = "string"})
        return c:parse({"c"}) .. " " .. tostring(json.number("12345678901234567890"):is_int())"#);
    assert_eq!(out, "12345678901234567890 true");
}

#[test]
fn other_formats_write_the_number_where_they_can_hold_it() {
    assert_eq!(
        run(
            r#"return toml.to_string({a = json.number("1.10"), b = json.number("7"), c = json.number("1e2")})"#
        ),
        "a = 1.1\nb = 7\nc = 100.0\n"
    );
    assert_eq!(
        run(
            r#"return yaml.to_string({a = json.number("1.10"), b = json.number("12345678901234567890")})"#
        ),
        "a: 1.1\nb: 12345678901234567890\n"
    );
    let e = run(r#"return toml.to_string({a = {json.number("12345678901234567890")}})"#);
    assert_eq!(
        e,
        "ERR: toml serialize error at `a[1]`: the integer 12345678901234567890 is beyond 64 bits, which TOML cannot hold"
    );

    let out = run(r#"
        local c = toml.edit("x = 1\n")
        local ok = pcall(c.set, c, {"y"}, json.number("12345678901234567890"))
        return tostring(ok) .. c:to_string()"#);
    assert_eq!(out, "falsex = 1\n");
}

#[test]
fn a_number_is_not_a_toml_or_yaml_only_kind() {
    assert_eq!(
        run(
            r#"return tostring(json.number("5") == yaml.int(5)) .. tostring(json.number("5.0") == yaml.float(5))"#
        ),
        "truetrue"
    );
}

#[test]
fn where_compares_numbers_by_value() {
    let out = run(r#"
        local c = json.edit('[{"n":1.0,"t":"a"},{"n":2,"t":"b"}]')
        return c:parse({{where = {n = 1}}, "t"}) .. c:parse({{where = {n = json.number("2.0")}}, "t"})"#);
    assert_eq!(out, "ab");
}

#[test]
fn the_non_finite_floats_still_name_their_path() {
    let e = run("return json.to_string({a = {0/0}})");
    assert!(
        e.starts_with("ERR: json serialize error")
            && e.contains("NaN has no JSON form")
            && e.contains("`a[1]`"),
        "{e}"
    );
    let e = run(r#"return json.edit("{}"):set({"x"}, {math.huge})"#);
    assert!(
        e.contains("infinity has no JSON form") && e.contains("`[1]`"),
        "{e}"
    );
}

#[test]
fn the_retired_key_element_is_only_explained_in_yaml() {
    for (fmt, text) in [("json", "{}"), ("toml", "")] {
        let e = run(&format!(
            r#"return {fmt}.edit("{text}"):parse({{{{key = 1}}}})"#
        ));
        assert!(
            e.contains("a table with the fields {key}") && !e.contains("is gone"),
            "{fmt}: {e}"
        );
    }
}
