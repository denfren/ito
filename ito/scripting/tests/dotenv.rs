use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::dotenv::register(&lua).unwrap();
    lua
}

fn run(src: &str) -> String {
    match lua().load(src).eval::<Value>() {
        Ok(Value::String(s)) => s.to_str().unwrap().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("ERR: {}", e.to_string().lines().next().unwrap_or("")),
    }
}

#[test]
fn parse_reads_values_and_a_bare_key_is_null() {
    assert_eq!(
        run(
            r#"local t = dotenv.parse("A=1\nB='x y'\nC=\"q\\n\"\nD=\nE\n", {dialect = "compose"})
               return t.A .. "|" .. t.B .. "|" .. t.C .. "|" .. t.D .. "|" .. tostring(t.E == null)"#
        ),
        "1|x y|q\n||true"
    );
}

#[test]
fn an_unreadable_file_names_the_dialects_that_read_it() {
    let e = run(r#"return dotenv.parse("A = 1\n")"#);
    assert!(
        e.contains("line 1, column 2") && e.contains(r#"`dialect` = "compose""#),
        "{e}"
    );
    assert_eq!(
        run(r#"return dotenv.parse("A = 1\n", {dialect = "compose"}).A"#),
        "1"
    );

    let e = run(r#"return dotenv.parse("=1\n")"#);
    assert!(
        e.contains("line 1, column 1") && !e.contains("reads it"),
        "{e}"
    );
}

#[test]
fn references_are_an_error_until_expand_is_chosen() {
    let e = run(r#"return dotenv.parse("A=${B}\nB=1\n").A"#);
    assert!(e.contains("`A`") && e.contains("expand"), "{e}");
    assert_eq!(
        run(r#"return dotenv.parse("A=${B}-${C:-c}\nB=1\n", {expand = "any"}).A"#),
        "1-c"
    );

    assert_eq!(run(r#"return dotenv.parse("A='$B'\n").A"#), "$B");
}

#[test]
fn env_needs_a_precedence_and_expand_and_is_never_implicit() {
    let e = run(r#"return dotenv.parse("A=1\n", {expand = "any", env = {X = "1"}})"#);
    assert!(e.contains("precedence"), "{e}");
    let e = run(r#"return dotenv.parse("A=1\n", {env = {X = "1"}, precedence = "file"})"#);
    assert!(e.contains("expand"), "{e}");
    assert_eq!(
        run(
            r#"return dotenv.parse("A=${HOME_X}\n", {expand = "earlier", env = {HOME_X = "/h"}, precedence = "file"}).A"#
        ),
        "/h"
    );

    let e = run(r#"return dotenv.parse("A=${PATH}\n", {expand = "earlier"}).A"#);
    assert!(e.starts_with("ERR:") && e.contains("PATH"), "{e}");
}

#[test]
fn duplicates_are_an_error_unless_chosen() {
    let e = run(r#"return dotenv.parse("A=1\nA=2\n").A"#);
    assert!(e.contains("lines 1, 2") && e.contains("duplicates"), "{e}");
    assert_eq!(
        run(r#"return dotenv.parse("A=1\nA=2\n", {duplicates = "first"}).A"#),
        "1"
    );
    assert_eq!(
        run(r#"return dotenv.parse("A=1\nA=2\n", {duplicates = "last"}).A"#),
        "2"
    );
}

#[test]
fn options_are_checked() {
    let e = run(r#"return dotenv.parse("", {dialect = "bash"})"#);
    assert!(
        e.contains(
            "dotenv.parse: bad option `dialect` (expected `dialect`: \"strict\" | \"compose\""
        ),
        "{e}"
    );
    let e = run(r#"return dotenv.parse("", {bogus = true})"#);
    assert!(
        e.contains("bad option `bogus`") && e.contains("`precedence`"),
        "{e}"
    );
}

#[test]
fn option_values_use_the_uniform_bad_option_wording() {
    for src in [
        r#"return dotenv.parse("", {expand = true})"#,
        r#"return dotenv.parse("", {env = {A = 1}, precedence = "file", expand = "any"})"#,
        r#"return dotenv.parse("", {precedence = "x"})"#,
        r#"return dotenv.parse("", {duplicates = "all"})"#,
        r#"return dotenv.edit("A=1\n"):set("A", "2", {quote = "fancy"})"#,
        r#"return dotenv.edit("A=1\n"):set("A", "2", {line = 0})"#,
        r#"return dotenv.edit("A=1\n"):set("A", "2", {bogus = 1})"#,
    ] {
        let e = run(src);
        assert!(
            e.contains(": bad option `") && e.contains("(expected `"),
            "{e}"
        );
    }
}

#[test]
fn edit_keeps_everything_it_does_not_touch() {
    assert_eq!(
        run(
            r##"local c = dotenv.edit("# db\nexport HOST=db   # primary\r\nPORT=5432")
               c:set("HOST", "db2 (new)"):set("TIMEOUT", 30):remove("PORT")
               return c:to_string()"##
        ),
        "# db\nexport HOST='db2 (new)'   # primary\r\nTIMEOUT=30"
    );

    let src = "\u{feff}# c\r\n  export A = 'x' # t\r\n\r\nB=\"y\"";
    assert_eq!(
        run(&format!(
            r#"return dotenv.edit({src:?}, {{dialect = "compose"}}):to_string() == {src:?} and "same" or "changed""#
        )),
        "same"
    );
}

#[test]
fn edit_reads_a_repeated_key_by_line() {
    let e = run(r#"return dotenv.edit("A=1\nA=2\n"):set("A", "3"):to_string()"#);
    assert!(e.contains("lines 1, 2") && e.contains("line = n"), "{e}");
    assert_eq!(
        run(r#"return dotenv.edit("A=1\nA=2\n"):set("A", "3", {line = 2}):to_string()"#),
        "A=1\nA=3\n"
    );
    assert_eq!(
        run(
            r#"local c = dotenv.edit("A=1\nA=2\n") return c:get_all("A")[2] .. tostring(c:get("Z"))"#
        ),
        "2nil"
    );
}

#[test]
fn entries_describe_each_line() {
    assert_eq!(
        run(
            r#"local e = dotenv.edit("export A=\"x\" # note\nB\n", {dialect = "compose"}):entries()
               return e[1].key .. e[1].line .. tostring(e[1].exported) .. e[1].quote .. e[1].comment
                 .. "|" .. e[2].key .. tostring(e[2].bare)"#
        ),
        "A1truedoublenote|Btrue"
    );
}

#[test]
fn to_string_sorts_quotes_and_refuses_what_the_dialect_cannot_hold() {
    assert_eq!(
        run(r#"return dotenv.to_string({Z = 1, A = "x y", B = true, C = "$HOME"})"#),
        "A='x y'\nB=true\nC='$HOME'\nZ=1\n"
    );
    let e = run(r#"return dotenv.to_string({A = null})"#);
    assert!(
        e.starts_with("ERR:") && e.contains("`A`") && e.contains("without a value"),
        "{e}"
    );
    assert_eq!(
        run(r#"return dotenv.to_string({A = null}, {dialect = "compose"})"#),
        "A\n"
    );
    let e = run(r#"return dotenv.to_string({A = {}})"#);
    assert!(e.contains("string, number, boolean"), "{e}");
}

#[test]
fn text_must_be_utf8() {
    let e = run(r#"return dotenv.parse("A=\xff\n")"#);
    assert!(e.contains("not valid UTF-8"), "{e}");
}

#[test]
fn messages_use_script_names_not_rust_ones() {
    let e = run(r#"return dotenv.parse("A=${A}\n", {expand = "any"})"#);
    assert!(
        e.contains(r#"expand = "earlier""#) && !e.contains("Scope::"),
        "{e}"
    );
    assert_eq!(
        run(r#"return dotenv.parse("A=${A:-x}\n", {expand = "earlier"}).A"#),
        "x"
    );
}

#[test]
fn invalid_utf8_has_a_position() {
    let e = run(r#"return dotenv.parse("A=1\nL=caf\xe9\n")"#);
    assert!(
        e.contains("line 2, column 6") && e.contains("not valid UTF-8"),
        "{e}"
    );
}

#[test]
fn the_hint_covers_a_dialect_that_gets_past_the_failing_line() {
    let e = run(r#"return dotenv.parse("A =1\nB C=2\n")"#);
    assert!(
        e.contains("line 1") && e.contains("gets past this line"),
        "{e}"
    );
}

#[test]
fn entries_flag_a_value_that_spans_lines() {
    assert_eq!(
        run(r#"local e = dotenv.edit('A="x\ny"\nB=z\n'):entries()
               return tostring(e[1].multiline) .. tostring(e[2].multiline)"#),
        "truefalse"
    );

    assert_eq!(
        run(r#"local e = dotenv.edit('A="x\\ny"\nB=z\n'):entries()
               return tostring(e[1].multiline) .. e[1].value:len()"#),
        "false3"
    );
}
