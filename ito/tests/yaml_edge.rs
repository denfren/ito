use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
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
        Ok(v) => {
            panic!("expected error, got ok: {v:?}\nsubject: {subject:?}\nscript: {script}")
        }
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// YAML 1.2.2 Core schema & parsing edge cases (default strict options)
// ---------------------------------------------------------------------------

#[test]
fn parse_yaml12_core_schema_scalars() {
    // YAML 1.1 booleans and sexagesimals remain strings in YAML 1.2 Core schema
    for s in [
        "yes", "no", "on", "off", "y", "n", "Yes", "NO", "On", "OFF", "tRuE", "FaLsE", "1_000",
        "0x1_0", "1:30", "12:34:56", "0755", "-0755", "0b1010", "-0x10", "+0o10", "nil", "None",
        "nUlL", ".", "-.",
    ] {
        assert_eq!(
            ok(
                s,
                "local v = yaml.parse(subject) return type(v) .. ':' .. tostring(v)"
            ),
            format!("string:{s}"),
            "scalar {s:?}"
        );
    }
    // Core schema booleans
    for (s, want) in [
        ("true", true),
        ("True", true),
        ("TRUE", true),
        ("false", false),
        ("False", false),
        ("FALSE", false),
    ] {
        assert_eq!(
            ok(
                s,
                "local v = yaml.parse(subject) return type(v) .. ':' .. tostring(v)"
            ),
            format!("boolean:{want}")
        );
    }
    assert_eq!(ok("0o755", "return yaml.parse(subject)"), "493");
    assert_eq!(ok("0x1F", "return yaml.parse(subject)"), "31");

    // Nulls
    for s in ["", "---", "~", "null", "Null", "NULL"] {
        assert_eq!(
            ok(s, "return tostring(yaml.parse(subject) == null)"),
            "true",
            "{s:?}"
        );
    }

    // Core schema floats
    assert_eq!(
        ok(".inf", "return yaml.parse(subject) == math.huge"),
        "true"
    );
    assert_eq!(
        ok("+.Inf", "return yaml.parse(subject) == math.huge"),
        "true"
    );
    assert_eq!(
        ok("-.INF", "return yaml.parse(subject) == -math.huge"),
        "true"
    );
    assert_eq!(
        ok(".nan", "local x = yaml.parse(subject) return x ~= x"),
        "true"
    );
    assert_eq!(
        ok(".NaN", "local x = yaml.parse(subject) return x ~= x"),
        "true"
    );
    assert_eq!(ok("1.e+3", "return yaml.parse(subject)"), "1000");
    assert_eq!(ok(".5", "return yaml.parse(subject)"), "0.5");
    assert_eq!(ok("-.5", "return yaml.parse(subject)"), "-0.5");
    assert_eq!(ok("1.", "return yaml.parse(subject)"), "1");
}

#[test]
fn parse_core_schema_tags_vs_non_core_tags() {
    assert_eq!(
        ok(
            "!!str 123",
            "return type(yaml.parse(subject)) .. ':' .. yaml.parse(subject)"
        ),
        "string:123"
    );
    assert_eq!(
        ok(
            "!!str",
            "return type(yaml.parse(subject)) .. ':' .. yaml.parse(subject)"
        ),
        "string:"
    );
    assert_eq!(ok("!!int '42'", "return yaml.parse(subject)"), "42");
    assert_eq!(ok("!!float 1", "return yaml.parse(subject)"), "1");
    assert_eq!(ok("!!bool 'true'", "return yaml.parse(subject)"), "true");
    assert_eq!(
        ok("!!null ''", "return tostring(yaml.parse(subject) == null)"),
        "true"
    );

    err("!!int abc", "return yaml.parse(subject)");
    err("!!bool yes", "return yaml.parse(subject)");
    err("!!null foo", "return yaml.parse(subject)");
    err("!!float nope", "return yaml.parse(subject)");

    err("!Ref x", "return yaml.parse(subject)");
    err("!<tag:example.com,2000:x> y", "return yaml.parse(subject)");
    err("!!set\n? a\n? b", "return yaml.parse(subject)");
    err("!!omap\n- a: 1", "return yaml.parse(subject)");
}

#[test]
fn bug_parse_default_accepts_binary_tag_when_tags_error() {
    // docs/src/modules/yaml.md: `tags` default is "error":
    // "a tag outside the Core schema (`!Ref`, `!!binary`) ... raises"
    err("a: !!binary aGk=\n", "return yaml.parse(subject)");
}

#[test]
fn bug_parse_default_accepts_binary_tag_key_when_tags_error() {
    err("!!binary aGk=: 1\n", "return yaml.parse(subject)");
}

#[test]
fn parse_big_numbers_in_values_error_by_default() {
    assert_eq!(
        ok("9007199254740992", "return tostring(yaml.parse(subject))"),
        "9007199254740992"
    );
    assert_eq!(
        ok("-9007199254740992", "return tostring(yaml.parse(subject))"),
        "-9007199254740992"
    );
    err("9007199254740993", "return yaml.parse(subject)");
    err("-9007199254740993", "return yaml.parse(subject)");
    err("18446744073709551616", "return yaml.parse(subject)");
    err("1e999", "return yaml.parse(subject)");
}

#[test]
fn bug_parse_big_int_key_bypasses_big_numbers_error() {
    // Default big_numbers = "error": should a >2^53 integer key raise instead of silently stringifying?
    err("9007199254740993: 1", "return yaml.parse(subject)");
    err("99999999999999999999: 1", "return yaml.parse(subject)");
}

#[test]
fn bug_parse_big_float_key_bypasses_big_numbers_error() {
    err("1e999: 1", "return yaml.parse(subject)");
}

#[test]
fn parse_key_collisions_after_stringification() {
    err("1: a\n'1': b", "return yaml.parse(subject)");
    err("0x10: a\n16: b", "return yaml.parse(subject)");
    err("1.0: a\n'1.0': b", "return yaml.parse(subject)");
    err("true: a\n'true': b", "return yaml.parse(subject)");
    err("~: a\n'null': b", "return yaml.parse(subject)");
    err(
        "99999999999999999999: a\n'99999999999999999999': b",
        "return yaml.parse(subject)",
    );
    err("[1, 2]: a", "return yaml.parse(subject)");
    err("{a: 1}: b", "return yaml.parse(subject)");
}

#[test]
fn parse_merge_keys_rejected_by_default_but_quoted_literal_allowed() {
    err("a: &x {k: 1}\nb:\n  <<: *x", "return yaml.parse(subject)");
    err("a: &x {k: 1}\nb:\n  <<: [*x]", "return yaml.parse(subject)");
    assert_eq!(
        ok(
            "a: &x {k: 1}\nb:\n  '<<': *x",
            "return yaml.parse(subject).b['<<'].k"
        ),
        "1"
    );
}

#[test]
fn parse_alias_as_mapping_key_with_space() {
    // In YAML 1.2, ':' is a valid anchor char, so '*name : 42' is alias key
    assert_eq!(
        ok("k: &name foo\n*name : 42", "return yaml.parse(subject).foo"),
        "42"
    );
    err("&k a: 1\n*k : 2", "return yaml.parse(subject)");
}

#[test]
fn parse_alias_errors_and_directives() {
    err("a: *x\nb: &x 1", "return yaml.parse(subject)");
    err("a: *missing", "return yaml.parse(subject)");
    err("a: &a [*a]", "return yaml.parse(subject)");
    err(
        "a: &x 1\n---\nb: *x",
        "return yaml.parse(subject, {documents = true})",
    );
    assert_eq!(
        ok(
            "a: &x\nb: *x",
            "return tostring(yaml.parse(subject).b == null)"
        ),
        "true"
    );
    assert_eq!(
        ok("a: &x 1\nb: &x 2\nc: *x", "return yaml.parse(subject).c"),
        "2"
    );
    let bomb = "a: &a [x, x, x, x, x, x, x, x, x, x]\n\
                b: &b [*a, *a, *a, *a, *a, *a, *a, *a, *a, *a]\n\
                c: &c [*b, *b, *b, *b, *b, *b, *b, *b, *b, *b]\n\
                d: &d [*c, *c, *c, *c, *c, *c, *c, *c, *c, *c]\n\
                e: &e [*d, *d, *d, *d, *d, *d, *d, *d, *d, *d]\n\
                f: &f [*e, *e, *e, *e, *e, *e, *e, *e, *e, *e]\n\
                g: *f\n";
    err(bomb, "return yaml.parse(subject)");

    assert_eq!(
        ok("%YAML 1.2\n---\na: 1", "return yaml.parse(subject).a"),
        "1"
    );
    assert_eq!(
        ok("%YAML 1.1\n---\nyes", "return type(yaml.parse(subject))"),
        "string"
    );
    err(
        "%YAML 1.2\n%YAML 1.2\n---\na: 1",
        "return yaml.parse(subject)",
    );
    err("%YAML 2.0\n---\na: 1", "return yaml.parse(subject)");
    err("%YAML 1.2\n", "return yaml.parse(subject)");
}

#[test]
fn parse_documents_tabs_and_block_scalars() {
    err("a: 1\n---\nb: 2", "return yaml.parse(subject)");
    err("a: 1\n...\nb: 2", "return yaml.parse(subject)");

    err("a:\n\t- 1", "return yaml.parse(subject)");
    err("a:\n\tb: 1", "return yaml.parse(subject)");
    err("a:\n  [\n\t1\n  ]", "return yaml.parse(subject)");
    assert_eq!(ok("a:\t1\t# c", "return yaml.parse(subject).a"), "1");

    assert_eq!(
        ok("a: |2\n  hello\n", "return yaml.parse(subject).a"),
        "hello\n"
    );
    assert_eq!(
        ok("a: |-2\n  hello\n", "return yaml.parse(subject).a"),
        "hello"
    );
    assert_eq!(
        ok("a: |+2\n  hello\n\n", "return yaml.parse(subject).a"),
        "hello\n\n"
    );
    err("a: |0\n  x\n", "return yaml.parse(subject)");
    err("a: |10\n  x\n", "return yaml.parse(subject)");
    err("a: |\n    \n  x\n", "return yaml.parse(subject)");
    err("a: |#bad\n  x\n", "return yaml.parse(subject)");

    assert_eq!(ok(r#"{"a":1}"#, "return yaml.parse(subject).a"), "1");
    assert_eq!(
        ok(
            "{a:1}",
            "local t = yaml.parse(subject) return tostring(t['a:1'] == null)"
        ),
        "true"
    );

    assert_eq!(
        ok(
            r#""\0\a\b\t\n\v\f\r\e\ \"\/\\\N\_\L\P\x41\u0042\U0001F600""#,
            "return yaml.parse(subject)"
        ),
        "\0\x07\x08\t\n\x0b\x0c\r\x1b \"/\\\u{0085}\u{00A0}\u{2028}\u{2029}AB😀"
    );
    for bad in [
        r#""\q""#,
        r#""\x4""#,
        r#""\u123""#,
        r#""\uD800""#,
        r#""\U00110000""#,
    ] {
        err(bad, "return yaml.parse(subject)");
    }
    assert_eq!(ok("'it''s'", "return yaml.parse(subject)"), "it's");
    assert_eq!(ok("'a\n\nb'", "return yaml.parse(subject)"), "a\nb");
}

#[test]
fn typed_int_accepts_2_to_53_and_1e15() {
    assert_eq!(
        ok("", "return yaml.to_string({a = yaml.int(1e15)})"),
        "a: 1000000000000000\n"
    );
    assert_eq!(
        ok(
            "",
            "return yaml.to_string({a = yaml.int(9007199254740992)})"
        ),
        "a: 9007199254740992\n"
    );
}

#[test]
fn to_string_typed_values_and_style_hints() {
    assert_eq!(
        ok(
            "",
            r#"return yaml.to_string(yaml.int("123456789012345678901"))"#
        ),
        "123456789012345678901\n"
    );
    assert_eq!(
        ok(
            "",
            r#"return yaml.to_string(yaml.tagged("!Ref", yaml.int("123456789012345678901")))"#
        ),
        "!Ref 123456789012345678901\n"
    );
    let out = ok(
        "",
        r#"return yaml.to_string({
            m = yaml.map{
                {yaml.int(200), yaml.string("ok"):single()},
                {yaml.int(100), yaml.string("init"):double()},
            }
        })"#,
    );
    assert!(
        out.contains("200: 'ok'") && out.contains("100: \"init\""),
        "got:\n{out}"
    );

    assert_eq!(
        ok(
            "",
            r#"return yaml.to_string({a = yaml.string("hello\nworld\n"):literal()})"#
        ),
        "a: |\n  hello\n  world\n"
    );
    assert_eq!(
        ok(
            "",
            r#"return yaml.to_string({a = yaml.string("hello"):literal()})"#
        ),
        "a: |-\n  hello\n"
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.string(" lead"):literal()})"#,
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.string("\n"):literal()})"#,
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.string("a\x01b"):literal()})"#,
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.string("1"):plain()})"#,
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.string("true"):plain()})"#,
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.seq{yaml.string("x"):literal()}:flow()})"#,
    );
    err(
        "",
        r#"return yaml.to_string({a = yaml.seq{yaml.seq{1}:block()}:flow()})"#,
    );
    err("", r#"return yaml.to_string(yaml.tagged("!!str", "x"))"#);
    err(
        "",
        r#"return yaml.to_string(yaml.tagged("!a", yaml.tagged("!b", 1)))"#,
    );

    let hazards = r##"{"", "true", "True", "TRUE", "false", "null", "Null", "~", "1", "1.0", "0x10", "0o10", ".inf", "-.inf", ".nan", "---", "...", "- a", "a: b", "#c", "*a", "&a", "!a", "[1]", "{a}", "yes", "0755", "1:30"}"##;
    let res = ok(
        "",
        &format!(
            r#"local xs = {hazards}
               local s = yaml.to_string(xs)
               local back = yaml.parse(s)
               assert(#back == #xs)
               for i = 1, #xs do
                   assert(type(back[i]) == "string" and back[i] == xs[i], "mismatch at " .. i .. ": " .. tostring(back[i]))
               end
               return "ok""#
        ),
    );
    assert_eq!(res, "ok");
}

#[test]
fn edit_empty_and_comment_only_documents() {
    assert_eq!(ok("", "return yaml.edit(subject):has({})"), "false");
    assert_eq!(ok("", "return #yaml.edit(subject):items({})"), "0");
    err("", "return yaml.edit(subject):get({})");
    err("# only comment\n", "return yaml.edit(subject):get({})");
    err("---\n", "return yaml.edit(subject):get({})");
    assert_eq!(
        ok(
            "",
            "return yaml.edit(subject):push_document({a = 1}):to_string()"
        ),
        "a: 1\n"
    );
}

#[test]
fn edit_implicit_null_set_and_typed_keys() {
    assert_eq!(
        ok(
            "a:\nb: 1\n",
            r#"return yaml.edit(subject):set({"a"}, 2):to_string()"#
        ),
        "a: 2\nb: 1\n"
    );
    assert_eq!(
        ok(
            "a:\nb: 1\n",
            r#"return yaml.edit(subject):set({"a"}, {x = 1}):to_string()"#
        ),
        "a:\n  x: 1\nb: 1\n"
    );
    err("200: ok\n", r#"return yaml.edit(subject):parse({"200"})"#);
    err(
        "200: ok\n",
        r#"return yaml.edit(subject):set({"200"}, "no")"#,
    );
    assert_eq!(
        ok(
            "200: ok\n",
            r#"return yaml.edit(subject):parse({yaml.int(200)})"#
        ),
        "ok"
    );
    assert_eq!(
        ok(
            "200: ok\n",
            r#"return yaml.edit(subject):set({yaml.int(200)}, "yes"):to_string()"#
        ),
        "200: 'yes'\n"
    );
    assert_eq!(
        ok("[1, 2]: val\n", r#"return yaml.edit(subject):parse({1})"#),
        "val"
    );
}

#[test]
fn bug_edit_set_style_on_implicit_null_gives_nonsense_error() {
    // Error is currently: `yaml.edit: a: expected a scalar, found a scalar`
    // and cannot turn an implicit null `a:` into `a: ""` or `a: ''`
    assert_eq!(
        ok(
            "a:\n",
            r#"return yaml.edit(subject):set_style({"a"}, "double"):to_string()"#
        ),
        "a: \"\"\n"
    );
}

#[test]
fn edit_aliases_and_merge_keys() {
    let doc = "a: &x\n  k: 1\nb: *x\nc:\n  <<: *x\n";
    err(doc, r#"return yaml.edit(subject):get({"b", "k"})"#);
    err(doc, r#"return yaml.edit(subject):set({"b", "k"}, 2)"#);
    assert_eq!(ok(doc, r#"return yaml.edit(subject):parse({"b"}).k"#), "1");
    assert_eq!(
        ok(doc, r#"return yaml.edit(subject):has({"b", "k"})"#),
        "false"
    );
    err(doc, r#"return yaml.edit(subject):at({"c", "k"})"#);
    assert_eq!(
        ok(doc, r#"return yaml.edit(subject):has({"c", "k"})"#),
        "false"
    );
    err(doc, r#"return yaml.edit(subject):set_anchor({"b"}, "y")"#);
    err(
        doc,
        r#"return yaml.edit(subject):set_style({"b"}, "plain")"#,
    );
}

#[test]
fn edit_styles_and_trivia() {
    assert_eq!(
        ok(
            "a: \"hello\\nworld\\n\"\n",
            r#"return yaml.edit(subject):set_style({"a"}, "literal"):to_string()"#
        ),
        "a: |\n  hello\n  world\n"
    );
    err(
        "a: '42'\n",
        r#"return yaml.edit(subject):set_style({"a"}, "plain")"#,
    );
    err(
        "a: 'true'\n",
        r#"return yaml.edit(subject):set_style({"a"}, "plain")"#,
    );
    assert_eq!(
        ok(
            "- 3\n- 1\n- 2\n",
            "return yaml.edit(subject):sort({}):to_string()"
        ),
        "- 1\n- 2\n- 3\n"
    );
    err(
        "a: |+\n  hi\n\nb: 1\n",
        r#"return yaml.edit(subject):set_trivia_after({"a"}, {""})"#,
    );
    let out = ok(
        "a: yes # keep\nb: 0755\nc: 1:30\n",
        r#"local c = yaml.edit(subject)
           c:fix("quote_yaml11_hazards")
           return c:to_string()"#,
    );
    assert!(out.contains("# keep"), "{out}");
    assert_eq!(
        ok(
            &out,
            "local t = yaml.parse(subject) return t.a .. '|' .. t.b .. '|' .. t.c"
        ),
        "yes|0755|1:30"
    );
}

#[test]
fn bug_edit_sort_comparator_accepts_non_bool_as_truthy() {
    // json.edit rejects non-boolean return values ("the comparator must return a boolean, got number");
    // yaml.edit uses mlua FromLua<bool> so `return 1` silently acts as `true`!
    let e = err(
        "b: 1\na: 2\n",
        "return yaml.edit(subject):sort({}, function() return 1 end)",
    );
    assert!(e.contains("boolean"), "{e}");
}

#[test]
fn bug_edit_move_to_cannot_address_another_document() {
    // docs/src/modules/yaml.md: `move_to(path, new_parent, at?)`:
    // "Move an entry or item into another collection of the same kind (any document)"
    // Yet `{document = 2}` is rejected by select::parse in move_to!
    assert_eq!(
        ok(
            "a: 1\n---\nb: 2\n",
            r#"return yaml.edit(subject):move_to({"a"}, {{document = 2}}):to_string()"#
        ),
        "---\nb: 2\na: 1\n"
    );
}

// ---------------------------------------------------------------------------
// Cardinality transitions: 0 <-> 1 <-> 2 for lists and maps
// ---------------------------------------------------------------------------

#[test]
fn edit_cardinality_list_and_map_transitions() {
    // Flow list: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "[]\n",
            "return yaml.edit(subject):insert({}, nil, 1):to_string()"
        ),
        "[1]\n"
    );
    assert_eq!(
        ok("[]\n", "return yaml.edit(subject):set({1}, 1):to_string()"),
        "[1]\n"
    );
    assert_eq!(
        ok(
            "[]\n",
            "local c = yaml.edit(subject) c:insert({}, nil, 1) c:insert({}, nil, 2) return c:to_string()"
        ),
        "[1, 2]\n"
    );
    assert_eq!(
        ok(
            "[]\n",
            "local c = yaml.edit(subject) c:insert({}, nil, 1) c:insert({}, nil, 2) c:remove({1}) return c:to_string()"
        ),
        "[2]\n"
    );
    assert_eq!(
        ok(
            "[1]\n",
            "return yaml.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[1, 2]\n"
    );
    assert_eq!(
        ok("[1]\n", "return yaml.edit(subject):remove({1}):to_string()"),
        "[]\n"
    );
    assert_eq!(
        ok(
            "[ 1 ]\n",
            "return yaml.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[ 1, 2 ]\n"
    );
    assert_eq!(
        ok(
            "[ 1 ]\n",
            "return yaml.edit(subject):remove({1}):to_string()"
        ),
        "[]\n"
    );
    assert_eq!(
        ok(
            "[\n  1\n]\n",
            "return yaml.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[\n  1,\n  2\n]\n"
    );
    assert_eq!(
        ok(
            "[\n  1\n]\n",
            "return yaml.edit(subject):remove({1}):to_string()"
        ),
        "[]\n"
    );
    assert_eq!(
        ok(
            "[1,]\n",
            "return yaml.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "[1,2,]\n"
    );
    assert_eq!(
        ok(
            "[1,]\n",
            "return yaml.edit(subject):remove({1}):to_string()"
        ),
        "[]\n"
    );

    // Flow map: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "{}\n",
            "return yaml.edit(subject):insert({}, 'a', 1):to_string()"
        ),
        "{a: 1}\n"
    );
    assert_eq!(
        ok(
            "{}\n",
            "return yaml.edit(subject):set({'a'}, 1):to_string()"
        ),
        "{a: 1}\n"
    );
    assert_eq!(
        ok(
            "{}\n",
            "local c = yaml.edit(subject) c:insert({}, 'a', 1) c:insert({}, 'b', 2) return c:to_string()"
        ),
        "{a: 1, b: 2}\n"
    );
    assert_eq!(
        ok(
            "{}\n",
            "local c = yaml.edit(subject) c:insert({}, 'a', 1) c:insert({}, 'b', 2) c:remove({'a'}) return c:to_string()"
        ),
        "{b: 2}\n"
    );
    assert_eq!(
        ok(
            "{a: 1}\n",
            "return yaml.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "{a: 1, b: 2}\n"
    );
    assert_eq!(
        ok(
            "{a: 1}\n",
            "return yaml.edit(subject):remove({'a'}):to_string()"
        ),
        "{}\n"
    );
    assert_eq!(
        ok(
            "{\n  a: 1\n}\n",
            "return yaml.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "{\n  a: 1,\n  b: 2\n}\n"
    );
    assert_eq!(
        ok(
            "{\n  a: 1\n}\n",
            "return yaml.edit(subject):remove({'a'}):to_string()"
        ),
        "{}\n"
    );
    assert_eq!(
        ok(
            "{a: 1,}\n",
            "return yaml.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "{a: 1,b: 2,}\n"
    );
    assert_eq!(
        ok(
            "{a: 1,}\n",
            "return yaml.edit(subject):remove({'a'}):to_string()"
        ),
        "{}\n"
    );

    // Block list: single -> two and single -> zero
    assert_eq!(
        ok(
            "- 1\n",
            "return yaml.edit(subject):insert({}, nil, 2):to_string()"
        ),
        "- 1\n- 2\n"
    );
    assert_eq!(
        ok(
            "- 1\n",
            "local c = yaml.edit(subject) c:insert({}, nil, 2) c:remove({1}) return c:to_string()"
        ),
        "- 2\n"
    );
    assert_eq!(
        ok("- 1\n", "return yaml.edit(subject):remove({1}):to_string()"),
        "[]\n"
    );
    assert_eq!(
        ok(
            "a:\n  - 1\n",
            "return yaml.edit(subject):insert({'a'}, nil, 2):to_string()"
        ),
        "a:\n  - 1\n  - 2\n"
    );
    assert_eq!(
        ok(
            "a:\n  - 1\n",
            "return yaml.edit(subject):remove({'a', 1}):to_string()"
        ),
        "a: []\n"
    );

    // Block map: single -> two and single -> zero
    assert_eq!(
        ok(
            "a: 1\n",
            "return yaml.edit(subject):insert({}, 'b', 2):to_string()"
        ),
        "a: 1\nb: 2\n"
    );
    assert_eq!(
        ok(
            "a: 1\n",
            "local c = yaml.edit(subject) c:insert({}, 'b', 2) c:remove({'a'}) return c:to_string()"
        ),
        "b: 2\n"
    );
    assert_eq!(
        ok(
            "a: 1\n",
            "return yaml.edit(subject):remove({'a'}):to_string()"
        ),
        "{}\n"
    );
    assert_eq!(
        ok(
            "a:\n  b: 1\n",
            "return yaml.edit(subject):insert({'a'}, 'c', 2):to_string()"
        ),
        "a:\n  b: 1\n  c: 2\n"
    );
    assert_eq!(
        ok(
            "a:\n  b: 1\n",
            "return yaml.edit(subject):remove({'a', 'b'}):to_string()"
        ),
        "a: {}\n"
    );

    // Outer trailing comments stay after the container
    assert_eq!(
        ok(
            "[] # c\n",
            "return yaml.edit(subject):insert({}, 1, 1):to_string()"
        ),
        "[1] # c\n"
    );
    assert_eq!(
        ok(
            "[1] # c\n",
            "return yaml.edit(subject):remove({1}):to_string()"
        ),
        "[] # c\n"
    );
    assert_eq!(
        ok(
            "{a: 1} # c\n",
            "return yaml.edit(subject):remove({'a'}):to_string()"
        ),
        "{} # c\n"
    );
}

#[test]
fn bug_edit_append_moves_trailing_comment_from_sole_item() {
    // Appending a second item to a compact single-item flow collection must
    // leave the first item's trailing comment attached to the first item.
    assert_eq!(
        ok(
            "[1 # c\n]",
            "local c = yaml.edit(subject) c:insert({}, nil, 2) return tostring(c:trailing_comment({1})) .. '|' .. tostring(c:trailing_comment({2}))"
        ),
        "c|nil"
    );
    assert_eq!(
        ok(
            "{a: 1 # c\n}",
            "local c = yaml.edit(subject) c:insert({}, 'b', 2) return tostring(c:trailing_comment({'a'})) .. '|' .. tostring(c:trailing_comment({'b'}))"
        ),
        "c|nil"
    );
}
