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

fn edit(doc: &str, body: &str) -> String {
    run(&format!(
        "local c = hcl.edit({doc:?})\n{body}\nreturn c:get_raw({{}})"
    ))
}

#[test]
fn builders_make_typed_values_that_print_as_hcl() {
    let out = run(r#"
        local v = hcl.traversal("var"):attr("q"):index(1)
        local f = hcl.call("lookup", v, "k", null)
        return table.concat({
          typeof(v), v:kind(), tostring(v), tostring(v:is_expr()),
          typeof(f), tostring(f),
        }, " | ")"#);
    assert_eq!(
        out,
        "hcl.traversal | traversal | var.q[1] | true | hcl.call | lookup(var.q[1], \"k\", null)"
    );
}

#[test]
fn every_builder_writes_the_expression_it_stands_for() {
    for (script, want) in [
        (
            r#"hcl.traversal("var"):attr("a"):splat():attr("b")"#,
            "var.a[*].b",
        ),
        (
            r#"hcl.traversal("var"):attr("a"):attr_splat():attr("b")"#,
            "var.a.*.b",
        ),
        (r#"hcl.traversal(hcl.call("f", 1)):attr("x")"#, "f(1).x"),
        (r#"hcl.traversal("a"):legacy_index(0)"#, "a.0"),
        (
            r#"hcl.call("f", 1, hcl.traversal("xs")):expand()"#,
            "f(1, xs...)",
        ),
        (r#"hcl.call("ns::f")"#, "ns::f()"),
        (
            r#"hcl.template("a-", hcl.traversal("var"):attr("x"), "-b")"#,
            "\"a-${var.x}-b\"",
        ),
        (
            r#"hcl.template("n: ", hcl.traversal("x")):trim_right():text("!")"#,
            "\"n: ${x ~}!\"",
        ),
        (
            r#"hcl.template():if_(hcl.traversal("c")):text("y"):else_():text("n"):endif()"#,
            "\"%{if c}y%{else}n%{endif}\"",
        ),
        (
            r#"hcl.template():for_("v", hcl.traversal("xs")):interp(hcl.traversal("v")):endfor()"#,
            "\"%{for v in xs}${v}%{endfor}\"",
        ),
        (
            r#"hcl.template("a ", hcl.traversal("x"), "\n"):heredoc()"#,
            "<<EOT\na ${x}\nEOT\n",
        ),
        (
            r#"hcl.template("a\n"):heredoc("END", true)"#,
            "<<-END\na\nEND\n",
        ),
        (
            r#"hcl.conditional(hcl.traversal("c"), 1, "no")"#,
            "c ? 1 : \"no\"",
        ),
        (r#"hcl.unop("!", hcl.traversal("x"))"#, "!x"),
        (
            r#"hcl.binop(hcl.binop(hcl.traversal("a"), "+", 1), "*", hcl.traversal("c"))"#,
            "(a + 1) * c",
        ),
        (
            r#"hcl.binop(hcl.traversal("a"), "-", hcl.binop(hcl.traversal("b"), "-", 1))"#,
            "a - (b - 1)",
        ),
        (r#"hcl.paren(hcl.traversal("a"))"#, "(a)"),
        (
            r#"hcl.tuple({1, "x", hcl.traversal("v")}):push(null)"#,
            "[1, \"x\", v, null]",
        ),
        (
            r#"hcl.object({{"a", 1}, {"b c", hcl.traversal("v")}, {hcl.traversal("k"), 2}})"#,
            "{a = 1, \"b c\" = v, (k) = 2}",
        ),
        (
            r#"hcl.for_tuple{key_var = "i", value_var = "v", collection = hcl.traversal("xs"), value = hcl.call("upper", hcl.traversal("v")), condition = hcl.traversal("v")}"#,
            "[for i, v in xs : upper(v) if v]",
        ),
        (
            r#"hcl.for_object{value_var = "v", collection = hcl.traversal("xs"), key = hcl.traversal("v"), value = 1}:group():when(hcl.traversal("c"))"#,
            "{for v in xs : v => 1... if c}",
        ),
    ] {
        let out = run(&format!("return tostring({script})"));
        assert_eq!(out, want, "{script}");
    }
}

#[test]
fn methods_change_the_value_in_place_and_return_the_same_object() {
    let out = run(r#"
        local t = hcl.traversal("a")
        local u = t:attr("b")
        local c = hcl.call("f")
        c:arg(1):arg(2)
        return table.concat({tostring(rawequal(t, u)), tostring(t), tostring(c)}, " ")"#);
    assert_eq!(out, "true a.b f(1, 2)");
}

#[test]
fn operands_are_copied_when_they_are_taken() {
    let out = run(r#"
        local a = hcl.traversal("a")
        local c = hcl.call("f", a)
        local t = hcl.tuple({a})
        a:attr("later")
        return tostring(c) .. " " .. tostring(t) .. " " .. tostring(a)"#);
    assert_eq!(out, "f(a) [a] a.later");
}

#[test]
fn constructors_validate_at_construction() {
    for (script, want) in [
        (
            r#"hcl.traversal("a b")"#,
            "hcl.traversal: the root `a b` is not a variable name",
        ),
        (r#"hcl.traversal("true")"#, "not a variable name"),
        (r#"hcl.traversal(1)"#, "the root is a variable name"),
        (
            r#"hcl.traversal("a"):attr("x y")"#,
            "attr(): `x y` is not an attribute name",
        ),
        (
            r#"hcl.call("f g")"#,
            "hcl.call: `f g` is not a function name",
        ),
        (
            r#"hcl.call("f"):expand()"#,
            "expand(): there is no argument to expand",
        ),
        (r#"hcl.call("f", nil)"#, "argument 1 is nil"),
        (r#"hcl.unop("~", 1)"#, "`~` is not a unary operator"),
        (r#"hcl.binop(1, "<>", 2)"#, "`<>` is not a binary operator"),
        (
            r#"hcl.for_tuple{value_var = "v"}"#,
            "`collection` is missing",
        ),
        (
            r#"hcl.for_tuple{value_var = "v", collection = 1, value = 1, group = true}"#,
            "unknown field `group`",
        ),
        (
            r#"hcl.for_tuple{value_var = "v", key_var = "v", collection = 1, value = 1}"#,
            "are the same name",
        ),
        (
            r#"hcl.object({{true, 1}})"#,
            "the key of entry 1 must be a string",
        ),
        (
            r#"hcl.template("a\n"):heredoc("not ok")"#,
            "is not a marker",
        ),
        (
            r#"hcl.traversal("a"):push(1)"#,
            "push(): applies to a tuple (hcl.tuple), this is a hcl.traversal",
        ),
        (
            r#"hcl.tuple({1}):attr("x")"#,
            "attr(): applies to a traversal",
        ),
        (
            r#"hcl.paren(toml.date("2024-01-02"))"#,
            "a toml.date cannot be written to hcl",
        ),
        (r#"hcl.tuple({0/0})"#, "has no HCL form"),
    ] {
        let out = run(&format!("return tostring({script})"));
        assert!(
            out.starts_with("ERR: ") && out.contains(want),
            "{script}: {out}"
        );
    }
}

#[test]
fn a_template_that_cannot_be_written_is_refused_when_written() {
    let out = run(r#"return hcl.to_string(hcl.template("a"):heredoc())"#);
    assert!(out.contains("must end with a line break"), "{out}");
    let out = run(r#"return hcl.to_string(hcl.template():if_(true))"#);
    assert!(out.contains("`if` is not closed"), "{out}");
}

#[test]
fn parse_expr_returns_the_builder_value_for_text() {
    let out = run(r#"
        local e = hcl.parse_expr("lookup(var.m, \"k\", [for x in xs : x])")
        return table.concat({typeof(e), e:name(), tostring(#e:args()), typeof(e:args()[3])}, " ")"#);
    assert_eq!(out, "hcl.call lookup 3 hcl.for");

    let out = run(r#"
        local a, b, c, d = hcl.parse_expr("1"), hcl.parse_expr("\"s\""), hcl.parse_expr("[1, 2]"), hcl.parse_expr("null")
        return table.concat({typeof(a), typeof(b), typeof(c), typeof(d)}, " ")"#);
    assert_eq!(out, "hcl.int hcl.string hcl.seq hcl.null");
}

#[test]
fn parse_expr_names_where_the_text_is_wrong() {
    let out = run(r#"return hcl.parse_expr("a +")"#);
    assert!(out.starts_with("ERR: hcl.parse_expr: "), "{out}");
    assert!(out.contains("at line 1, column"), "{out}");
    for bad in ["", "a b", "a\\nb = 1"] {
        let out = run(&format!("return hcl.parse_expr(\"{bad}\")"));
        assert!(out.starts_with("ERR: hcl.parse_expr: "), "{bad}: {out}");
    }
    let out = run(r#"return hcl.parse_expr("\"a${\"")"#);
    assert!(out.starts_with("ERR: hcl.parse_expr: "), "{out}");
}

#[test]
fn every_builder_round_trips_through_parse_expr_write_and_get() {
    for src in [
        "var.q",
        "var.q[1].r",
        "a[*].b.c",
        "a.*.b",
        "f(x).y",
        "(a + b).c",
        "lookup(m, \"k\", null)",
        "f(a, b...)",
        "ns::f(1)",
        "a ? b : c",
        "a ? b : c ? d : e",
        "-a",
        "!a",
        "a + b * c",
        "(a + b) * c",
        "(a)",
        "[a, 1, \"x\"]",
        "{ a = var.x, \"b c\" = 2, (var.k) = 3 }",
        "[for v in l : upper(v)]",
        "[for k, v in m : v if k != \"x\"]",
        "{ for k, v in m : k => v... }",
        "\"a-${var.x}-b\"",
        "\"${~ x ~}\"",
        "\"%{if x}a%{else}b%{endif}\"",
        "\"%{for k, v in m}${k}%{endfor}\"",
        "[1, {a = var.x}]",
    ] {
        let script = format!(
            r#"
            local e = hcl.parse_expr({src:?})
            local c = hcl.edit("a = 1\n")
            c:set({{"b"}}, e)
            local back = c:get({{"b"}})
            c:set({{"copy"}}, back)
            return table.concat({{
              tostring(e), tostring(back), tostring(back == e), typeof(back) == typeof(e) and "same" or "diff",
              c:get_raw({{"b"}}), c:get_raw({{"copy"}}),
            }}, "\n")"#
        );
        let out = run(&script);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 6, "{src}: {out}");

        assert_eq!(lines[0], lines[1], "{src}");
        assert_eq!(lines[2], "true", "{src}");
        assert_eq!(lines[3], "same", "{src}");
        assert_eq!(lines[4], lines[5], "{src}");
        assert!(!lines[4].contains("hole"), "{src}: {}", lines[4]);
    }
}

#[test]
fn heredocs_round_trip_and_nest() {
    let out = run(r#"
        local c = hcl.edit("a = 1\n")
        local h = hcl.template("hello ", hcl.traversal("name"), "\n"):heredoc("EOT")
        c:set({"h"}, h)
        c:set({"l"}, {h, 1})
        c:set({"o"}, {k = h, z = 2})
        local back = c:get({"h"})
        return c:get_raw({}) .. "|" .. tostring(back == h) .. "|" .. back:heredoc_marker()"#);
    assert_eq!(
        out,
        "a = 1\nh = <<EOT\nhello ${name}\nEOT\nl = [<<EOT\nhello ${name}\nEOT\n, 1]\no = {\n  k = <<EOT\nhello ${name}\nEOT\n  z = 2\n}\n|true|EOT"
    );
}

#[test]
fn expressions_work_at_any_depth_of_set_insert_and_to_string() {
    assert_eq!(
        edit(
            "a = 1\n",
            r#"c:set({"z"}, {k = hcl.traversal("var"):attr("q")})"#
        ),
        "a = 1\nz = {\n  k = var.q\n}\n"
    );
    assert_eq!(
        edit(
            "l = [1]\n",
            r#"c:insert({"l"}, nil, {hcl.traversal("x"), {deep = hcl.call("f")}})"#
        ),
        "l = [1, [\n  x,\n  {\n    deep = f()\n  },\n]]\n"
    );
    assert_eq!(
        edit(
            "a = 1\n",
            r#"c:insert({}, "m", {a = hcl.traversal("x")}, 1)"#
        ),
        "m = {\n  a = x\n}\na = 1\n"
    );
    assert_eq!(
        run(r#"return hcl.to_string({a = hcl.traversal("x"), b = {1, hcl.call("f")}})"#),
        "{\n  a = x\n  b = [1, f()]\n}"
    );
    assert_eq!(
        run(r#"return hcl.to_body_string({a = hcl.traversal("x"), b = {1, hcl.call("f")}})"#),
        "a = x\nb = [1, f()]\n"
    );
    assert_eq!(
        run(r#"return hcl.builder():with_attribute("t", {hcl.traversal("x"), 1}):to_string()"#),
        "t = [x, 1]\n"
    );
    assert_eq!(
        run(r#"return hcl.block("b"):with_attribute("t", {k = hcl.traversal("x")}):to_string()"#),
        "b {\n  t = {\n    k = x\n  }\n}\n"
    );

    assert_eq!(
        edit("a = 1\n", r#"c:set({"a"}, hcl.call("f", 1))"#),
        "a = f(1)\n"
    );
}

#[test]
fn a_write_copies_the_expression_into_the_document() {
    let out = run(r#"
        local e = hcl.traversal("a")
        local c = hcl.edit("x = 1\n")
        c:set({"x"}, e)
        e:attr("later")
        return c:get_raw({"x"}) .. " " .. tostring(e)"#);
    assert_eq!(out, "a a.later");
}

#[test]
fn a_failed_write_changes_nothing() {
    let out = run(r#"
        local c = hcl.edit("x = 1\n")
        local ok = pcall(function() c:set({"x"}, {hcl.template("a"):heredoc()}) end)
        return tostring(ok) .. " " .. c:get_raw({})"#);
    assert_eq!(out, "false x = 1\n");
}

#[test]
fn get_reads_an_expression_as_a_typed_value() {
    let out = run(r#"
        local c = hcl.edit("a = var.x\nb = f(1, y)\nl = [1, var.z]\ns = \"p-${q}\"\nn = 1\nt = [1, 2]\n")
        local a, b, l, s = c:get({"a"}), c:get({"b"}), c:get({"l"}), c:get({"s"})
        return table.concat({
          typeof(a), a:kind(), tostring(a),
          typeof(b), tostring(b),
          typeof(l), tostring(l),
          typeof(s), tostring(s),
          typeof(c:get({"n"})), typeof(c:get({"t"})),
          typeof(c:get({"l", 2})),
        }, " | ")"#);
    assert_eq!(
        out,
        "hcl.traversal | traversal | var.x | hcl.call | f(1, y) | hcl.tuple | [1, var.z] | hcl.template | \"p-${q}\" | hcl.int | hcl.seq | hcl.traversal"
    );
}

#[test]
fn parse_gives_the_json_syntax_string_from_the_value_and_from_the_cursor() {
    let out = run(r#"
        local c = hcl.edit("a = var.x\ns = \"p-${q}\"\n")
        return c:get({"a"}):parse() .. " " .. c:get({"s"}):parse() .. " " .. tostring(c:get({"a"}):parse_as_traversal())"#);
    assert_eq!(out, "${var.x} p-${q} ${var.x}");
    let out = run(
        r#"return hcl.edit("a = var.x\ns = \"p-${q}\"\n"):parse({"a"}) .. " " .. hcl.edit("s = \"p-${q}\"\n"):parse({"s"})"#,
    );
    assert_eq!(out, "${var.x} p-${q}");

    let out = run(r#"return hcl.parse("a = var.x\n").a"#);
    assert_eq!(out, "${var.x}");
}

#[test]
fn accessors_read_the_parts() {
    let out = run(r#"
        local t = hcl.parse_expr("var.q[1].r[*].s")
        local steps = t:steps()
        local call = hcl.parse_expr("f(a, b...)")
        local tpl = hcl.parse_expr("\"x-${y ~}%{if c}z%{endif}\"")
        local parts = tpl:parts()
        local cond = hcl.parse_expr("a ? b : c")
        local obj = hcl.parse_expr("{a = 1, (k) = x}")
        local entries = obj:entries()
        local f = hcl.parse_expr("{for k, v in m : k => v... if v}")
        return table.concat({
          t:root(), #steps, steps[1].name, steps[2].kind, tostring(steps[2].index), steps[4].kind,
          call:name(), tostring(call:expands()), #call:args(),
          #parts, parts[1].text, parts[2].kind, tostring(parts[2].trim_right), parts[3].kind, tostring(parts[3].condition),
          tostring(cond:condition()), tostring(cond:if_true()), tostring(cond:if_false()),
          entries[1].key, tostring(entries[1].value), typeof(entries[2].key), tostring(entries[2].key),
          f:key_var(), f:value_var(), tostring(f:collection()), tostring(f:result_key()), tostring(f:grouped()), tostring(f:condition()),
          tostring(t:name()),
        }, " ")"#);
    assert_eq!(
        out,
        "var 5 q index 1 splat f true 2 5 x- interp true if c a b c a 1 hcl.paren (k) k v m k true v nil"
    );
}

#[test]
fn accessors_read_operators_parens_tuples_and_for_values() {
    let out = run(r#"
        local un = hcl.parse_expr("!x")
        local bin = hcl.parse_expr("a + b")
        local par = hcl.parse_expr("(x)")
        local tup = hcl.parse_expr("[1, x]")
        local f = hcl.parse_expr("[for v in xs : v]")
        local elements = tup:elements()
        return table.concat({
          un:op(), tostring(un:operand()),
          bin:op(), tostring(bin:lhs()), tostring(bin:rhs()),
          tostring(par:inner()),
          #elements, tostring(elements[1]), tostring(elements[2]),
          f:value_var(), tostring(f:result_value()),
          tostring(bin:operand()), tostring(un:inner()), tostring(tup:op()),
          tostring(par:lhs()), tostring(f:inner()),
        }, " ")"#);
    assert_eq!(out, "! x + a b x 2 1 x v v nil nil nil nil nil");
}

#[test]
fn template_parts_expose_every_directive_and_strip() {
    let out = run(r#"
        local t = hcl.template()
        t:if_(hcl.traversal("c")):trim_left():trim_right()
        t:text("a")
        t:else_():trim_left()
        t:text("b")
        t:endif()
        t:for_("v", hcl.traversal("m"), "k"):trim_right()
        t:interp(hcl.traversal("k"))
        t:endfor():trim_left()
        local parts = t:parts()
        return table.concat({
          #parts,
          parts[1].kind, tostring(parts[1].trim_left), tostring(parts[1].trim_right), tostring(parts[1].condition),
          parts[2].kind, parts[2].text,
          parts[3].kind, tostring(parts[3].trim_left), tostring(parts[3].trim_right),
          parts[4].kind, parts[4].text,
          parts[5].kind, tostring(parts[5].trim_left), tostring(parts[5].trim_right),
          parts[6].kind, parts[6].key_var, parts[6].value_var, tostring(parts[6].collection),
          tostring(parts[6].trim_left), tostring(parts[6].trim_right),
          parts[7].kind,
          parts[8].kind, tostring(parts[8].trim_left), tostring(parts[8].trim_right),
        }, " ")"#);
    assert_eq!(
        out,
        "8 if true true c text a else true nil text b endif nil nil for k v m nil true interp endfor true nil"
    );
}

#[test]
fn traversal_steps_expose_legacy_index_and_attr_splat() {
    let out = run(r#"
        local t = hcl.traversal("a"):legacy_index(2):attr_splat():attr("b"):index(7):splat()
        local steps = t:steps()
        return table.concat({
          #steps, steps[1].kind, steps[1].index,
          steps[2].kind, steps[3].kind, steps[3].name,
          steps[4].kind, tostring(steps[4].index), steps[5].kind,
        }, " ")"#);
    assert_eq!(out, "5 legacy_index 2 attr_splat attr b index 7 splat");
}

#[test]
fn quoted_and_object_set_methods_change_the_same_object() {
    let out = run(r#"
        local t = hcl.template("a"):heredoc()
        local q = t:quoted()
        local o = hcl.object({{"a", 1}})
        local s = o:set("b", hcl.traversal("x"))
        return table.concat({
          tostring(rawequal(t, q)), tostring(t), tostring(t:heredoc_marker()),
          tostring(rawequal(o, s)), tostring(o), tostring(o:entries()[2].key),
        }, " | ")"#);
    assert_eq!(out, "true | \"a\" | nil | true | {a = 1, b = x} | b");
}

#[test]
fn where_matches_a_typed_expression_token_by_token() {
    let out = run(r#"
        local c = hcl.edit("moved {\n  from = aws.a\n  to = aws.b\n}\nmoved {\n  from = aws.c\n  to = aws.d\n}\n")
        return tostring(c:get_raw({{"moved", where = {from = hcl.traversal("aws"):attr("c")}}, "to"}))"#);
    assert_eq!(out, "aws.d");
}

#[test]
fn expressions_are_refused_by_other_formats_naming_the_path() {
    for (script, want) in [
        (
            r#"json.to_string({a = {hcl.traversal("x")}})"#,
            "a hcl.traversal cannot be written to json",
        ),
        (
            r#"yaml.to_string({a = hcl.call("f")})"#,
            "a hcl.call cannot be written to yaml",
        ),
        (
            r#"toml.to_string({a = hcl.tuple({})})"#,
            "a hcl.tuple cannot be written to toml",
        ),
        (
            r#"hcl.to_string({a = {toml.date("2024-01-02")}})"#,
            "a toml.date cannot be written to hcl",
        ),
        (
            r#"hcl.to_string({a = yaml.tagged("!Ref", "x")})"#,
            "cannot be written to hcl",
        ),
    ] {
        let out = run(&format!("return {script}"));
        assert!(
            out.starts_with("ERR: ") && out.contains(want),
            "{script}: {out}"
        );
        assert!(out.contains("`a"), "names the path: {script}: {out}");
    }
}

#[test]
fn core_values_read_from_hcl_stay_writable_into_expressions() {
    let out = run(r#"
        local c = hcl.edit("n = 2\ns = \"x\"\nl = [1, 2]\nm = {k = 1}\n")
        local call = hcl.call("f", c:get({"n"}), c:get({"s"}), c:get({"l"}), c:get({"m"}))
        return tostring(call)"#);
    assert_eq!(out, "f(2, \"x\", [1, 2], {k = 1})");
}

#[test]
fn a_plain_string_is_a_literal_never_a_template() {
    let out = run(r#"return tostring(hcl.call("f", "${var.x}", "%{if a}"))"#);
    assert_eq!(out, "f(\"$${var.x}\", \"%%{if a}\")");
}

#[test]
fn equality_compares_the_trees_and_ignores_nothing_else() {
    let out = run(r#"
        local a = hcl.traversal("a"):attr("b")
        local b = hcl.parse_expr("a.b")
        local c = hcl.paren(hcl.parse_expr("a.b"))
        return tostring(a == b) .. " " .. tostring(a == c) .. " " .. tostring(a == hcl.traversal("a"))"#);
    assert_eq!(out, "true false false");
}

#[test]
fn a_too_deep_expression_is_refused() {
    let out = run(r#"
        local e = hcl.traversal("a")
        for i = 1, 200 do e = hcl.paren(e) end
        return "no error""#);
    assert!(
        out.starts_with("ERR: hcl.paren: nested more than 128 levels"),
        "{out}"
    );
}
