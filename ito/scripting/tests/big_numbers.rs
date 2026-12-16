use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::json::register(&lua).unwrap();
    crate::scripting::yaml::register(&lua).unwrap();
    crate::scripting::toml::register(&lua).unwrap();
    lua
}

fn eval(script: &str) -> String {
    lua()
        .load(script)
        .eval::<String>()
        .unwrap_or_else(|e| panic!("{e}\nscript:\n{script}"))
}

fn raises(script: &str) -> String {
    match lua().load(script).exec() {
        Ok(()) => panic!("expected an error\nscript:\n{script}"),
        Err(e) => e.to_string().lines().next().unwrap_or_default().to_string(),
    }
}

const CASES: &[(&str, &str, &str)] = &[
    ("json", r#"{"a": 9007199254740993}"#, "9007199254740993"),
    (
        "json",
        r#"{"a": 123456789012345678901234567890}"#,
        "123456789012345678901234567890",
    ),
    ("json", r#"{"a": 1e999}"#, "1e999"),
    ("yaml", "a: 9007199254740993\n", "9007199254740993"),
    (
        "yaml",
        "a: 123456789012345678901234567890\n",
        "123456789012345678901234567890",
    ),
    ("toml", "a = 9007199254740993\n", "9007199254740993"),
    (
        "toml",
        "a = 0x7fff_ffff_ffff_ffff\n",
        "0x7fff_ffff_ffff_ffff",
    ),
];

#[test]
fn a_big_number_is_an_error_naming_the_option_by_default() {
    for (m, text, _) in CASES {
        for script in [
            format!("{m}.parse({text:?})"),
            format!(r#"{m}.edit({text:?}):parse({{"a"}})"#),
        ] {
            let e = raises(&script);
            assert!(e.contains("big_numbers = \"string\""), "{script}: {e}");
        }
    }
}

#[test]
fn big_numbers_string_returns_the_spelling() {
    for (m, text, spelling) in CASES {
        for read in [
            format!(r#"{m}.parse({text:?}, {{big_numbers = "string"}}).a"#),
            format!(r#"{m}.edit({text:?}, {{big_numbers = "string"}}):parse({{"a"}})"#),
        ] {
            assert_eq!(eval(&format!("return {read}")), *spelling, "{read}");
        }
    }
}

#[test]
fn numbers_a_luau_number_holds_stay_numbers() {
    for (m, text) in [
        ("json", r#"{"a": 9007199254740992}"#),
        ("yaml", "a: 9007199254740992\n"),
        ("toml", "a = 9007199254740992\n"),
    ] {
        assert_eq!(
            eval(&format!(
                r#"local v = {m}.parse({text:?}, {{big_numbers = "string"}}).a return type(v) .. tostring(v)"#
            )),
            "number9007199254740992",
            "{m}"
        );
    }
}

#[test]
fn a_toml_datetime_is_its_text() {
    assert_eq!(
        eval(
            r#"return toml.parse("d = 1979-05-27 07:32:00\n").d .. "|" .. toml.edit("d = 1979-05-27 07:32:00\n"):get_raw({"d"})"#
        ),
        "1979-05-27T07:32:00|1979-05-27 07:32:00"
    );
}

#[test]
fn set_raw_and_insert_raw_take_a_big_number_text() {
    assert_eq!(
        eval(
            r#"local c = json.edit('{"n": 1}', {big_numbers = "string"})
            c:set_raw({"n"}, "12345678901234567890"):insert_raw({}, "m", "12345678901234567891")
            return c:to_string()"#
        ),
        r#"{"n": 12345678901234567890, "m": 12345678901234567891}"#
    );
    for opts in ["", r#", {big_numbers = "string"}"#] {
        assert_eq!(
            eval(&format!(
                r#"local c = yaml.edit("n: 1\n"{opts})
                c:set_raw({{"n"}}, "12345678901234567890"):insert_raw({{}}, "m", "12345678901234567891")
                return c:to_string()"#
            )),
            "n: 12345678901234567890\nm: 12345678901234567891\n"
        );
    }

    let e = raises(
        r#"local c = yaml.edit("n: 1\n") c:set_raw({"n"}, "12345678901234567890") c:parse({"n"})"#,
    );
    assert!(e.contains("big_numbers = \"string\""), "{e}");
    assert!(!e.contains("BigNumbers"), "{e}");
    assert_eq!(
        eval(
            r#"local c = yaml.edit("n: 12345678901234567890\n", {big_numbers = "string"})
            c:set_raw({"n"}, "12345678901234567891")
            return c:parse({"n"}) .. "|" .. c:get_raw({"n"})"#
        ),
        "12345678901234567891|12345678901234567891"
    );
}

#[test]
fn toml_refuses_an_integer_beyond_64_bits_in_words_of_the_script_layer() {
    let e = raises(
        r#"local c = toml.edit("n = 1\n", {big_numbers = "string"}) c:set_raw({"n"}, "12345678901234567890")"#,
    );
    assert!(e.contains("integer out of range"), "{e}");
    assert!(!e.contains("BigNumbers"), "{e}");
}
