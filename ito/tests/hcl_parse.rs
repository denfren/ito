use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::hcl::register(&lua).expect("register hcl");
    ito::scripting::null::register(&lua).expect("register null");
    ito::scripting::codec::register_array(&lua).expect("register table.array");
    lua
}

fn eval(subject: &str, script: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", subject).unwrap();
    lua.load(script)
        .eval::<String>()
        .unwrap_or_else(|e| panic!("eval failed: {e}\nscript:\n{script}"))
}

fn eval_err(subject: &str, script: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", subject).unwrap();
    match lua.load(script).eval::<mlua::Value>() {
        Ok(v) => panic!("expected error, got: {v:?}\nscript:\n{script}"),
        Err(e) => e.to_string(),
    }
}

const DOC: &str = r#"region = "us-east-1"
count = 1e3
ratio = 1.5
tags = { a = 1, b = "x" }
list = [1, 2, [3]]
nothing = null

resource "aws_instance" "web" {
  ami = "x"
}

resource "aws_instance" "db" {
  ami = "y"
}

locals {
  a = 1
}
"#;

#[test]
fn parse_reads_attributes_and_nests_blocks_under_their_labels() {
    let out = eval(
        DOC,
        r#"local v = hcl.parse(subject)
           return table.concat({
               v.region, v.count, v.ratio, v.tags.a, v.tags.b, v.list[3][1],
               tostring(v.nothing == null),
               v.resource.aws_instance.web.ami, v.resource.aws_instance.db.ami,
               v.locals.a,
           }, ",")"#,
    );
    assert_eq!(out, "us-east-1,1000,1.5,1,x,3,true,x,y,1");
}

#[test]
fn parse_marks_arrays() {
    let out = eval(
        "xs = [1]\ne = []\n",
        r#"local v = hcl.parse(subject)
           return tostring(getmetatable(v.xs) ~= nil) .. tostring(getmetatable(v.e) ~= nil) .. tostring(getmetatable(v) == nil)"#,
    );
    assert_eq!(out, "truetruetrue");
}

#[test]
fn parse_makes_repeated_blocks_an_array() {
    let out = eval(
        "rule { n = 1 }\nrule { n = 2 }\n",
        r#"local v = hcl.parse(subject)
           return #v.rule .. ":" .. v.rule[1].n .. v.rule[2].n"#,
    );
    assert_eq!(out, "2:12");
}

#[test]
fn parse_decides_a_number_when_it_reads_it() {
    let out = eval(
        "a = 1e3\nb = 1.0\nc = 1.5\nd = -2\n",
        r#"local v = hcl.parse(subject)
           return table.concat({v.a, v.b, v.c, v.d}, ",")"#,
    );
    assert_eq!(out, "1000,1,1.5,-2");
}

#[test]
fn parse_reads_expressions_as_json_syntax_templates() {
    let text = "a = var.x\nb = [1, f(2), \"p-${q}-web\"]\nc = { k = 1 + 2, j = 3 }\nblk \"l\" { z = a.b }\nlit = \"var.x\"\nesc = \"$${x}\"\none = \"${var.x}\"\n";
    let out = eval(
        text,
        r#"local v = hcl.parse(subject)
           return table.concat({v.a, tostring(v.b[1]), v.b[2], v.b[3], v.c.k, tostring(v.c.j), v.blk.l.z, v.lit, v.esc, v.one}, "|")"#,
    );
    assert_eq!(
        out,
        "${var.x}|1|${f(2)}|p-${q}-web|${1 + 2}|3|${a.b}|var.x|$${x}|${var.x}"
    );
}

#[test]
fn parse_reads_big_numbers_as_one_interpolation_templates() {
    let out = eval(
        "n = 1\nm = [9007199254740993]\nx = 1e999\nok = 9007199254740992\n",
        "local v = hcl.parse(subject) return v.m[1] .. '|' .. v.x .. '|' .. tostring(v.ok)",
    );
    assert_eq!(out, "${9007199254740993}|${1e999}|9007199254740992");
}

#[test]
fn what_json_syntax_has_no_form_for_is_still_an_error() {
    for (text, why) in [
        ("a = 1\na {}\n", "clashes with an attribute"),
        ("x \"a\" {}\nx {}\n", "with and without labels"),
        ("a = 1\na = 2\n", "defined twice"),
    ] {
        let err = eval_err(text, "hcl.parse(subject)");
        assert!(err.contains(why), "{text}: {err}");
    }
}

#[test]
fn errors_after_an_expression_still_point_at_the_original_position() {
    let err = eval_err(
        "a = var.long_name_here\nb = { x = 1 }\nb2 = 1\nb2 = 2\n",
        "hcl.parse(subject)",
    );
    assert!(
        err.contains("defined twice") && err.contains("line 4, column 1"),
        "{err}"
    );
}

#[test]
fn parse_reports_the_first_error_of_any_layer() {
    let err = eval_err("a = \n", "hcl.parse(subject)");
    assert!(
        err.contains("expected a value after `=`") && err.contains("line 1"),
        "{err}"
    );
    let err = eval_err("a = \"x\\q\"\n", "hcl.parse(subject)");
    assert!(err.contains("invalid escape"), "{err}");
}

#[test]
fn parse_refuses_a_repeated_attribute() {
    let err = eval_err("a = 1\na = 2\n", "hcl.parse(subject)");
    assert!(
        err.contains("defined twice") && err.contains("line 2"),
        "{err}"
    );
}

#[test]
fn duplicate_keys_first_and_last() {
    let text = "a = 1\na = 2\n";
    assert_eq!(
        eval(
            text,
            r#"return tostring(hcl.parse(subject, {duplicate_keys = "last"}).a)"#
        ),
        "2"
    );
    assert_eq!(
        eval(
            text,
            r#"return tostring(hcl.parse(subject, {duplicate_keys = "first"}).a)"#
        ),
        "1"
    );
}

#[test]
fn parse_options_are_checked() {
    for (opts, what) in [
        (r#"{foo = "x"}"#, "bad option `foo`"),
        (
            r#"{duplicate_keys = "some"}"#,
            "bad option `duplicate_keys`",
        ),
        (
            r#"{duplicate_keys = "keep"}"#,
            "bad option `duplicate_keys`",
        ),
        (r#"{big_numbers = "float"}"#, "bad option `big_numbers`"),
        (
            r#"{raw_expressions = true}"#,
            "bad option `raw_expressions`",
        ),
        (
            r#"{unrepresentable = "text"}"#,
            "bad option `unrepresentable`",
        ),
        (r#"{max_depth = 0}"#, "bad option `max_depth`"),
    ] {
        let err = eval_err("a = 1\n", &format!("hcl.parse(subject, {opts})"));
        assert!(
            err.contains("hcl.parse: ") && err.contains(what) && err.contains("expected"),
            "{opts}: {err}"
        );
    }
    let err = eval_err("a = 1\n", "hcl.parse(subject, 5)");
    assert!(err.contains("options must be a table"), "{err}");
}

#[test]
fn max_depth_limits_nesting() {
    let err = eval_err("a = [[[1]]]\n", "hcl.parse(subject, {max_depth = 2})");
    assert!(err.contains("hcl.parse:"), "{err}");
}

#[test]
fn to_string_writes_an_expression() {
    insta::assert_snapshot!(
        "to_string_object",
        eval(
            "",
            r#"return hcl.to_string({b = 1, a = {x = "y", ["a b"] = 2}, l = table.array({1, 2}), s = "q\"${"})"#
        )
    );
    assert_eq!(eval("", r#"return hcl.to_string(42)"#).trim(), "42");
    assert_eq!(
        eval("", r#"return hcl.to_string("a\"b")"#).trim(),
        "\"a\\\"b\""
    );
    assert_eq!(
        eval("", r#"return hcl.to_string(table.array({1, "x"}))"#).trim(),
        "[1, \"x\"]"
    );
}

#[test]
fn to_string_layout_options() {
    let out = eval("", r#"return hcl.to_string({a = {b = 1}}, {indent = 4})"#);
    assert!(out.contains("\n    a = {\n        b = 1\n"), "{out:?}");
    let out = eval(
        "",
        r#"return hcl.to_string({a = 1, b = 2}, {newline = "crlf", pretty = true})"#,
    );
    assert!(
        out.contains("\r\n") && !out.replace("\r\n", "").contains('\n'),
        "{out:?}"
    );
}

#[test]
fn to_string_output_parses_back() {
    let out = eval(
        "",
        r#"local v = {name = "x", ports = table.array({80, 443}), nested = {k = true}, z = null}
           local back = hcl.parse("v = " .. hcl.to_string(v)).v
           return back.name .. back.ports[2] .. tostring(back.nested.k) .. tostring(back.z == null)"#,
    );
    assert_eq!(out, "x443truetrue");
}

#[test]
fn to_body_string_writes_attributes_with_sorted_keys() {
    insta::assert_snapshot!(
        "to_body_string",
        eval(
            "",
            r#"return hcl.to_body_string({b = 1, a = {x = "y", ["a b"] = 2}, l = table.array({1, 2}), s = "q\"${"})"#
        )
    );
}

#[test]
fn to_body_string_align_equals_and_newline() {
    assert_eq!(
        eval(
            "",
            r#"return hcl.to_body_string({a = 1, long = 2}, {align_equals = true})"#
        ),
        "a    = 1\nlong = 2\n"
    );
    assert_eq!(
        eval(
            "",
            r#"return hcl.to_body_string({a = 1}, {newline = "crlf"})"#
        ),
        "a = 1\r\n"
    );
}

#[test]
fn to_body_string_only_takes_a_table() {
    let err = eval_err("", "hcl.to_body_string(5)");
    assert_eq!(
        err.lines()
            .next()
            .unwrap()
            .trim_start_matches("runtime error: "),
        "hcl.to_body_string: expected a table, got number"
    );
    let err = eval_err("", "hcl.to_body_string(table.array({1}))");
    assert!(
        err.contains("hcl.to_body_string: expected a table, got array"),
        "{err}"
    );
}

#[test]
fn to_body_string_refuses_what_a_body_cannot_name() {
    let err = eval_err("", r#"hcl.to_body_string({["a b"] = 1})"#);
    assert!(err.contains("is not an identifier"), "{err}");
}

#[test]
fn serialization_errors_name_the_path() {
    let err = eval_err("", r#"hcl.to_string({a = {1, 2, x = 3}})"#);
    assert!(err.contains("hcl serialize error at `a`"), "{err}");
    let err = eval_err("", r#"hcl.to_body_string({a = {0/0}})"#);
    assert!(
        err.contains("`a[1]`") && err.contains("no HCL form"),
        "{err}"
    );
}

#[test]
fn to_string_options_are_checked() {
    let err = eval_err("", r#"hcl.to_string(1, {bogus = true})"#);
    assert!(
        err.contains("hcl.to_string: bad option `bogus`") && err.contains("`indent`"),
        "{err}"
    );
    let err = eval_err("", r#"hcl.to_body_string({}, {indent = 99})"#);
    assert!(
        err.contains("hcl.to_body_string:") && err.contains("too wide"),
        "{err}"
    );
    let err = eval_err("", r#"hcl.to_string(1, {trailing_newline = true})"#);
    assert!(err.contains("bad option `trailing_newline`"), "{err}");
}

#[test]
fn to_string_has_no_trailing_newline_and_body_has_one() {
    assert_eq!(eval("", "return hcl.to_string(1)"), "1");
    assert_eq!(eval("", r#"return hcl.to_body_string({a = 1})"#), "a = 1\n");
}
