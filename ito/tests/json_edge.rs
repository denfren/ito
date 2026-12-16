use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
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
// Parsing edge cases (RFC 8259 + comments, default options)
// ---------------------------------------------------------------------------

#[test]
fn parse_empty_and_whitespace_only_inputs_fail() {
    for input in [
        "",
        "   ",
        "\t\r\n",
        "// just a comment\n",
        "/* only comment */",
    ] {
        let e = err(input, "return json.parse(subject)");
        assert!(e.contains("json.parse:"), "{input:?}: {e}");
    }
}

#[test]
fn parse_bom_only_at_offset_zero() {
    assert_eq!(ok("\u{FEFF}42", "return json.parse(subject)"), "42");
    assert_eq!(ok("\u{FEFF}{\"a\":1}", "return json.parse(subject).a"), "1");
    // Double BOM or mid-document BOM must fail
    err("\u{FEFF}\u{FEFF}42", "return json.parse(subject)");
    err("{\u{FEFF}\"a\":1}", "return json.parse(subject)");
    err("[1,\u{FEFF}2]", "return json.parse(subject)");
    err("42\u{FEFF}", "return json.parse(subject)");
}

#[test]
fn parse_whitespace_and_cr_rules() {
    // Bare \r is valid JSON whitespace in RFC 8259
    assert_eq!(ok("{\r\"a\"\r:\r1\r}", "return json.parse(subject).a"), "1");
    // Line comment terminated by bare \r must not swallow the value on next "line"
    assert_eq!(
        ok("// comment\r{\"a\": 1}", "return json.parse(subject).a"),
        "1"
    );
    // Non-RFC-8259 whitespace must be rejected
    for ws in [
        "\u{00A0}", "\u{2003}", "\u{2028}", "\u{2029}", "\x0B", "\x0C",
    ] {
        let s = format!("{ws}1");
        err(&s, "return json.parse(subject)");
    }
}

#[test]
fn parse_comment_edge_cases() {
    assert_eq!(
        ok("/**/{}", "return json.to_string(json.parse(subject))"),
        "{}"
    );
    assert_eq!(ok("1// eof", "return json.parse(subject)"), "1");
    assert_eq!(
        ok("{\"a\"/*c*/:/*c*/1}", "return json.parse(subject).a"),
        "1"
    );
    // /*/ is unclosed (not a complete /**/ comment)
    err("/*/ 1", "return json.parse(subject)");
    err("/* unclosed", "return json.parse(subject)");
    // Nested block comments are not supported: /* a /* b */ c */ leaves c */ outside
    err("/* a /* b */ c */ 1", "return json.parse(subject)");
}

#[test]
fn parse_rejects_quirks_by_default() {
    for bad in [
        "[1,]",
        "{\"a\":1,}",
        "[,]",
        "{,}",
        "[1,,2]",
        "{\"a\"}",
        "{1: 2}",
        "{a: 1}",
        "'hello'",
        "NaN",
        "Infinity",
        "-Infinity",
        "undefined",
        "1 2",
        "{}{}",
        "[1][2]",
        "\"a\"\"b\"",
        "nullx",
        "true1",
        "false_",
        "0x10",
        "+1",
        "01",
        "-01",
        ".5",
        "1.",
        "1.e2",
        "1e",
        "1e+",
        "1e-",
        "1-2",
    ] {
        err(bad, "return json.parse(subject)");
    }
}

#[test]
fn parse_number_boundaries_and_special_spellings() {
    assert_eq!(ok("0", "return json.parse(subject)"), "0");
    assert_eq!(ok("-0", "return json.parse(subject)"), "0");
    assert_eq!(ok("-0.0", "return json.parse(subject)"), "-0");
    assert_eq!(ok("0e0", "return json.parse(subject)"), "0");
    assert_eq!(ok("0E+0", "return json.parse(subject)"), "0");
    assert_eq!(ok("0e-0", "return json.parse(subject)"), "0");

    // 2^53 and -2^53 are exact in IEEE 754 double
    assert_eq!(
        ok("9007199254740992", "return tostring(json.parse(subject))"),
        "9007199254740992"
    );
    assert_eq!(
        ok("-9007199254740992", "return tostring(json.parse(subject))"),
        "-9007199254740992"
    );
    // 2^53 + 1 and -2^53 - 1 are not exact -> must error by default
    err("9007199254740993", "return json.parse(subject)");
    err("-9007199254740993", "return json.parse(subject)");
    // Huge integers and overflowing floats must error
    err("100000000000000000000", "return json.parse(subject)");
    err("1e309", "return json.parse(subject)");
    err("-1e309", "return json.parse(subject)");
    err("1e999", "return json.parse(subject)");

    // Large float within f64 range with no decimal point (e.g. 1e20)
    assert_eq!(ok("1e20", "return type(json.parse(subject))"), "number");
    // Underflow to 0.0 (1e-400)
    assert_eq!(ok("1e-400", "return type(json.parse(subject))"), "number");
}

#[test]
fn parse_string_escapes_del_and_surrogates() {
    // All standard escapes
    assert_eq!(
        ok(
            r#""\"\\\/\b\f\n\r\t\u0041\u007f""#,
            "return json.parse(subject)"
        ),
        "\"\\/\x08\x0c\n\r\t\x41\x7f"
    );
    // U+007F (DEL) is allowed unescaped in RFC 8259
    assert_eq!(ok("\"\x7f\"", "return json.parse(subject)"), "\x7f");
    // Raw control chars 0x00..0x1F must be rejected
    for b in 0u8..=0x1F {
        let mut s = b"\"".to_vec();
        s.push(b);
        s.push(b'"');
        let lua = lua();
        lua.globals()
            .set("subject", lua.create_string(&s).unwrap())
            .unwrap();
        assert!(
            lua.load("return json.parse(subject)")
                .eval::<Value>()
                .is_err(),
            "raw byte 0x{b:02X} should be rejected"
        );
    }
    // Invalid escapes
    for bad in [
        r#""\'""#,
        r#""\a""#,
        r#""\0""#,
        r#""\x41""#,
        r#""\u123""#,
        r#""\u123G""#,
        r#""\u{1F600}""#,
    ] {
        err(bad, "return json.parse(subject)");
    }
    // Valid surrogate pair -> UTF-8 emoji
    assert_eq!(ok(r#""\ud83d\ude00""#, "return json.parse(subject)"), "😀");
    // Lone surrogates must fail when decoding to Luau UTF-8 string
    for bad in [
        r#""\ud800""#,
        r#""\udfff""#,
        r#""\ud800a""#,
        r#""\udc00\ud800""#,
        r#""\ud800\ud800""#,
    ] {
        err(bad, "return json.parse(subject)");
    }
    // Lone surrogate in object key
    err(r#"{"\ud800": 1}"#, "return json.parse(subject)");
}

#[test]
fn parse_escaped_duplicate_keys_detected() {
    err(r#"{"a": 1, "\u0061": 2}"#, "return json.parse(subject)");
    err(r#"{"\u0041": 1, "A": 2}"#, "return json.parse(subject)");
}

#[test]
fn parse_max_depth_exact_boundary() {
    let ok_128 = format!("{}1{}", "[".repeat(128), "]".repeat(128));
    assert_eq!(ok(&ok_128, "return type(json.parse(subject))"), "table");

    let fail_129 = format!("{}1{}", "[".repeat(129), "]".repeat(129));
    err(&fail_129, "return json.parse(subject)");

    let mixed_128 = format!("{{\"a\":{}}}", "[".repeat(127) + "1" + &"]".repeat(127));
    assert_eq!(ok(&mixed_128, "return type(json.parse(subject))"), "table");

    let mixed_129 = format!("{{\"a\":{}}}", "[".repeat(128) + "1" + &"]".repeat(128));
    err(&mixed_129, "return json.parse(subject)");
}

// ---------------------------------------------------------------------------
// Serialization (json.to_string & json.number) edge cases
// ---------------------------------------------------------------------------

#[test]
fn to_string_negative_zero_and_special_numbers() {
    // -0.0 in Luau: does json.to_string preserve -0 or turn it into 0?
    // Checking whether -0.0 becomes "0" or "-0" (and json.number("-0"))
    let s = ok("", "return json.to_string({a = -0.0})");
    assert_eq!(s, r#"{"a":0}"#);
    assert_eq!(ok("", r#"return json.to_string(json.number("-0"))"#), "-0");

    // NaN / +inf / -inf must error
    err("", "return json.to_string(0/0)");
    err("", "return json.to_string(1/0)");
    err("", "return json.to_string(-1/0)");
    err("", "return json.to_string({a = {-1/0}})");
}

#[test]
fn to_string_rejects_bad_tables_and_invalid_utf8() {
    err("", "return json.to_string({[0] = 1})");
    err("", "return json.to_string({[-1] = 1})");
    err("", "return json.to_string({[1] = 1, [3] = 3})");
    err("", "return json.to_string({[1.5] = 1})");
    err("", "return json.to_string({[true] = 1})");
    err("", "return json.to_string(table.array({[1] = 1, [3] = 3}))");
    err(
        "",
        "local t = table.array() t.a = 1 return json.to_string(t)",
    );
    err("", "local t = {} t.self = t return json.to_string(t)");
    err("", "return json.to_string(function() end)");
    err("", "return json.to_string({a = string.char(0xff)})");
    err("", "return json.to_string({[string.char(0xff)] = 1})");
}

#[test]
fn to_string_escapes_control_chars_and_preserves_del() {
    let s = ok("", r#"return json.to_string("\0\b\f\n\r\t\"\\/\x1f\x7f")"#);
    let back = ok(&s, "return json.parse(subject)");
    assert_eq!(back, "\0\x08\x0c\n\r\t\"\\/\x1f\x7f");
}

#[test]
fn to_string_layout_edge_cases() {
    // indent = 0 is valid and implies pretty
    assert_eq!(
        ok("", "return json.to_string({a = {1}}, {indent = 0})"),
        "{\n\"a\": [\n1\n]\n}\n"
    );
    // indent = 16 is valid max
    assert!(
        ok("", "return json.to_string({a = 1}, {indent = 16})").contains("                \"a\"")
    );
    err("", "return json.to_string({}, {indent = 17})");
    err("", "return json.to_string({}, {indent = -1})");
    err("", "return json.to_string({}, {indent = 1.5})");
    // pretty = false explicitly with indent = 4: indent implies pretty or pretty=false overrides?
    let s = ok(
        "",
        "return json.to_string({a = 1}, {pretty = false, indent = 4})",
    );
    assert!(s.contains('\n'), "indent implies pretty: {s:?}");
    // trailing_newline = true on compact output
    assert_eq!(
        ok(
            "",
            "return json.to_string({a = 1}, {trailing_newline = true})"
        ),
        "{\"a\":1}\n"
    );
}

#[test]
fn json_number_edge_cases() {
    // 2^53 as Luau number
    assert_eq!(
        ok("", "return tostring(json.number(9007199254740992))"),
        "9007199254740992"
    );
    // Check kinds & comparisons per docs/src/modules/json.md
    assert_eq!(
        ok("", r#"return tostring(json.number("1.0"):is_float())"#),
        "true"
    );
    assert_eq!(
        ok("", r#"return tostring(json.number("1e2"):is_float())"#),
        "true"
    );
    assert_eq!(
        ok("", r#"return tostring(json.number("-0"):is_int())"#),
        "true"
    );
    assert_eq!(
        ok("", r#"return tostring(json.number("1.10") == 1.1)"#),
        "false"
    ); // userdata vs number
    assert_eq!(
        ok(
            "",
            r#"return tostring(json.number("1.10") == json.number(1.1))"#
        ),
        "true"
    );
    assert_eq!(
        ok(
            "",
            r#"return tostring(json.number("1.0") == json.number("1"))"#
        ),
        "false"
    );
    assert_eq!(
        ok(
            "",
            r#"return tostring(json.number("1e2") == json.number("100.0"))"#
        ),
        "true"
    );
    // -0 vs 0: doc says -0 is int; does -0 == 0?
    assert_eq!(
        ok(
            "",
            r#"return tostring(json.number("-0") == json.number("0"))"#
        ),
        "true"
    );
    // Invalid json.number inputs
    for bad in [
        r#"json.number("+1")"#,
        r#"json.number("01")"#,
        r#"json.number("-01")"#,
        r#"json.number(".5")"#,
        r#"json.number("1.")"#,
        r#"json.number(" 1")"#,
        r#"json.number("1 ")"#,
        r#"json.number("1e")"#,
        r#"json.number("1e+")"#,
        r#"json.number("NaN")"#,
        r#"json.number("")"#,
        r#"json.number(0/0)"#,
        r#"json.number(1/0)"#,
        r#"json.number(-1/0)"#,
        r#"json.number(true)"#,
    ] {
        err("", &format!("return {bad}"));
    }
    // Huge numbers kept verbatim
    assert_eq!(
        ok(
            "",
            r#"return json.to_string({a = json.number("1e999"), b = json.number("123456789012345678901")})"#
        ),
        r#"{"a":1e999,"b":123456789012345678901}"#
    );
    // 1e-999 (underflows f64 to 0.0!) - does json.number("1e-999") preserve "1e-999" or lose it to 0?
    assert_eq!(
        ok("", r#"return json.to_string(json.number("1e-999"))"#),
        "1e-999"
    );
}

// ---------------------------------------------------------------------------
// Editing (json.edit) edge cases
// ---------------------------------------------------------------------------

#[test]
fn edit_root_scalar_and_empty_containers() {
    assert_eq!(ok("42", "return json.edit(subject):parse({})"), "42");
    assert_eq!(
        ok(
            "42",
            "return json.edit(subject):set({}, {a = 1}):to_string()"
        ),
        "{\"a\":1}"
    );
    assert_eq!(
        ok(
            "42",
            "return json.edit(subject):set_raw({}, '[1, 2]'):to_string()"
        ),
        "[1, 2]"
    );
    err("42", "return json.edit(subject):remove({})");
    err("42", "return json.edit(subject):move({}, 1)");
    err("42", "return json.edit(subject):rename_key({}, 'x')");
    err("42", "return json.edit(subject):set({'a'}, 1)");
    err("42", "return json.edit(subject):items({})");
}

#[test]
fn bug_edit_insert_into_empty_container_places_inner_comment_after_new_item() {
    // The comment was inside the empty container (the only gap). Inserting an item
    // should keep it in the leading gap (before the new first item), not move it after.
    assert_eq!(
        ok(
            "{\n  // inside\n}",
            r#"return json.edit(subject):insert({}, "a", 1):to_string()"#
        ),
        "{\n  // inside\n  \"a\": 1\n}"
    );
    assert_eq!(
        ok(
            "[\n  // inside\n]",
            r#"return json.edit(subject):insert({}, 1, "x"):to_string()"#
        ),
        "[\n  // inside\n  \"x\"\n]"
    );
    // Compact one-line empty containers keep the inner comment before the new item
    assert_eq!(
        ok(
            "{/*c*/}",
            r#"local s = json.edit(subject):insert({}, "a", 1):to_string() return tostring(s:find("/*c*/", 1, true) < s:find('"a"', 1, true))"#
        ),
        "true"
    );
    assert_eq!(
        ok(
            "[/*c*/]",
            r#"local s = json.edit(subject):insert({}, 1, 1):to_string() return tostring(s:find("/*c*/", 1, true) < s:find("1", 1, true))"#
        ),
        "true"
    );
}

#[test]
fn edit_escaped_keys_and_lone_surrogates() {
    // Escaped key matches unescaped lookup
    assert_eq!(
        ok(
            r#"{"\u0061": 1}"#,
            r#"return json.edit(subject):parse({"a"})"#
        ),
        "1"
    );
    assert_eq!(
        ok(
            r#"{"\u0061": 1}"#,
            r#"return json.edit(subject):set({"a"}, 2):to_string()"#
        ),
        r#"{"\u0061": 2}"#
    );
    // Duplicate via escape must still be ambiguous
    err(
        r#"{"a": 1, "\u0061": 2}"#,
        r#"return json.edit(subject):set({"a"}, 3)"#,
    );
    err(
        r#"{"a": 1, "\u0061": 2}"#,
        r#"return json.edit(subject):rename_key({"a"}, "b")"#,
    );

    // Lone surrogate in JSON: edit must open and edit around it without crashing
    let c = ok(
        r#"{"bad":"\ud800","good":1}"#,
        r#"return json.edit(subject):set({"good"}, 2):to_string()"#,
    );
    assert_eq!(c, r#"{"bad":"\ud800","good":2}"#);
    // Reading the lone surrogate via get/parse: get succeeds, parse fails
    err(
        r#"{"bad":"\ud800"}"#,
        r#"return json.edit(subject):parse({"bad"})"#,
    );
    assert_eq!(
        ok(
            r#"{"bad":"\ud800"}"#,
            r#"return json.edit(subject):get_raw({"bad"})"#
        ),
        r#""\ud800""#
    );
    // Lone surrogate in key: items({}) / sibling edits
    let c = ok(
        r#"{"\ud800":1,"b":2}"#,
        r#"return json.edit(subject):set({"b"}, 3):to_string()"#,
    );
    assert_eq!(c, r#"{"\ud800":1,"b":3}"#);
}

#[test]
fn edit_get_big_numbers_and_spelled_numbers() {
    // 1e-999 underflows to 0.0; does c:get keep its spelling?
    assert_eq!(
        ok(
            r#"{"x": 1e-999}"#,
            r#"local c = json.edit(subject) return tostring(c:get({"x"}))"#
        ),
        "1e-999"
    );
    // Copying via c:set(q, c:get(p)) preserves exact digits
    assert_eq!(
        ok(
            r#"{"a": 123456789012345678901, "b": 1e999, "c": 1.10}"#,
            r#"local c = json.edit(subject)
               c:set({"d"}, c:get({"a"}))
                :set({"e"}, c:get({"b"}))
                :set({"f"}, c:get({"c"}))
               return c:to_string()"#
        ),
        r#"{"a": 123456789012345678901, "b": 1e999, "c": 1.10, "d": 123456789012345678901, "e": 1e999, "f": 1.10}"#
    );
}

#[test]
fn edit_set_and_insert_edge_cases() {
    // Array append at len + 1 via set; len + 2 must fail
    assert_eq!(
        ok(
            "[1, 2]",
            "return json.edit(subject):set({3}, 3):to_string()"
        ),
        "[1, 2, 3]"
    );
    err("[1, 2]", "return json.edit(subject):set({4}, 4)");

    // set with nil must error; null sentinel writes null
    err(
        r#"{"a": 1}"#,
        r#"return json.edit(subject):set({"a"}, nil)"#,
    );
    assert_eq!(
        ok(
            r#"{"a": 1}"#,
            r#"return json.edit(subject):set({"a"}, null):to_string()"#
        ),
        r#"{"a": null}"#
    );

    // set_raw must reject trailing commas (in default mode), multi-values, trailing comments, empty string
    for bad in ["[1,]", "1, 2", "1 // c", "", "}", "\"unclosed"] {
        err(
            r#"{"a": 1}"#,
            &format!(r#"return json.edit(subject):set_raw({{"a"}}, {bad:?})"#),
        );
    }

    // insert with json.any or float index or 0 index or negative index or out-of-range `at`
    err(
        r#"{"a": 1}"#,
        "return json.edit(subject):insert({}, json.any, 1)",
    );
    err("[1, 2]", "return json.edit(subject):insert({}, 1.5, 9)");
    err("[1, 2]", "return json.edit(subject):insert({}, 0, 9)");
    err("[1, 2]", "return json.edit(subject):insert({}, -1, 9)");
    err("[1, 2]", "return json.edit(subject):insert({}, 4, 9)");
    err(
        r#"{"a": 1}"#,
        r#"return json.edit(subject):insert({}, "b", 2, 0)"#,
    );
    err(
        r#"{"a": 1}"#,
        r#"return json.edit(subject):insert({}, "b", 2, 5)"#,
    );

    // insert using a json.string userdata as key
    assert_eq!(
        ok(
            r#"{"a": "b"}"#,
            r#"local c = json.edit(subject) return c:insert({}, c:get({"a"}), 2):to_string()"#
        ),
        r#"{"a": "b", "b": 2}"#
    );
}

#[test]
fn edit_remove_rename_move_sort_edge_cases() {
    // Removing last item collapses container cleanly
    assert_eq!(
        ok(
            "{\n  \"a\": 1\n}\n",
            r#"return json.edit(subject):remove({"a"}):to_string()"#
        ),
        "{}\n"
    );
    assert_eq!(
        ok(
            "[\n  1\n]\n",
            "return json.edit(subject):remove({1}):to_string()"
        ),
        "[]\n"
    );

    // Rename key to itself should be a no-op or error cleanly
    assert_eq!(
        ok(
            r#"{"a": 1}"#,
            r#"return json.edit(subject):rename_key({"a"}, "a"):to_string()"#
        ),
        r#"{"a": 1}"#
    );
    // Rename key onto existing key (including via escape) must fail
    err(
        r#"{"a": 1, "b": 2}"#,
        r#"return json.edit(subject):rename_key({"a"}, "b")"#,
    );
    err(
        r#"{"a": 1, "\u0062": 2}"#,
        r#"return json.edit(subject):rename_key({"a"}, "b")"#,
    );

    // Move edge cases
    assert_eq!(
        ok(
            r#"{"a": 1, "b": 2, "c": 3}"#,
            r#"return json.edit(subject):move({"a"}, 3):to_string()"#
        ),
        r#"{"b": 2, "c": 3, "a": 1}"#
    );
    assert_eq!(
        ok(
            r#"{"a": 1, "b": 2, "c": 3}"#,
            r#"return json.edit(subject):move({"c"}, 1):to_string()"#
        ),
        r#"{"c": 3, "a": 1, "b": 2}"#
    );
    // Move object member by position
    assert_eq!(
        ok(
            r#"{"a": 1, "b": 2}"#,
            r#"return json.edit(subject):move({1}, 2):to_string()"#
        ),
        r#"{"b": 2, "a": 1}"#
    );
    err(r#"{"a": 1}"#, r#"return json.edit(subject):move({"a"}, 2)"#);
    err(r#"{"a": 1}"#, r#"return json.edit(subject):move({"a"}, 0)"#);

    // Sort on array must error
    err("[3, 1, 2]", "return json.edit(subject):sort({})");
    // Sort on empty object
    assert_eq!(
        ok("{}", "return json.edit(subject):sort({}):to_string()"),
        "{}"
    );
    // Sort comparator returning non-bool must fail and leave text untouched
    err(
        r#"{"b": 1, "a": 2}"#,
        r#"return json.edit(subject):sort({}, function() return 1 end)"#,
    );
    // Sort comparator re-entering cursor must fail
    err(
        r#"{"b": 1, "a": 2}"#,
        r#"local c = json.edit(subject) return c:sort({}, function(a, b) local _ = c:has({"a"}) return a < b end)"#,
    );
    // Sort with bad comparator rollback leaves text intact
    assert_eq!(
        ok(
            r#"{"b": 1, "a": 2}"#,
            r#"local c = json.edit(subject) pcall(function() c:sort({}, function() error("boom") end) end) return c:to_string()"#
        ),
        r#"{"b": 1, "a": 2}"#
    );
}

#[test]
fn edit_comments_and_trivia_edge_cases() {
    // Comments disabled by default for trivia lines with comments
    err(
        "{\n  \"a\": 1\n}",
        r#"return json.edit(subject):set_trivia_before({"a"}, {"  // nope"})"#,
    );
    err(
        "{\n  \"a\": 1\n}",
        r#"return json.edit(subject):set_trivia_before({"a"}, {"  /* nope */"})"#,
    );
    // Multi-line block comment in trivia when comments = false: line 2 has no /* prefix
    err(
        "{\n  \"a\": 1\n}",
        r#"return json.edit(subject):set_trivia_before({"a"}, {"  /* start", "  end */"})"#,
    );

    // Block comment replacement with */ inside text must be refused
    err(
        "{\n  /* old */\n  \"a\": 1\n}",
        r#"return json.edit(subject, {comments = true}):set_comment({"a"}, "bad */ text")"#,
    );
    // Trailing comment cannot contain newline
    err(
        "{\n  \"a\": 1\n}",
        r#"return json.edit(subject, {comments = true}):set_trailing_comment({"a"}, "a\nb")"#,
    );
    // key_comment on inline object has no line end -> error
    err(
        r#"{"a": 1}"#,
        r#"return json.edit(subject, {comments = true}):set_key_comment({"a"}, "hi")"#,
    );
    // key_comment on opener with line end works
    assert_eq!(
        ok(
            "{\n  \"a\": {\n    \"x\": 1\n  }\n}",
            r#"return json.edit(subject, {comments = true}):set_key_comment({"a"}, "hi"):to_string()"#
        ),
        "{\n  \"a\": { // hi\n    \"x\": 1\n  }\n}"
    );
    // trivia_comma: cannot end with // that swallows comma; cannot set on last item
    err(
        "[1,\n 2]",
        r#"return json.edit(subject, {comments = true}):set_trivia_comma({1}, {" // swallows"})"#,
    );
    err(
        "[1, 2]",
        r#"return json.edit(subject, {comments = true}):set_trivia_comma({2}, {" "})"#,
    );
    // trivia_before / set_trivia_before round-trip is byte-identical
    let doc = "// head\n{\n  // lead\n  \"a\": 1 /* c */ ,\n\n  \"b\": 2\n  // foot\n}\n";
    assert_eq!(
        ok(
            doc,
            r#"local c = json.edit(subject, {comments = true})
               c:set_trivia_before({}, c:trivia_before({}))
                :set_trivia_before({"a"}, c:trivia_before({"a"}))
                :set_trivia_comma({"a"}, c:trivia_comma({"a"}))
                :set_trivia_after({"a"}, c:trivia_after({"a"}))
                :set_trivia_after({"b"}, c:trivia_after({"b"}))
               return c:to_string()"#
        ),
        doc
    );
}

#[test]
fn edit_views_select_and_path_edge_cases() {
    // View invalidated by remove
    err(
        r#"{"a": 1, "b": 2}"#,
        r#"local c = json.edit(subject) local v = c:at({"a"}) c:remove({"a"}) return v:parse()"#,
    );
    // View rebased by rename_key
    assert_eq!(
        ok(
            r#"{"a": 1}"#,
            r#"local c = json.edit(subject) local v = c:at({"a"}) v:rename_key({}, "z"):set({}, 9) return v:path()[1] .. ":" .. c:to_string()"#
        ),
        r#"z:{"z": 9}"#
    );
    // View to_string raises
    err(
        r#"{"a": 1}"#,
        r#"return json.edit(subject):at({"a"}):to_string()"#,
    );
    // Select filters: scalar matches neither where_not nor has_not
    assert_eq!(
        ok(
            r#"{"xs": [1, {"name": "a"}, {"name": "b"}, {"other": 1}]}"#,
            r#"local c = json.edit(subject)
               local r1 = c:select({"xs", {where_not = {name = "a"}}})
               local r2 = c:select({"xs", {has_not = {"name"}}})
               return #r1 .. ":" .. #r2"#
        ),
        "2:1"
    );
    // Select where compares int and float, and tables regardless of key order
    assert_eq!(
        ok(
            r#"{"xs": [{"n": 1, "m": {"x": 1, "y": 2}}]}"#,
            r#"local c = json.edit(subject)
               return #c:select({"xs", {where = {n = 1.0, m = {y = 2, x = 1}}}}) "#
        ),
        "1"
    );
    // 2^53 as integer path element
    assert_eq!(
        ok(
            "[1, 2]",
            "return json.edit(subject):has({9007199254740992})"
        ),
        "false"
    );
}

// ---------------------------------------------------------------------------
// Cardinality transitions: 0 <-> 1 <-> 2 for lists and maps
// ---------------------------------------------------------------------------

#[test]
fn edit_cardinality_list_and_map_transitions() {
    // List: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "[]",
            "return json.edit(subject):insert({}, nil, 1):to_string()"
        ),
        "[1]"
    );
    assert_eq!(
        ok("[]", "return json.edit(subject):set({1}, 1):to_string()"),
        "[1]"
    );
    assert_eq!(
        ok(
            "[]",
            "local c = json.edit(subject) c:insert({}, nil, 1) c:insert({}, nil, 2) return c:to_string()"
        ),
        "[1, 2]"
    );
    assert_eq!(
        ok(
            "[]",
            "local c = json.edit(subject) c:insert({}, nil, 1) c:insert({}, nil, 2) c:remove({1}) return c:to_string()"
        ),
        "[2]"
    );
    assert_eq!(
        ok(
            "[]",
            "local c = json.edit(subject) c:insert({}, nil, 1) c:remove({1}) return c:to_string()"
        ),
        "[]"
    );
    // Compact / spaced / multiline single-item lists to two and zero
    assert_eq!(
        ok(
            "[1]",
            "return json.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[1, 2]"
    );
    assert_eq!(
        ok("[1]", "return json.edit(subject):remove({1}):to_string()"),
        "[]"
    );
    assert_eq!(
        ok(
            "[ 1 ]",
            "return json.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[ 1, 2 ]"
    );
    assert_eq!(
        ok("[ 1 ]", "return json.edit(subject):remove({1}):to_string()"),
        "[]"
    );
    assert_eq!(
        ok(
            "[\n  1\n]",
            "return json.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[\n  1,\n  2\n]"
    );
    assert_eq!(
        ok(
            "[\n  1\n]",
            "return json.edit(subject):remove({1}):to_string()"
        ),
        "[]"
    );
    // Trailing-comma style stays on insert and drops when empty
    assert_eq!(
        ok(
            "[1,]",
            "return json.edit(subject, {trailing_commas=true}):insert({}, nil, 2):to_string()"
        ),
        "[1, 2,]"
    );
    assert_eq!(
        ok(
            "[1,]",
            "return json.edit(subject, {trailing_commas=true}):remove({1}):to_string()"
        ),
        "[]"
    );

    // Map: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "{}",
            "return json.edit(subject):insert({}, 'a', 1):to_string()"
        ),
        "{\"a\": 1}"
    );
    assert_eq!(
        ok("{}", "return json.edit(subject):set({'a'}, 1):to_string()"),
        "{\"a\": 1}"
    );
    assert_eq!(
        ok(
            "{}",
            "local c = json.edit(subject) c:insert({}, 'a', 1) c:insert({}, 'b', 2) return c:to_string()"
        ),
        "{\"a\": 1, \"b\": 2}"
    );
    assert_eq!(
        ok(
            "{}",
            "local c = json.edit(subject) c:insert({}, 'a', 1) c:remove({'a'}) return c:to_string()"
        ),
        "{}"
    );
    // Compact / spaced / multiline single-item maps to two and zero
    assert_eq!(
        ok(
            "{\"a\":1}",
            "return json.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "{\"a\":1,\"b\":2}"
    );
    assert_eq!(
        ok(
            "{\"a\":1}",
            "return json.edit(subject):remove({'a'}):to_string()"
        ),
        "{}"
    );
    assert_eq!(
        ok(
            "{\"a\": 1}",
            "return json.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "{\"a\": 1, \"b\": 2}"
    );
    assert_eq!(
        ok(
            "{\"a\": 1}",
            "return json.edit(subject):remove({'a'}):to_string()"
        ),
        "{}"
    );
    assert_eq!(
        ok(
            "{\n  \"a\": 1\n}",
            "return json.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "{\n  \"a\": 1,\n  \"b\": 2\n}"
    );
    assert_eq!(
        ok(
            "{\n  \"a\": 1\n}",
            "return json.edit(subject):remove({'a'}):to_string()"
        ),
        "{}"
    );
    assert_eq!(
        ok(
            "{\"a\":1,}",
            "return json.edit(subject, {trailing_commas=true}):insert({}, 'b', 2):to_string()"
        ),
        "{\"a\":1,\"b\":2,}"
    );
    assert_eq!(
        ok(
            "{\"a\":1,}",
            "return json.edit(subject, {trailing_commas=true}):remove({'a'}):to_string()"
        ),
        "{}"
    );
}

#[test]
fn bug_edit_append_moves_trailing_comment_from_sole_item() {
    // Going from a single-item compact flow container to two items must keep
    // the first item's trailing comment attached to that item, not move it.
    assert_eq!(
        ok(
            "[1 // c\n]",
            "local c = json.edit(subject, {comments=true}) c:insert({}, nil, 2) return tostring(c:trailing_comment({1})) .. '|' .. tostring(c:trailing_comment({2}))"
        ),
        "c|nil"
    );
    assert_eq!(
        ok(
            "{\"a\":1 // c\n}",
            "local c = json.edit(subject, {comments=true}) c:insert({}, 'b', 2) return tostring(c:trailing_comment({'a'})) .. '|' .. tostring(c:trailing_comment({'b'}))"
        ),
        "c|nil"
    );
}
