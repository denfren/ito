use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::toml::register(&lua).unwrap();
    ito::scripting::hcl::register(&lua).unwrap();
    ito::scripting::json::register(&lua).unwrap();
    ito::scripting::yaml::register(&lua).unwrap();
    lua
}

fn eval_str(subject: &str, script: &str) -> Result<String, String> {
    let lua = lua();
    lua.globals()
        .set("subject", lua.create_string(subject).unwrap())
        .unwrap();
    lua.load(script)
        .eval::<Value>()
        .map(|v| match v {
            Value::String(s) => s.to_string_lossy().to_string(),
            Value::Boolean(b) => b.to_string(),
            Value::Integer(i) => i.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Nil => "nil".to_string(),
            Value::LightUserData(_) => "null".to_string(),
            other => format!("{other:?}"),
        })
        .map_err(|e| e.to_string())
}

fn ok(subject: &str, script: &str) -> String {
    eval_str(subject, script).unwrap_or_else(|e| {
        panic!("expected ok, got error: {e}\nsubject: {subject:?}\nscript: {script}")
    })
}

fn err(subject: &str, script: &str) -> String {
    match eval_str(subject, script) {
        Ok(v) => panic!("expected error, got ok: {v:?}\nsubject: {subject:?}\nscript: {script}"),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// Parsing edge cases (TOML 1.1, default strict options)
// ---------------------------------------------------------------------------

#[test]
fn parse_numbers_underscores_and_big_numbers() {
    assert_eq!(
        ok(
            "a = 0\nb = -0\nc = +0\n",
            "local v = toml.parse(subject) return v.a .. v.b .. v.c"
        ),
        "000"
    );
    assert_eq!(
        ok(
            "a = -0.0\n",
            "local v = toml.parse(subject) return tostring(v.a) .. ':' .. tostring(1 / v.a < 0)"
        ),
        "-0:true"
    );
    assert_eq!(
        ok("a = 0xDEAD_BEEF\n", "return toml.parse(subject).a"),
        "3735928559"
    );
    assert_eq!(
        ok(
            "a = 0o755\nb = 0b1010_0101\n",
            "local v = toml.parse(subject) return v.a .. ':' .. v.b"
        ),
        "493:165"
    );
    assert_eq!(
        ok("a = 1_0.5_0e+1_0\n", "return toml.parse(subject).a"),
        "105000000000"
    );
    assert_eq!(
        ok("a = 1e1_0\n", "return toml.parse(subject).a"),
        "10000000000"
    );
    assert_eq!(
        ok(
            "a = nan\n",
            "local v = toml.parse(subject) return tostring(v.a ~= v.a)"
        ),
        "true"
    );
    assert_eq!(
        ok(
            "a = +nan\nb = -inf\n",
            "local v = toml.parse(subject) return tostring(v.a ~= v.a) .. ':' .. tostring(v.b)"
        ),
        "true:-inf"
    );
    assert_eq!(
        ok("a = 1e308\n", "return tostring(toml.parse(subject).a)"),
        "1e+308"
    );

    for bad in [
        "a = 01\n",
        "a = 1_\n",
        "a = 1__0\n",
        "a = 0x_1\n",
        "a = +0x10\n",
        "a = 1e\n",
        "a = 1e_\n",
        "a = 1_.0\n",
        "a = .5\n",
        "a = 1.\n",
        "a = 01.0\n",
        "a = NaN\n",
        "a = Inf\n",
        "a = 1e999\n",
    ] {
        let e = err(bad, "return toml.parse(subject)");
        assert!(e.contains("toml.parse:"), "{bad:?}: {e}");
    }

    // Integer boundaries: 2^53 is exact; larger needs big_numbers = "string"
    assert_eq!(
        ok(
            "a = 9007199254740992\n",
            "return tostring(toml.parse(subject).a)"
        ),
        "9007199254740992"
    );
    err("a = 9007199254740993\n", "return toml.parse(subject)");
    assert_eq!(
        ok(
            "a = 9007199254740993\n",
            "return toml.parse(subject, {big_numbers = 'string'}).a"
        ),
        "9007199254740993"
    );
    assert_eq!(
        ok(
            "a = 0x20000000000001\n",
            "return toml.parse(subject, {big_numbers = 'string'}).a"
        ),
        "0x20000000000001"
    );
    assert_eq!(
        ok(
            "a = -9223372036854775808\n",
            "return toml.parse(subject, {big_numbers = 'string'}).a"
        ),
        "-9223372036854775808"
    );
    err(
        "a = 9223372036854775808\n",
        "return toml.parse(subject, {big_numbers = 'string'})",
    );
    err(
        "a = -9223372036854775809\n",
        "return toml.parse(subject, {big_numbers = 'string'})",
    );
}

#[test]
fn bug_parse_underflowing_float_becomes_zero() {
    // 1e999 is refused as out of range, but 1e-999 silently becomes zero.
    // A nonzero literal should not silently lose its value (or sign).
    for lit in ["1e-999", "-1e-999"] {
        let v = err(&format!("a = {lit}\n"), "return toml.parse(subject)");
        assert!(v.contains("range") || v.contains("too small"), "{lit}: {v}");
    }
}

#[test]
fn parse_strings_escapes_and_invalid_utf8() {
    assert_eq!(
        ok(
            r#"a = "\b\t\n\f\r\"\\\e\x41\u0042\U0001F600""#,
            "return toml.parse(subject).a"
        ),
        "\x08\t\n\x0c\r\"\\\x1bAB😀"
    );
    assert_eq!(ok("a = 'x\\y'\n", "return toml.parse(subject).a"), "x\\y");
    assert_eq!(
        ok(
            "a = \"\"\"\nhello \\\n  world\n\"\"\"\n",
            "return toml.parse(subject).a"
        ),
        "hello world\n"
    );
    assert_eq!(
        ok(
            "a = \"\"\"\r\nhello \\\r\n  world\r\n\"\"\"\r\n",
            "return toml.parse(subject).a"
        ),
        "hello world\r\n"
    );
    assert_eq!(
        ok("a = '''\nx\\y\n'''\n", "return toml.parse(subject).a"),
        "x\\y\n"
    );
    assert_eq!(ok("a = \"x\ty\"\n", "return toml.parse(subject).a"), "x\ty");

    for bad in [
        r#"a = "\q""#,
        r#"a = "\xZZ""#,
        r#"a = "\x4""#,
        r#"a = "\uD800""#,
        r#"a = "\U00110000""#,
        "a = \"line\nbreak\"\n",
        "a = 'x\x01y'\n",
        "a = \"x\0y\"\n",
    ] {
        let e = err(bad, "return toml.parse(subject)");
        assert!(e.contains("toml.parse:"), "{bad:?}: {e}");
    }
    // Invalid UTF-8 in source is refused (Lua byte string)
    let e = err("", "return toml.parse('a = \"\\255\"')");
    assert!(e.contains("UTF-8"), "{e}");
}

#[test]
fn parse_dates_times_and_offsets() {
    assert_eq!(
        ok("d = 1979-05-27T07:32:00Z\n", "return toml.parse(subject).d"),
        "1979-05-27T07:32:00Z"
    );
    assert_eq!(
        ok("d = 1979-05-27t07:32:00z\n", "return toml.parse(subject).d"),
        "1979-05-27T07:32:00Z"
    );
    assert_eq!(
        ok("d = 1979-05-27 07:32:00\n", "return toml.parse(subject).d"),
        "1979-05-27T07:32:00"
    );
    assert_eq!(
        ok(
            "d = 1979-05-27 07:32:00.500+02:00\n",
            "return toml.parse(subject).d"
        ),
        "1979-05-27T07:32:00.5+02:00"
    );
    assert_eq!(
        ok("d = 07:32:00.5\n", "return toml.parse(subject).d"),
        "07:32:00.5"
    );
    assert_eq!(
        ok("d = 23:59:60\n", "return toml.parse(subject).d"),
        "23:59:60"
    );
    assert_eq!(
        ok("d = 1979-05-27\n", "return toml.parse(subject).d"),
        "1979-05-27"
    );
    assert_eq!(
        ok(
            "d = 1979-05-27T07:32:00-00:00\n",
            "return toml.parse(subject).d"
        ),
        "1979-05-27T07:32:00+00:00"
    );

    for bad in [
        "d = 2023-02-29\n",
        "d = 2024-13-01\n",
        "d = 2024-00-01\n",
        "d = 2024-01-32\n",
        "d = 24:00:00\n",
        "d = 23:60:00\n",
        "d = 23:59:61\n",
        "d = 1979-05-27T07:32:00+24:00\n",
        "d = 1979-05-27T07:32:00+02:60\n",
        "d = 1979-05-27T\n",
    ] {
        let e = err(bad, "return toml.parse(subject)");
        assert!(e.contains("toml.parse:"), "{bad:?}: {e}");
    }
}

#[test]
fn parse_keys_tables_arrays_and_duplicates() {
    // Bare, quoted, dotted keys and table headers
    assert_eq!(
        ok(
            "\"a\\u0062\" = 1\nc . d = 2\n[ e . f ]\ng = 3\n",
            "local t = toml.parse(subject) return t.ab .. ':' .. t.c.d .. ':' .. t.e.f.g"
        ),
        "1:2:3"
    );
    // Duplicate keys, quoted collisions and redefined tables
    err("a = 1\na = 2\n", "return toml.parse(subject)");
    err("\"a\" = 1\na = 2\n", "return toml.parse(subject)");
    err("[a]\nx = 1\n[a]\ny = 2\n", "return toml.parse(subject)");
    err("a.b = 1\n[a]\nc = 2\n", "return toml.parse(subject)");
    err("a = { b = 1 }\na.b = 2\n", "return toml.parse(subject)");
    err("[a]\nx = 1\n[[a]]\ny = 2\n", "return toml.parse(subject)");
    assert_eq!(
        ok(
            "a = 1\na = 2\n",
            "return toml.parse(subject, {duplicate_keys='last'}).a"
        ),
        "2"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n[a]\ny = 2\n",
            "local t = toml.parse(subject, {duplicate_keys='last'}).a return tostring(t.x) .. ':' .. tostring(t.y)"
        ),
        "nil:2"
    );
    // Arrays, arrays of tables, TOML 1.1 inline tables/mixed arrays/trailing commas
    assert_eq!(
        ok(
            "[[x]]\nn=1\n[[x]]\nn=2\n",
            "local t = toml.parse(subject) return #t.x .. ':' .. t.x[1].n .. t.x[2].n"
        ),
        "2:12"
    );
    assert_eq!(
        ok(
            "a = [1, 'x', true,]\n",
            "local t = toml.parse(subject) return type(t.a[1]) .. type(t.a[2]) .. type(t.a[3]) .. #t.a"
        ),
        "numberstringboolean3"
    );
    assert_eq!(
        ok(
            "a = {\n b = 1,\n c = 2,\n}\n",
            "local t = toml.parse(subject) return t.a.b .. ':' .. t.a.c"
        ),
        "1:2"
    );
    assert_eq!(
        ok("a = [1, 2,]\n", "local t = toml.parse(subject) return #t.a"),
        "2"
    );

    for bad in [
        "= 1\n",
        "[]\n",
        "[[]]\n",
        "[a\n]\n",
        "a. = 1\n",
        "a..b = 1\n",
        "a = { b = 1,, }\n",
        "a = [1,,2]\n",
        "[a] x = 1\n",
        "[a]\nx = 1\n[a]\ny = 2\n",
    ] {
        let e = err(bad, "return toml.parse(subject)");
        assert!(e.contains("toml.parse:"), "{bad:?}: {e}");
    }
}

#[test]
fn parse_depth_options_and_whitespace() {
    // max_depth counts value nesting
    assert!(err("a = [[1]]\n", "return toml.parse(subject, {max_depth = 1})").contains("deeper"));
    assert_eq!(
        ok(
            "a = [[1]]\n",
            "return toml.parse(subject, {max_depth = 2}).a[1][1]"
        ),
        "1"
    );
    assert!(
        err(
            "a = { b = { c = 1 } }\n",
            "return toml.parse(subject, {max_depth = 1})"
        )
        .contains("deeper")
    );
    assert_eq!(
        ok(
            "a = { b = { c = 1 } }\n",
            "return toml.parse(subject, {max_depth = 2}).a.b.c"
        ),
        "1"
    );
    assert!(
        err(
            "[a.b]\nc = 1\n",
            "return toml.parse(subject, {max_depth = 1})"
        )
        .contains("deeper")
    );
    assert_eq!(
        ok(
            "[a.b]\nc = 1\n",
            "return toml.parse(subject, {max_depth = 2}).a.b.c"
        ),
        "1"
    );

    // Option validation
    for script in [
        "return toml.parse(subject, {max_depth = 0})",
        "return toml.parse(subject, {max_depth = 1.5})",
        "return toml.parse(subject, {duplicate_keys = 'first'})",
        "return toml.parse(subject, {big_numbers = true})",
        "return toml.parse(subject, {unknown = true})",
        "return toml.parse(subject, 1)",
    ] {
        err("", script);
    }
    // CRLF is accepted, lone CR is rejected
    assert_eq!(
        ok("a = 1\r\nb = 2\r\n", "return toml.parse(subject).b"),
        "2"
    );
    err("a = 1\rb = 2\r", "return toml.parse(subject)");
    // BOM only at the start
    assert_eq!(ok("\u{FEFF}a = 1\n", "return toml.parse(subject).a"), "1");
    err("a = 1\n\u{FEFF}b = 2\n", "return toml.parse(subject)");
}

// ---------------------------------------------------------------------------
// Serialization edge cases
// ---------------------------------------------------------------------------

#[test]
fn to_string_roundtrip_formatting_and_errors() {
    assert_eq!(ok("", "return toml.to_string({})"), "");
    let round = ok(
        "",
        r#"local d = {b = 1, a = {x = table.array({1, 2}), y = "s"}, ["a b"] = "q\"\n\t\\"}
           local s = toml.to_string(d)
           local back = toml.parse(s)
           return back.b .. '|' .. back.a.x[2] .. '|' .. back.a.y .. '|' .. back["a b"]"#,
    );
    assert_eq!(round, "1|2|s|q\"\n\t\\");

    // Keys needing quoting are quoted automatically
    assert_eq!(
        ok("", "return toml.to_string({['a b'] = 1})"),
        "\"a b\" = 1\n"
    );
    // Whole floats serialize as integers; NaN/inf written as TOML literals
    assert_eq!(ok("", "return toml.to_string({a = 1.0})"), "a = 1\n");
    assert_eq!(ok("", "return toml.to_string({a = 0/0})"), "a = nan\n");
    assert_eq!(ok("", "return toml.to_string({a = 1/0})"), "a = inf\n");
    assert_eq!(ok("", "return toml.to_string({a = -1/0})"), "a = -inf\n");
    // Layout options
    assert_eq!(
        ok(
            "",
            "return toml.to_string({a = 1, t = {b = 2}}, {indent = 4, blank_lines = false, newline = 'crlf'}):gsub('\\r\\n', '<CRLF>')"
        ),
        "a = 1<CRLF>[t]<CRLF>    b = 2<CRLF>"
    );

    for bad in [
        "return toml.to_string(table.array({1}))",
        "return toml.to_string(42)",
        "return toml.to_string({a = {1, null}})",
        "return toml.to_string({a = {b = 1, c = 2}, {3}})",
        "return toml.to_string({a = {1, nil, 3}})",
        "return toml.to_string({a = function() end})",
        "return toml.to_string({a = \"\\255\"})",
        "return toml.to_string({[\"\\255\"] = 1})",
        "return toml.to_string({}, {indent = -1})",
        "return toml.to_string({}, {indent = 33})",
        "return toml.to_string({}, {blank_lines = 1})",
        "return toml.to_string({}, {newline = 'cr'})",
        "return toml.to_string({}, {big_numbers = 'string'})",
        "return toml.to_string({}, 1)",
    ] {
        err("", bad);
    }
    // Cyclic table is refused with a path
    let e = err("", "local t = {} t.a = t return toml.to_string(t)");
    assert!(e.contains("toml serialize error"), "{e}");
}

#[test]
fn typed_dates_and_times() {
    // Fields and canonical text
    assert_eq!(
        ok(
            "",
            "return tostring(toml.date{year = 0, month = 1, day = 1})"
        ),
        "0000-01-01"
    );
    assert_eq!(
        ok(
            "",
            "return tostring(toml.date{year = 9999, month = 12, day = 31})"
        ),
        "9999-12-31"
    );
    assert_eq!(
        ok(
            "",
            "return tostring(toml.time{hour = 23, minute = 59, second = 60})"
        ),
        "23:59:60"
    );
    assert_eq!(
        ok(
            "",
            "return tostring(toml.time{hour = 0, minute = 0, second = 0, nano = 500000000})"
        ),
        "00:00:00.5"
    );
    assert_eq!(
        ok(
            "",
            "return tostring(toml.datetime{year = 2024, month = 1, day = 2, hour = 7, minute = 32})"
        ),
        "2024-01-02T07:32:00"
    );
    assert_eq!(
        ok(
            "",
            "local d = toml.datetime{year = 2024, month = 1, day = 2, hour = 7, minute = 32, offset = -420} return tostring(d) .. '|' .. d.offset"
        ),
        "2024-01-02T07:32:00-07:00|-420"
    );
    assert_eq!(
        ok(
            "",
            "return tostring(toml.datetime{year = 2024, month = 1, day = 1, hour = 0, minute = 0, offset = 1439})"
        ),
        "2024-01-01T00:00:00+23:59"
    );
    assert_eq!(
        ok(
            "",
            "return toml.datetime('2024-01-02 07:32:00').offset == nil"
        ),
        "true"
    );
    assert_eq!(
        ok(
            "",
            "return toml.datetime('2024-01-02T07:32:00+02:00').offset"
        ),
        "120"
    );
    assert_eq!(ok("", "return tostring(toml.time('07:32'))"), "07:32:00");
    assert_eq!(
        ok("", "return typeof(toml.date{year=2024,month=1,day=2})"),
        "toml.date"
    );

    // Equality by value: Z and +00:00 differ, local and offset never equal
    assert_eq!(
        ok(
            "",
            "local a = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0,offset='Z'} local b = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0,offset=0} return tostring(a == b) .. '|' .. tostring(a) .. '|' .. tostring(b)"
        ),
        "false|2024-01-01T00:00:00Z|2024-01-01T00:00:00+00:00"
    );
    assert_eq!(
        ok(
            "",
            "local a = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0} local b = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0,offset=0} return tostring(a == b)"
        ),
        "false"
    );
    assert_eq!(
        ok(
            "",
            "local a = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0} local b = toml.datetime{year=2024,month=1,day=2,hour=0,minute=0} return tostring(a < b)"
        ),
        "true"
    );
    assert_eq!(
        ok(
            "",
            "local a = toml.date{year=2024,month=1,day=1} local b = toml.date{year=2024,month=1,day=1} return tostring(a <= b)"
        ),
        "true"
    );
    // Offset datetimes have no order
    let e = err(
        "",
        "local a = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0,offset='Z'} return a < a",
    );
    assert!(e.contains("no order"), "{e}");
    err(
        "",
        "local a = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0} local b = toml.datetime{year=2024,month=1,day=1,hour=0,minute=0,offset=0} return a < b",
    );

    // Invalid constructor inputs
    for bad in [
        "return toml.date{year = 2023, month = 2, day = 29}",
        "return toml.date{year = 2024, month = 0, day = 1}",
        "return toml.date{year = 2024, month = 13, day = 1}",
        "return toml.date{year = 10000, month = 1, day = 1}",
        "return toml.date{year = 2024, month = 1, day = 0}",
        "return toml.date{year = 2024, month = 1}",
        "return toml.date{year = 2024, month = 1, day = 1, extra = 1}",
        "return toml.date{year = 2024.5, month = 1, day = 1}",
        "return toml.date('2024-1-1')",
        "return toml.date('2024-01-02T00:00:00')",
        "return toml.time{hour = 24, minute = 0}",
        "return toml.time{hour = 0, minute = 60}",
        "return toml.time{hour = 0, minute = 0, second = 61}",
        "return toml.time{hour = 0, minute = 0, nano = 1000000000}",
        "return toml.time('2024-01-02')",
        "return toml.datetime{year = 2024, month = 1, day = 1, hour = 0, minute = 0, offset = -1440}",
        "return toml.datetime{year = 2024, month = 1, day = 1, hour = 0, minute = 0, offset = 1440}",
        "return toml.datetime{year = 2024, month = 1, day = 1, hour = 0, minute = 0, offset = 'Europe/Berlin'}",
    ] {
        err("", bad);
    }
    // Immutability and unknown fields
    err(
        "",
        "local d = toml.date{year=2024,month=1,day=1} d.year = 2025",
    );
    err(
        "",
        "local d = toml.date{year=2024,month=1,day=1} return d.nope",
    );
    // Cannot be written to other formats; path named in error
    for script in [
        "return yaml.to_string({a = toml.date{year=2024,month=1,day=1}})",
        "return json.to_string({a = toml.date{year=2024,month=1,day=1}})",
        "return hcl.to_string({a = toml.date{year=2024,month=1,day=1}})",
    ] {
        let e = err("", script);
        assert!(e.contains("cannot be written") && e.contains('a'), "{e}");
    }
}

// ---------------------------------------------------------------------------
// Editing (toml.edit) edge cases
// ---------------------------------------------------------------------------

#[test]
fn edit_get_has_parse_and_raw() {
    let doc =
        "a = 0x10 # tail\nbig = 9007199254740993\nd = 2024-01-02\ns = \"x\"\n[b]\nx = 1\nc = 2\n";
    assert_eq!(ok(doc, "return toml.edit(subject):parse({'a'})"), "16");
    assert_eq!(ok(doc, "return toml.edit(subject):get_raw({'a'})"), "0x10");
    assert_eq!(
        ok(doc, "return toml.edit(subject):get_raw({'d'})"),
        "2024-01-02"
    );
    assert_eq!(ok(doc, "return toml.edit(subject):get_raw({'s'})"), "\"x\"");
    // Integer into a table reads the entry at that position
    assert_eq!(
        ok("b = 1\nc = 2\n", "return toml.edit(subject):parse({2})"),
        "2"
    );
    assert_eq!(
        ok("b = 1\nc = 2\n", "return toml.edit(subject):parse({'b'})"),
        "1"
    );
    // Missing paths read nil/false; edits raise
    assert_eq!(
        ok(
            doc,
            "return tostring(toml.edit(subject):parse({'missing'}))"
        ),
        "nil"
    );
    assert_eq!(
        ok(doc, "return tostring(toml.edit(subject):get({'missing'}))"),
        "nil"
    );
    assert_eq!(
        ok(doc, "return tostring(toml.edit(subject):has({'missing'}))"),
        "false"
    );
    err(doc, "return toml.edit(subject):set({'missing', 'x'}, 1)");
    // The root document and tables made of headers/dotted keys are not one value of raw text
    assert_eq!(ok("a = 1\n", "return toml.edit(subject):parse({}).a"), "1");
    err(doc, "return toml.edit(subject):get_raw({})");
    err(doc, "return toml.edit(subject):get_raw({'b'})");
    err("a.b = 1\n", "return toml.edit(subject):get_raw({'a'})");
    // Big numbers: get keeps digits, parse needs big_numbers option
    assert_eq!(
        ok(doc, "return tostring(toml.edit(subject):get({'big'}))"),
        "9007199254740993"
    );
    err(doc, "return toml.edit(subject):parse({'big'})");
    assert_eq!(
        ok(
            doc,
            "return toml.edit(subject, {big_numbers='string'}):parse({'big'})"
        ),
        "9007199254740993"
    );
    // Bad paths
    for script in [
        "return toml.edit(subject):parse({'a', 0})",
        "return toml.edit(subject):parse(true)",
    ] {
        err(doc, script);
    }
    // A scalar has no children: paths through it read as absent
    assert_eq!(
        ok(doc, "return tostring(toml.edit(subject):parse({'a', 'x'}))"),
        "nil"
    );
}

#[test]
fn edit_set_insert_and_raw_values() {
    // set scalar/table/date, preserving comments and adding a missing last key
    assert_eq!(
        ok(
            "# lead\na = 1 # tail\n",
            "return toml.edit(subject):set({'a'}, 2):to_string()"
        ),
        "# lead\na = 2 # tail\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n",
            "return toml.edit(subject):set({'a', 'y'}, {b = 2}):to_string()"
        ),
        "[a]\nx = 1\n\n[a.y]\nb = 2\n"
    );
    err("a = 1\n", "return toml.edit(subject):set({'a', 'b'}, 2)");
    assert_eq!(
        ok(
            "d = 2024-01-02\ne = 1\n",
            "return toml.edit(subject):set({'e'}, toml.date{year=2024,month=5,day=6}):to_string()"
        ),
        "d = 2024-01-02\ne = 2024-05-06\n"
    );
    assert_eq!(
        ok(
            "d = 2024-01-02\ne = 1\n",
            "local c = toml.edit(subject) c:set({'e'}, c:get({'d'})) return c:to_string()"
        ),
        "d = 2024-01-02\ne = 2024-01-02\n"
    );
    // nil is refused; root cannot be replaced by an array/scalar
    err("a = 1\n", "return toml.edit(subject):set({'a'}, nil)");
    err("a = 1\n", "return toml.edit(subject):set({}, 1)");
    err("a = 1\n", "return toml.edit(subject):set({}, {b = 2})");
    // Array append at len+1 is allowed; len+2 fails
    assert_eq!(
        ok(
            "a = [1, 2]\n",
            "return toml.edit(subject):set({'a', 3}, 3):to_string()"
        ),
        "a = [1, 2, 3]\n"
    );
    err("a = [1, 2]\n", "return toml.edit(subject):set({'a', 4}, 4)");
    // set_raw validates one value, no leading/trailing whitespace or comments
    assert_eq!(
        ok(
            "a = 1\n",
            "return toml.edit(subject):set_raw({'a'}, \"'x'\"):to_string()"
        ),
        "a = 'x'\n"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return toml.edit(subject):set_raw({'a'}, '[1, 2,]'):to_string()"
        ),
        "a = [1, 2,]\n"
    );
    for bad in ["", " 2 ", "1 # c", "1, 2", "1\n2", "2024-02-30"] {
        err(
            "a = 1\n",
            &format!("return toml.edit(subject):set_raw({{'a'}}, {:?})", bad),
        );
    }
    // insert attributes and array elements at 1-based positions
    assert_eq!(
        ok(
            "[a]\nx = 1\ny = 2\n",
            "return toml.edit(subject):insert({'a'}, 'z', 3, 1):to_string()"
        ),
        "[a]\nz = 3\nx = 1\ny = 2\n"
    );
    assert_eq!(
        ok(
            "a = [1, 3]\n",
            "return toml.edit(subject):insert({'a'}, 2, 2):to_string()"
        ),
        "a = [1, 2, 3]\n"
    );
    assert_eq!(
        ok(
            "a = [1]\n",
            "return toml.edit(subject):insert({'a'}, nil, 2):to_string()"
        ),
        "a = [1, 2]\n"
    );
    err("a = 1\n", "return toml.edit(subject):insert({}, 'a', 2)");
    err("a = 1\n", "return toml.edit(subject):insert({}, 'b', 2, 0)");
    err("a = 1\n", "return toml.edit(subject):insert({}, 'b', 2, 3)");
    err("a = [1]\n", "return toml.edit(subject):insert({'a'}, 5, 2)");
    err(
        "a = [1]\n",
        "return toml.edit(subject):insert({'a'}, 'x', 2)",
    );
    err(
        "a = 1\n",
        "return toml.edit(subject):insert_raw({'b'}, '1, 2')",
    );
    // Refused edits leave text unchanged
    assert_eq!(
        ok(
            "a = 1\n",
            "local c = toml.edit(subject) pcall(function() c:set_raw({'a'}, 'x.') end) return c:to_string()"
        ),
        "a = 1\n"
    );
}

#[test]
fn edit_remove_rename_move_edge_cases() {
    // Removing a section also removes its subtables; array-of-tables elements remove cleanly
    assert_eq!(
        ok(
            "[a]\nx = 1\n[a.b]\ny = 2\n[c]\nz = 3\n",
            "return toml.edit(subject):remove({'a'}):to_string()"
        ),
        "[c]\nz = 3\n"
    );
    assert_eq!(
        ok(
            "[[x]]\nn=1\n[[x]]\nn=2\n[[x]]\nn=3\n",
            "return toml.edit(subject):remove({'x', 2}):to_string()"
        ),
        "[[x]]\nn=1\n[[x]]\nn=3\n"
    );
    assert_eq!(
        ok(
            "xs = [1, 2, 3]\n",
            "return toml.edit(subject):remove({'xs', 2}):to_string()"
        ),
        "xs = [1, 3]\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1, y = 2 }\n",
            "return toml.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = { y = 2 }\n"
    );
    err("a = 1\n", "return toml.edit(subject):remove({})");
    err("a = 1\n", "return toml.edit(subject):remove({'missing'})");
    err(
        "a = 1\n",
        "return toml.edit(subject):remove({'a'}, {unknown = true})",
    );
    err(
        "a = 1\n",
        "return toml.edit(subject):remove({'a'}, {comment = 1})",
    );
    // rename keys/tables/array-of-tables, quoting when needed, collisions refused
    assert_eq!(
        ok(
            "a = 1\n",
            "return toml.edit(subject):rename_key({'a'}, 'b c'):to_string()"
        ),
        "\"b c\" = 1\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n[a.b]\ny = 2\n",
            "return toml.edit(subject):rename_key({'a'}, 'c'):to_string()"
        ),
        "[c]\nx = 1\n[c.b]\ny = 2\n"
    );
    assert_eq!(
        ok(
            "[[a]]\nx = 1\n",
            "return toml.edit(subject):rename_key({'a'}, 'b'):to_string()"
        ),
        "[[b]]\nx = 1\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n",
            "return toml.edit(subject):rename_key({'a', 'x'}, 'y'):to_string()"
        ),
        "[a]\ny = 1\n"
    );
    err(
        "a = 1\nb = 2\n",
        "return toml.edit(subject):rename_key({'a'}, 'b')",
    );
    // move array element, table key, and section with its comments
    assert_eq!(
        ok(
            "a = [1, 2, 3]\n",
            "return toml.edit(subject):move({'a', 1}, 3):to_string()"
        ),
        "a = [2, 3, 1]\n"
    );
    assert_eq!(
        ok(
            "a=1\nb=2\n",
            "return toml.edit(subject):move({'b'}, 1):to_string()"
        ),
        "b=2\na=1\n"
    );
    assert_eq!(
        ok(
            "# a\n[a]\nx=1\n# b\n[b]\ny=2\n",
            "return toml.edit(subject):move({'b'}, 1):to_string()"
        ),
        "# b\n[b]\ny=2\n# a\n[a]\nx=1\n"
    );
    assert_eq!(
        ok(
            "[[a]]\nx=1\n[[a]]\nx=2\n",
            "return toml.edit(subject):move({'a', 1}, 2):to_string()"
        ),
        "[[a]]\nx=2\n[[a]]\nx=1\n"
    );
    for script in [
        "return toml.edit(subject):move({'a'}, 0)",
        "return toml.edit(subject):move({'a'}, 2)",
        "return toml.edit(subject):move({'a', 1}, 4)",
    ] {
        err("a = [1]\n", script);
    }
}

#[test]
fn edit_sort_and_restyle() {
    assert_eq!(
        ok(
            "b = 1\na = 2\n",
            "return toml.edit(subject):sort({}):to_string()"
        ),
        "a = 2\nb = 1\n"
    );
    assert_eq!(
        ok(
            "a = 2\nb = 1\n",
            "return toml.edit(subject):sort({}, 'desc'):to_string()"
        ),
        "b = 1\na = 2\n"
    );
    assert_eq!(
        ok(
            "# b comment\nb = 1\n# a comment\na = 2\n",
            "return toml.edit(subject):sort({}):to_string()"
        ),
        "# a comment\na = 2\n# b comment\nb = 1\n"
    );
    assert_eq!(
        ok(
            "b = 1 # b\na = 2 # a\n",
            "return toml.edit(subject):sort({}):to_string()"
        ),
        "a = 2 # a\nb = 1 # b\n"
    );
    assert_eq!(
        ok(
            "[z]\nx=1\n[a]\ny=2\n",
            "return toml.edit(subject):sort({}):to_string()"
        ),
        "[a]\ny=2\n[z]\nx=1\n"
    );
    err("a = [2, 1]\n", "return toml.edit(subject):sort({'a'})");
    err("a = 1\n", "return toml.edit(subject):sort({}, 'bogus')");
    assert_eq!(
        ok(
            "b = 1\na = 2\n",
            "local c = toml.edit(subject) pcall(function() c:sort({}, function() error('boom') end) end) return c:to_string()"
        ),
        "b = 1\na = 2\n"
    );
    err(
        "b = 1\na = 2\n",
        "local c = toml.edit(subject) return c:sort({}, function(a,b) local _ = c:has({'a'}) return a < b end)",
    );

    // restyle section/inline/dotted, preserving comments and quoting keys
    assert_eq!(
        ok(
            "# lead\na = { x = 1 } # tail\n",
            "return toml.edit(subject):restyle({'a'}, 'section'):to_string()"
        ),
        "# lead\n[a] # tail\nx = 1\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n[a.b]\ny = 2\n",
            "return toml.edit(subject):restyle({'a'}, 'inline'):to_string()"
        ),
        "a = { x = 1, b = { y = 2 } }\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n[a.b]\ny = 2\n",
            "return toml.edit(subject):restyle({'a'}, 'dotted'):to_string()"
        ),
        "a.x = 1\na.b.y = 2\n"
    );
    assert_eq!(
        ok(
            "a = { \"x.y\" = 1, \"a b\" = 2 }\n",
            "return toml.edit(subject):restyle({'a'}, 'section'):to_string()"
        ),
        "[a]\n\"x.y\" = 1\n\"a b\" = 2\n"
    );
    assert_eq!(
        ok(
            "[\"a b\"]\nx = 1\n",
            "return toml.edit(subject):restyle({'a b'}, 'dotted'):to_string()"
        ),
        "\"a b\".x = 1\n"
    );
    err(
        "a = 1\n",
        "return toml.edit(subject):restyle({'a'}, 'inline')",
    );
    err(
        "a = [1]\n",
        "return toml.edit(subject):restyle({'a'}, 'inline')",
    );
    err(
        "a = 1\n",
        "return toml.edit(subject):restyle({'a'}, 'bogus')",
    );
}

#[test]
fn bug_edit_sort_comparator_accepts_non_bool_as_truthy() {
    // json.edit rejects non-boolean comparator results ("the comparator must return a boolean")
    let e = err(
        "b = 1\na = 2\n",
        "return toml.edit(subject):sort({}, function() return 1 end)",
    );
    assert!(e.contains("boolean"), "{e}");
}

#[test]
fn bug_edit_restyle_implicit_table_should_raise_explanation() {
    // docs: "A table that exists only as dotted keys or only as the parent of
    // deeper sections has no node for comments or restyle; those calls raise an explanation."
    err(
        "a.b = 1\n",
        "return toml.edit(subject):restyle({'a'}, 'inline')",
    );
    err(
        "[a.b]\nx = 1\n",
        "return toml.edit(subject):restyle({'a'}, 'inline')",
    );
}

#[test]
fn edit_comments_and_trivia() {
    let doc = "# lead\n[a] # head\nx = 1 # tail\n";
    assert_eq!(ok(doc, "return toml.edit(subject):comment({'a'})"), "lead");
    assert_eq!(
        ok(doc, "return toml.edit(subject):trailing_comment({'a'})"),
        "head"
    );
    assert_eq!(
        ok(
            doc,
            "return toml.edit(subject):trailing_comment({'a', 'x'})"
        ),
        "tail"
    );
    assert_eq!(
        ok(
            "#\na = 1\n",
            "local v = toml.edit(subject):comment({'a'}) return v == '' and 'empty' or v"
        ),
        "empty"
    );
    // Leading comments may be multiple lines; trailing comments are one line
    assert_eq!(
        ok(
            "a = 1\n",
            r#"return toml.edit(subject):set_comment({'a'}, 'l1\nl2'):to_string()"#
        ),
        "# l1\n# l2\na = 1\n"
    );
    err(
        "a = 1\n",
        r#"return toml.edit(subject):set_trailing_comment({'a'}, 'l1\nl2')"#,
    );
    err(
        "a = 1\n",
        "return toml.edit(subject):set_comment({'a'}, nil)",
    );
    // Replacing a comment keeps marker padding and spacing
    let spaced = "a = 1  #\nb = 2\n";
    assert_eq!(
        ok(
            spaced,
            "local c = toml.edit(subject) c:set_trailing_comment({'a'}, 'new') return c:to_string()"
        ),
        "a = 1  # new\nb = 2\n"
    );
    for d in ["#foo\na = 1\n", "# bar\na = 1\n", "a = 1  #tail\n"] {
        let script = "local c = toml.edit(subject)\n\
            local lead = c:comment({'a'})\n\
            local trail = c:trailing_comment({'a'})\n\
            if lead then c:set_comment({'a'}, lead) end\n\
            if trail then c:set_trailing_comment({'a'}, trail) end\n\
            return c:to_string()";
        assert_eq!(ok(d, script), d);
    }
    // Dotted-only / implicit parent has no node to write a comment on
    err(
        "a.b = 1\n",
        "return toml.edit(subject):set_comment({'a'}, 'hi')",
    );
    err(
        "[a.b]\nx = 1\n",
        "return toml.edit(subject):set_comment({'a'}, 'hi')",
    );
    err(
        "a = 1\n",
        "return toml.edit(subject):comment({'a'}, 'extra')",
    );

    // Trivia read/write: gaps between entries, before sections, and inside comment-only files
    assert_eq!(
        ok(
            "# lead\n[a]\nx = 1\n",
            "local t = toml.edit(subject):trivia_before({'a'}) return #t .. ':' .. t[1]"
        ),
        "1:# lead"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n# foot\n",
            "local t = toml.edit(subject):trivia_after({'a'}) return #t .. ':' .. t[1]"
        ),
        "1:# foot"
    );
    assert_eq!(
        ok(
            "# only\n# c\n",
            "local t = toml.edit(subject):trivia_inside({}) return #t"
        ),
        "2"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return tostring(toml.edit(subject):trivia_inside({}))"
        ),
        "nil"
    );
    assert_eq!(
        ok(
            "a=1\nb=2\n",
            "return toml.edit(subject):set_trivia_before({'b'}, {'# hi'}):to_string()"
        ),
        "a=1\n# hi\nb=2\n"
    );
    assert_eq!(
        ok(
            "",
            "return toml.edit(subject):set_trivia_inside({}, {'# c'}):to_string()"
        ),
        "# c\n"
    );
    let tdoc = "# head\n\na = 1\n\n[b]\n# inside\nx = 2\n# foot\n";
    let script = "local c = toml.edit(subject)\n\
        c:set_trivia_before({'a'}, c:trivia_before({'a'}))\n\
         :set_trivia_after({'a'}, c:trivia_after({'a'}))\n\
         :set_trivia_before({'b'}, c:trivia_before({'b'}))\n\
         :set_trivia_after({'b'}, c:trivia_after({'b'}))\n\
        return c:to_string()";
    assert_eq!(ok(tdoc, script), tdoc);
    err(
        "a=1\n",
        "return toml.edit(subject):set_trivia_before({'a'}, {'not a comment'})",
    );
    err(
        "a=1\n",
        "return toml.edit(subject):set_trivia_before({'a'}, {'a=2'})",
    );
    err(
        "a=1\n",
        "return toml.edit(subject):set_trivia_before({'a'}, nil)",
    );
}

#[test]
fn edit_views_select_and_matching() {
    // Views: path, key, items, rename moves view, stale view errors with absolute path
    let doc = "[a]\nx = 1\ny = 2\n";
    assert_eq!(
        ok(
            doc,
            "local c = toml.edit(subject) local v = c:at({'a','x'}) return v:key() .. ':' .. #v:path() .. ':' .. tostring(v:parse())"
        ),
        "x:2:1"
    );
    assert_eq!(
        ok(doc, "local c = toml.edit(subject) return #c:items({'a'})"),
        "2"
    );
    let stale = err(
        "a = 1\nb = 2\n",
        "local c = toml.edit(subject) local v = c:at({'a'}) c:remove({'a'}) return v:parse()",
    );
    assert!(stale.contains("nothing at a"), "{stale}");
    assert_eq!(
        ok(
            "a = 1\nb = 2\n",
            "local c = toml.edit(subject) local v = c:at({'b'}) c:remove({'a'}) return v:parse()"
        ),
        "2"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "local c = toml.edit(subject) local v = c:at({'a'}) v:rename_key({}, 'z') return v:path()[1] .. ':' .. c:to_string()"
        ),
        "z:z = 1\n"
    );
    err("a = 1\n", "return toml.edit(subject):at({'a'}):to_string()");
    err("a = 1\n", "return toml.edit(subject):items({'a'})");

    // Select: any, filters, scalar matches no filter, typed date comparison, nth with filters
    assert_eq!(
        ok(
            "a = 1\nb = 2\nc = 3\n",
            "return #toml.edit(subject):select({toml.any})"
        ),
        "3"
    );
    assert_eq!(
        ok(
            "xs = [{name='a'}, {name='b'}, {other=1}]\n",
            "local c = toml.edit(subject) return #c:select({'xs', {where_not = {name='a'}}}) .. ':' .. #c:select({'xs', {has_not = {'name'}}})"
        ),
        "2:1"
    );
    // Scalars match no filter, not even where_not/has_not
    assert_eq!(
        ok(
            "xs = [1, {name='a'}, 2]\n",
            "local c = toml.edit(subject) return #c:select({'xs', {where_not = {name='a'}}}) .. ':' .. #c:select({'xs', {has_not = {'name'}}})"
        ),
        "0:0"
    );
    assert_eq!(
        ok(
            "xs = [{n=1},{n=2},{n=2}]\n",
            "return #toml.edit(subject):select({'xs', {where={n=2}, nth=2}})"
        ),
        "1"
    );
    assert_eq!(
        ok(
            "xs = [{d=2024-01-02}]\n",
            "local c = toml.edit(subject) return #c:select({'xs', {where={d=toml.date{year=2024,month=1,day=2}}}}) .. ':' .. #c:select({'xs', {where={d='2024-01-02'}}})"
        ),
        "1:1"
    );
    // A match step with only nth does not match scalar children (consistent family behavior)
    assert_eq!(
        ok(
            "xs = [1, 2, 3]\n",
            "return #toml.edit(subject):select({'xs', {nth=2}})"
        ),
        "0"
    );
    assert_eq!(
        ok(
            "xs = [{n=1},{n=2}]\n",
            "return #toml.edit(subject):select({'xs', {nth=2}})"
        ),
        "1"
    );
}

#[test]
fn edit_options_duplicates_and_depth() {
    let doc = "a = 1\na = 2\n";
    err(doc, "return toml.edit(subject):parse({'a'})");
    assert_eq!(
        ok(
            doc,
            "return toml.edit(subject, {duplicate_keys='last'}):parse({'a'})"
        ),
        "2"
    );
    assert_eq!(
        ok(
            doc,
            "return toml.edit(subject, {duplicate_keys='last'}):has({'a'})"
        ),
        "true"
    );
    // Edits never guess between duplicate keys even with duplicate_keys = "last"
    err(
        doc,
        "return toml.edit(subject, {duplicate_keys='last'}):set({'a'}, 3)",
    );
    // max_depth only validates reads / opening
    err(
        "a = [[1]]\n",
        "return toml.edit(subject, {max_depth = 1}):parse({'a'})",
    );
    assert_eq!(
        ok(
            "a = [[1]]\n",
            "return toml.edit(subject, {max_depth = 2}):parse({'a', 1, 1})"
        ),
        "1"
    );
    // Bad options
    err(doc, "return toml.edit(subject, {duplicate_keys='first'})");
    err(doc, "return toml.edit(subject, {max_depth=0})");
    err(doc, "return toml.edit(subject, {big_numbers='x'})");
    err(doc, "return toml.edit(subject, {unknown=true})");
}

// ---------------------------------------------------------------------------
// Cardinality transitions: 0 <-> 1 <-> 2 for lists and maps
// ---------------------------------------------------------------------------

#[test]
fn edit_cardinality_list_and_map_transitions() {
    // Array: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "a = []\n",
            "return toml.edit(subject):insert({'a'}, 1, 1):to_string()"
        ),
        "a = [1]\n"
    );
    assert_eq!(
        ok(
            "a = []\n",
            "return toml.edit(subject):set({'a', 1}, 1):to_string()"
        ),
        "a = [1]\n"
    );
    assert_eq!(
        ok(
            "a = []\n",
            "local c = toml.edit(subject) c:insert({'a'}, 1, 1) c:insert({'a'}, 2, 2) return c:to_string()"
        ),
        "a = [1, 2]\n"
    );
    assert_eq!(
        ok(
            "a = []\n",
            "local c = toml.edit(subject) c:insert({'a'}, 1, 1) c:insert({'a'}, 2, 2) c:remove({'a', 1}) return c:to_string()"
        ),
        "a = [2]\n"
    );
    assert_eq!(
        ok(
            "a = []\n",
            "local c = toml.edit(subject) c:insert({'a'}, 1, 1) c:remove({'a', 1}) return c:to_string()"
        ),
        "a = []\n"
    );
    assert_eq!(
        ok(
            "a = [1]\n",
            "return toml.edit(subject):insert({'a'}, 2, 2):to_string()"
        ),
        "a = [1, 2]\n"
    );
    assert_eq!(
        ok(
            "a = [1]\n",
            "return toml.edit(subject):remove({'a', 1}):to_string()"
        ),
        "a = []\n"
    );
    assert_eq!(
        ok(
            "a = [ 1 ]\n",
            "return toml.edit(subject):insert({'a'}, 2, 2):to_string()"
        ),
        "a = [ 1, 2 ]\n"
    );
    assert_eq!(
        ok(
            "a = [ 1 ]\n",
            "return toml.edit(subject):remove({'a', 1}):to_string()"
        ),
        "a = []\n"
    );
    assert_eq!(
        ok(
            "a = [1,]\n",
            "return toml.edit(subject):insert({'a'}, 2, 2):to_string()"
        ),
        "a = [1, 2,]\n"
    );
    assert_eq!(
        ok(
            "a = [1,]\n",
            "return toml.edit(subject):remove({'a', 1}):to_string()"
        ),
        "a = []\n"
    );
    assert_eq!(
        ok(
            "a = [\n  1\n]\n",
            "return toml.edit(subject):insert({'a'}, 2, 2):to_string()"
        ),
        "a = [\n  1,\n  2\n]\n"
    );
    assert_eq!(
        ok(
            "a = [\n  1\n]\n",
            "return toml.edit(subject):remove({'a', 1}):to_string()"
        ),
        "a = []\n"
    );

    // Inline table map: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "a = {}\n",
            "return toml.edit(subject):insert({'a'}, 'x', 1):to_string()"
        ),
        "a = { x = 1 }\n"
    );
    assert_eq!(
        ok(
            "a = {}\n",
            "return toml.edit(subject):set({'a', 'x'}, 1):to_string()"
        ),
        "a = { x = 1 }\n"
    );
    assert_eq!(
        ok(
            "a = {}\n",
            "local c = toml.edit(subject) c:insert({'a'}, 'x', 1) c:insert({'a'}, 'y', 2) return c:to_string()"
        ),
        "a = { x = 1, y = 2 }\n"
    );
    assert_eq!(
        ok(
            "a = {}\n",
            "local c = toml.edit(subject) c:insert({'a'}, 'x', 1) c:insert({'a'}, 'y', 2) c:remove({'a', 'x'}) return c:to_string()"
        ),
        "a = { y = 2 }\n"
    );
    assert_eq!(
        ok(
            "a = {x = 1}\n",
            "return toml.edit(subject):insert({'a'}, 'y', 2):to_string()"
        ),
        "a = {x = 1, y = 2}\n"
    );
    assert_eq!(
        ok(
            "a = {x = 1}\n",
            "return toml.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = {}\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1 }\n",
            "return toml.edit(subject):insert({'a'}, 'y', 2):to_string()"
        ),
        "a = { x = 1, y = 2 }\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1 }\n",
            "return toml.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = {}\n"
    );

    // Section table map: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "[a]\n",
            "return toml.edit(subject):insert({'a'}, 'x', 1):to_string()"
        ),
        "[a]\nx = 1\n"
    );
    assert_eq!(
        ok(
            "[a]\n",
            "local c = toml.edit(subject) c:insert({'a'}, 'x', 1) c:insert({'a'}, 'y', 2) return c:to_string()"
        ),
        "[a]\nx = 1\ny = 2\n"
    );
    assert_eq!(
        ok(
            "[a]\n",
            "local c = toml.edit(subject) c:insert({'a'}, 'x', 1) c:remove({'a', 'x'}) return c:to_string()"
        ),
        "[a]\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n",
            "return toml.edit(subject):insert({'a'}, 'y', 2):to_string()"
        ),
        "[a]\nx = 1\ny = 2\n"
    );
    assert_eq!(
        ok(
            "[a]\nx = 1\n",
            "return toml.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "[a]\n"
    );

    // Root table map and array-of-tables list
    assert_eq!(
        ok(
            "",
            "return toml.edit(subject):insert({}, 'a', 1):to_string()"
        ),
        "a = 1\n"
    );
    assert_eq!(
        ok("", "return toml.edit(subject):set({'a'}, 1):to_string()"),
        "a = 1\n"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return toml.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "a = 1\nb = 2\n"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return toml.edit(subject):remove({'a'}):to_string()"
        ),
        ""
    );
    assert_eq!(
        ok(
            "[[x]]\na = 1\n",
            "return toml.edit(subject):set({'x', 2}, {a = 2}):to_string()"
        ),
        "[[x]]\na = 1\n\n[[x]]\na = 2\n"
    );
    assert_eq!(
        ok(
            "[[x]]\na = 1\n[[x]]\na = 2\n",
            "return toml.edit(subject):remove({'x', 1}):to_string()"
        ),
        "[[x]]\na = 2\n"
    );
    assert_eq!(
        ok(
            "[[x]]\na = 1\n",
            "return toml.edit(subject):remove({'x', 1}):to_string()"
        ),
        ""
    );

    // Outer trailing comments stay after the list/map value
    assert_eq!(
        ok(
            "a = [1] # c\n",
            "return toml.edit(subject):insert({'a'}, nil, 2):to_string()"
        ),
        "a = [1, 2] # c\n"
    );
    assert_eq!(
        ok(
            "a = [1] # c\n",
            "return toml.edit(subject):remove({'a', 1}):to_string()"
        ),
        "a = [] # c\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1 } # c\n",
            "return toml.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = {} # c\n"
    );
}
