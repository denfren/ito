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
fn to_string_writes_literals_not_strings() {
    assert_eq!(
        run(r##"return toml.to_string{
            d = toml.date{year = 2024, month = 1, day = 2},
            t = toml.time{hour = 7, minute = 32, second = 0, nano = 250000000},
            l = toml.datetime{year = 2024, month = 1, day = 2, hour = 7, minute = 32, second = 0},
            o = toml.datetime{year = 2024, month = 1, day = 2, hour = 7, minute = 32, second = 0, offset = 120},
            s = "2024-01-02",
        }"##),
        "d = 2024-01-02\nl = 2024-01-02T07:32:00\no = 2024-01-02T07:32:00+02:00\ns = \"2024-01-02\"\nt = 07:32:00.25\n"
    );
}

#[test]
fn nested_in_arrays_and_tables_and_mixed_arrays() {
    assert_eq!(
        run(r##"return toml.to_string{
            xs = {toml.date('2024-01-02'), toml.date('2024-01-03')},
            m = {toml.date('2024-01-02'), 1, "a"},
            t = {u = {w = toml.time('01:02:03')}},
        }"##),
        "m = [2024-01-02, 1, \"a\"]\nxs = [2024-01-02, 2024-01-03]\n\n[t.u]\nw = 01:02:03\n"
    );
}

#[test]
fn the_root_must_still_be_a_table() {
    assert_eq!(
        run("return toml.to_string(toml.date('2024-01-02'))"),
        "ERR: toml.to_string: expected a table, got toml.date"
    );
}

#[test]
fn parse_stays_plain_and_round_trips_through_the_constructor() {
    assert_eq!(
        run(r##"
            local p = toml.parse("d = 1979-05-27\n")
            assert(type(p.d) == "string")
            return toml.to_string{d = toml.date(p.d)}"##),
        "d = 1979-05-27\n"
    );
}

#[test]
fn set_replaces_and_adds_a_literal() {
    assert_eq!(
        run(r##"local c = toml.edit("# c\nd = 1979-05-27  # day\n")
            c:set({"d"}, toml.date{year = 2024, month = 1, day = 2})
            c:set({"e"}, toml.datetime{year = 2024, month = 1, day = 2, hour = 1, minute = 2, second = 3, offset = "Z"})
            return c:to_string()"##),
        "# c\nd = 2024-01-02  # day\ne = 2024-01-02T01:02:03Z\n"
    );
}

#[test]
fn set_nested_in_a_table_and_array() {
    assert_eq!(
        run(r##"local c = toml.edit("")
            c:set({"t"}, {when = toml.time('01:02:03'), days = {toml.date('2024-01-02')}})
            return c:to_string()"##),
        "[t]\ndays = [2024-01-02]\nwhen = 01:02:03\n"
    );
}

#[test]
fn insert_into_an_array_of_dates() {
    assert_eq!(
        run(r##"local c = toml.edit("xs = [2024-01-02]\n")
            c:insert({"xs"}, 2, toml.date{year = 2024, month = 1, day = 3})
            return c:to_string()"##),
        "xs = [2024-01-02, 2024-01-03]\n"
    );
    assert_eq!(
        run(r##"local c = toml.edit("xs = [2024-01-02]\n")
            c:insert({"xs"}, nil, toml.date('2024-01-04'))
            c:insert({}, "when", toml.time('01:02:03'))
            return c:to_string()"##),
        "xs = [2024-01-02, 2024-01-04]\nwhen = 01:02:03\n"
    );
}

#[test]
fn insert_into_a_mixed_array_is_valid_toml_1_1() {
    let out = run(r##"local c = toml.edit("xs = [1, 2]\n")
        c:insert({"xs"}, nil, toml.date('2024-01-04'))
        local out = c:to_string()
        toml.parse(out)
        return out"##);
    assert_eq!(out, "xs = [1, 2, 2024-01-04]\n");
}

#[test]
fn edit_reads_back_what_was_written() {
    assert_eq!(
        run(r##"local c = toml.edit("")
            c:set({"d"}, toml.date{year = 2024, month = 1, day = 2})
            return c:parse({"d"}) .. " " .. c:get_raw({"d"})"##),
        "2024-01-02 2024-01-02"
    );
}

#[test]
fn another_format_refuses_a_toml_value_naming_the_path() {
    assert_eq!(
        run("return yaml.to_string{a = {toml.date('2024-01-02')}}"),
        "ERR: yaml serialize error at `a[1]`: a toml.date cannot be written to yaml"
    );
    assert_eq!(
        run("return json.to_string{a = {b = toml.time('01:02:03')}}"),
        "ERR: json serialize error at `a.b`: a toml.time cannot be written to json"
    );
    assert_eq!(
        run("return hcl.to_string{a = toml.datetime('2024-01-02T01:02:03Z')}"),
        "ERR: hcl serialize error at `a`: a toml.datetime cannot be written to hcl"
    );
    assert_eq!(
        run(
            r##"local c = yaml.edit("a: 1\n") c:set({"a"}, toml.date('2024-01-02')) return c:to_string()"##
        ),
        "ERR: yaml serialize error: a toml.date cannot be written to yaml"
    );
    assert_eq!(
        run(
            r##"local c = json.edit("{}") c:insert({}, "k", {x = toml.date('2024-01-02')}) return c:to_string()"##
        ),
        "ERR: json serialize error at `x`: a toml.date cannot be written to json"
    );
}

#[test]
fn a_refused_write_leaves_the_text() {
    assert_eq!(
        run(r##"local c = toml.edit("a = 1\n")
            pcall(function() c:set({"a"}, {1, null}) end)
            return c:to_string()"##),
        "a = 1\n"
    );
}
