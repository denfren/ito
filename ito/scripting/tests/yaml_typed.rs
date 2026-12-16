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

const CFN: &str = "Resources:\\n  Bucket:\\n    Type: AWS::S3::Bucket\\n    Name: !Sub \\\"b-${Env}\\\"\\n    Ref: !Ref Other\\n    Blob: !!binary aGk=\\n  Codes:\\n    200: ok\\n    404: nope\\n";

#[test]
fn tags_and_binary_are_read_as_values() {
    let out = run(&format!(
        r#"
        local c = yaml.edit("{CFN}")
        local r = c:get({{"Resources", "Bucket", "Ref"}})
        local b = c:get({{"Resources", "Bucket", "Blob"}})
        local s = c:get({{"Resources", "Bucket", "Name"}})
        return table.concat({{
          typeof(r), r:kind(), r:tag(), tostring(r:value()), tostring(r:is_tagged()), tostring(r:is_string()),
          typeof(b), tostring(b:is_binary()), b:bytes(), b:parse(), b:tag(),
          s:tag(), s:value():parse(),
        }}, " ")"#
    ));
    assert_eq!(
        out,
        "yaml.tagged tagged !Ref Other true false yaml.binary true hi aGk= !!binary !Sub b-${Env}"
    );
}

#[test]
fn parse_follows_the_tags_option_and_drops_the_tag_when_asked() {
    let out = run(&format!(
        r#"
        local strip = yaml.edit("{CFN}", {{tags = "strip"}})
        local c = yaml.edit("{CFN}")
        local ok, e = pcall(function() return c:parse({{"Resources", "Bucket", "Ref"}}) end)
        return strip:parse({{"Resources", "Bucket", "Ref"}}) .. " " .. strip:get({{"Resources", "Bucket", "Ref"}}):parse()
          .. " " .. tostring(ok) .. " " .. tostring(e):match("the tag [^\n]*")
          .. " " .. yaml.parse("a: !x 1", {{tags = "strip"}}).a"#
    ));
    assert_eq!(
        out,
        "Other Other false the tag !Ref has no Luau form at `Resources.Bucket.Ref` (the option `tags = \"strip\"` drops the tag) 1"
    );
}

#[test]
fn a_map_with_non_string_keys_is_a_yaml_map() {
    let out = run(&format!(
        r#"
        local c = yaml.edit("{CFN}")
        local m = c:get({{"Resources", "Codes"}})
        local ks = {{}}
        for k, v in m do table.insert(ks, typeof(k) .. ":" .. tostring(k) .. "=" .. tostring(v)) end
        local p = c:parse({{"Resources", "Codes"}})
        return typeof(m) .. " " .. m:len() .. " " .. table.concat(ks, ",") .. " " .. tostring(m:get(yaml.int(200))) .. " " .. tostring(m:get("200")) .. " " .. p["200"]
        "#
    ));
    assert_eq!(
        out,
        "yaml.map 2 yaml.int:200=ok,yaml.int:404=nope ok nil ok"
    );
}

#[test]
fn typed_keys_are_typed_path_elements() {
    let out = run(&format!(
        r#"
        local c = yaml.edit("{CFN}")
        local codes = {{"Resources", "Codes"}}
        local function at(k) return {{"Resources", "Codes", k}} end
        c:set(at(yaml.int(200)), "changed")
        c:insert(codes, yaml.int(500), "boom")
        c:rename_key(at(yaml.int(404)), yaml.int(405))
        local out = {{c:parse(at(yaml.int(200))), tostring(c:has(at(yaml.int(404)))), tostring(c:parse(at(1))), tostring(c:parse(at(yaml.int(500))))}}
        c:remove(at(yaml.int(405)))
        return table.concat(out, ",") .. "|" .. c:to_string()"#
    ));
    assert!(out.starts_with("changed,false,changed,boom|"), "{out}");
    assert!(
        out.contains("  Codes:\n    200: changed\n    500: boom\n"),
        "{out}"
    );

    let e = run(&format!(
        r#"local c = yaml.edit("{CFN}") return c:parse({{"Resources", "Codes", "200"}})"#
    ));
    assert!(
        e.contains("no string key \"200\"") && e.contains("yaml.int(200)"),
        "{e}"
    );
    let e = run(r#"return yaml.edit("a: 1"):parse({{key = 1}})"#);
    assert!(e.contains("is gone"), "{e}");
    let e = run(r#"return yaml.edit("a: 1"):parse({yaml.seq{1}})"#);
    assert!(e.contains("by its position"), "{e}");
}

#[test]
fn values_read_with_get_round_trip_through_set() {
    let out = run(&format!(
        r#"
        local c = yaml.edit("{CFN}")
        c:set({{"Copy"}}, c:get({{"Resources"}}))
        c:set({{"Big"}}, yaml.int("123456789012345678901"))
        c:set({{"Big2"}}, c:get({{"Big"}}))
        local d = yaml.edit(c:to_string())
        return tostring(d:get({{"Copy"}}) == d:get({{"Resources"}})) .. " " .. tostring(d:get({{"Big2"}}))
          .. " " .. d:get({{"Copy", "Bucket", "Ref"}}):tag() .. " " .. tostring(d:get({{"Copy", "Codes"}}) == c:get({{"Resources", "Codes"}}))"#
    ));
    assert_eq!(out, "true 123456789012345678901 !Ref true");
}

#[test]
fn constructors_validate_at_construction() {
    for (src, want) in [
        (r#"yaml.tagged("Ref", 1)"#, "is not a tag"),
        (r#"yaml.tagged("!", 1)"#, "`!` alone"),
        (r#"yaml.tagged("!a b", 1)"#, "cannot be in a tag"),
        (r#"yaml.tagged("!!int", 1)"#, "Core schema"),
        (
            r#"yaml.tagged("!a", yaml.tagged("!b", 1))"#,
            "tagged already",
        ),
        (r#"yaml.tagged("!!binary", "***")"#, "not base64"),
        (r#"yaml.tagged("!a")"#, "the value is missing"),
        (r#"yaml.int("1.5")"#, "not an integer"),
        (r#"yaml.int(1.5)"#, "not an integer"),
        (r#"yaml.int({})"#, "expected an integer"),
        (r#"yaml.bool(1)"#, "expected a boolean"),
        (r#"yaml.binary(1)"#, "expected the bytes"),
        (r#"yaml.map{{1, 2}, {1, 3}}"#, "same key"),
        (r#"yaml.map{{1}}"#, "must be a pair"),
        (r#"yaml.map{1}"#, "must be a pair"),
        (r#"yaml.seq{a = 1}"#, "expected a list"),
        (
            r#"yaml.seq{toml.date("2024-01-02")}"#,
            "a toml.date cannot be written to yaml",
        ),
    ] {
        let out = run(&format!(
            "local ok, e = pcall(function() return {src} end) return tostring(e)"
        ));
        assert!(out.contains(want), "{src}: {out}");
    }
    let out = run(r#"return table.concat({
        typeof(yaml.tagged("!!set", yaml.map{{"a", null}})), typeof(yaml.tagged("!!binary", "aGk=")),
        yaml.tagged("tag:example.com,2000:x", 1):tag(), yaml.tagged("!<!x>", 1):tag(),
        typeof(yaml.float(1.5)), typeof(yaml.bool(true)), typeof(yaml.null()), typeof(yaml.seq{}), typeof(yaml.map{}),
        tostring(yaml.int("007")), tostring(yaml.int("-0")), tostring(yaml.int(5) == yaml.int("5")),
      }, " ")"#);
    assert_eq!(
        out,
        "yaml.tagged yaml.binary !<tag:example.com,2000:x> !x yaml.float yaml.bool yaml.null yaml.seq yaml.map 7 0 true"
    );
}

#[test]
fn constructed_values_write_and_equal_what_is_read() {
    let out = run(r#"
        local c = yaml.edit("a: !Ref t\nb: !!binary aGk=\nm: {1: x}\ns: [1, 2]\n")
        local same = {
          c:get({"a"}) == yaml.tagged("!Ref", "t"),
          c:get({"b"}) == yaml.binary("hi"),
          c:get({"m"}) == yaml.map{{yaml.int(1), "x"}},
          c:get({"s"}) == yaml.seq{1, 2},
          yaml.map{{"a", 1}} == yaml.map{{"a", 1}},
        }
        local t = {}
        for i, v in same do table.insert(t, tostring(v)) end
        return table.concat(t, " ")"#);
    assert_eq!(out, "true true true true true");
    let out = run(r#"
        local text = yaml.to_string({
          ref = yaml.tagged("!Ref", "t"), bin = yaml.binary("hi"),
          m = yaml.map{{yaml.int(200), "ok"}, {yaml.bool(true), "y"}, {yaml.null(), "n"}, {yaml.float(1.5), "f"}, {"s", "x"}},
        })
        local back = yaml.edit(text)
        return text .. "|" .. tostring(back:get({"m"}):len()) .. back:get({"ref"}):tag()"#);
    assert!(
        out.contains("ref: !Ref t\n") && out.contains("bin: !!binary aGk=\n"),
        "{out}"
    );
    assert!(
        out.contains("\n  200: ok\n")
            && out.contains("\n  true: 'y'\n")
            && out.contains("\n  null: 'n'\n"),
        "{out}"
    );
    assert!(out.ends_with("|5!Ref"), "{out}");
}

#[test]
fn a_complex_key_is_read_and_written_and_reached_by_position() {
    let out = run(r#"
        local c = yaml.edit("? [a, b]\n: 1\nx: 2\n")
        local m = c:get({})
        local k
        for key, v in m do k = key break end
        local back = yaml.edit(yaml.to_string(yaml.map{{yaml.seq{"a", "b"}, 1}, {"x", 2}}))
        return typeof(m) .. " " .. typeof(k) .. " " .. tostring(c:parse({1})) .. " " .. tostring(back:get({}) == m)"#);
    assert_eq!(out, "yaml.map yaml.seq 1 true");
}

#[test]
fn layout_hints_mutate_in_place_and_are_ignored_by_equality() {
    let out = run(r#"
        local s = yaml.seq{1, 2}
        local same = s:flow()
        local eq = (s == same) and (yaml.seq{1, 2}:flow() == yaml.seq{1, 2}:block())
        local c = yaml.edit("a: 1\n")
        c:set({"f"}, yaml.seq{1, yaml.map{{"k", yaml.seq{2}}}:flow()}:block())
        c:set({"g"}, {1, 2})
        c:set({"h"}, yaml.map{{"k", "v"}}:flow())
        c:set({"q"}, yaml.string("x"):single())
        c:set({"l"}, yaml.string("one\ntwo\n"):literal())
        return tostring(eq) .. "|" .. c:to_string() .. "|" .. tostring(c:style({"f"})) .. tostring(c:style({"h"}))"#);
    assert_eq!(
        out,
        "true|a: 1\nf:\n  - 1\n  - {k: [2]}\ng:\n  - 1\n  - 2\nh: {k: v}\nq: 'x'\nl: |\n  one\n  two\n|blockflow"
    );
}

#[test]
fn impossible_layouts_fail_naming_the_path() {
    for (src, want) in [
        (
            r#"c:set({"a"}, yaml.seq{yaml.string("a\nb"):literal()}:flow())"#,
            "`a[1]`: literal was asked inside a flow",
        ),
        (
            r#"c:set({"a"}, yaml.map{{"k", yaml.seq{1}:block()}}:flow())"#,
            "block was asked inside a flow",
        ),
        (
            r#"c:set({"a"}, yaml.string("1"):plain())"#,
            "cannot be written plain",
        ),
        (r#"c:set({"a"}, {yaml.string("x"):literal(), "y"})"#, "ok"),
        (r#"yaml.int(1):flow()"#, "applies to a seq or a map"),
        (r#"yaml.seq{}:literal()"#, "applies to a string"),
    ] {
        let out = run(&format!(
            r#"local c = yaml.edit("a: 1\n") local ok, e = pcall(function() {src} end) return tostring(ok) .. " " .. tostring(e)"#
        ));
        if want == "ok" {
            assert!(out.starts_with("true"), "{src}: {out}");
        } else {
            assert!(
                out.starts_with("false") && out.contains(want),
                "{src}: {out}"
            );
        }
    }

    let out = run(
        r#"local c = yaml.edit("a: 1\n") pcall(function() c:set({"b"}, yaml.string("1"):plain()) end) return c:to_string()"#,
    );
    assert_eq!(out, "a: 1\n");

    let out = run(
        r#"local c = yaml.edit("a: [1]\n") local ok, e = pcall(function() c:insert({"a"}, nil, yaml.string("a\nb"):literal()) end) return tostring(ok)"#,
    );
    assert_eq!(out, "false");
}

#[test]
fn hints_are_ignored_by_other_formats_and_to_string_honours_them() {
    let out = run(
        r#"return json.to_string({a = yaml.seq{1}:flow(), b = yaml.string("x"):literal()}) .. toml.to_string({a = yaml.string("x"):double()})"#,
    );
    assert_eq!(out, "{\"a\":[1],\"b\":\"x\"}a = \"x\"\n");
    let out = run(
        r#"return yaml.to_string({a = yaml.seq{1, 2}:flow(), b = yaml.seq{3}}) .. yaml.to_string({yaml.map{{"k", 1}}:flow(), 2}, {documents = true})"#,
    );
    assert_eq!(out, "a: [1, 2]\nb:\n  - 3\n{k: 1}\n---\n2\n");
}

#[test]
fn yaml_kinds_cannot_be_written_to_other_formats_and_toml_dates_not_to_yaml() {
    let out = run(r#"
        local y = yaml.edit("t: !Ref x\nb: !!binary aGk=\nm: {1: a}\nn:\n  - !Sub y\n")
        local res = {}
        for _, f in {{"json", json}, {"toml", toml}, {"hcl", hcl}} do
          for _, p in {{"t"}, {"b"}, {"m"}, {"n"}} do
            local ok, e = pcall(function() return f[2].to_string({v = y:get(p)}) end)
            table.insert(res, f[1] .. ":" .. tostring(e):match("serialize error[^\n]*"))
          end
        end
        return table.concat(res, "\n")"#);
    assert!(
        out.contains("json:serialize error at `v`: a yaml.tagged cannot be written to json"),
        "{out}"
    );
    assert!(
        out.contains("toml:serialize error at `v`: a yaml.binary cannot be written to toml"),
        "{out}"
    );
    assert!(out.contains("hcl:serialize error at `v`: a yaml.map with keys that are not strings cannot be written to hcl"), "{out}");
    assert!(
        out.contains("at `v[1]`: a yaml.tagged cannot be written to json"),
        "{out}"
    );
    let out = run(
        r#"return tostring(pcall(function() return yaml.to_string({d = toml.date("2024-01-02")}) end))"#,
    );
    assert_eq!(out, "false");
    let out = run(
        r#"local ok, e = pcall(function() return yaml.edit("a: 1"):set({"a"}, toml.edit("d = 2024-01-02"):get({"d"})) end) return tostring(e)"#,
    );
    assert!(
        out.contains("a toml.date cannot be written to yaml"),
        "{out}"
    );

    let out = run(r#"local y = yaml.edit("m: {1: a}\n") return json.to_string(y:parse({"m"}))"#);
    assert_eq!(out, "{\"1\":\"a\"}");
}

#[test]
fn parse_of_typed_keys_stringifies_and_settles_collisions() {
    let out = run(r#"
        local c = yaml.edit("1: a\n\"1\": b\n")
        local ok, e = pcall(function() return c:parse({}) end)
        local last = yaml.edit("1: a\n\"1\": b\n", {duplicate_keys = "last"}):parse({})["1"]
        local first = yaml.edit("1: a\n\"1\": b\n", {duplicate_keys = "first"}):parse({})["1"]
        return tostring(ok) .. " " .. tostring(e):match("key \"1\" occurs twice[^\n]*") .. " " .. last .. first .. c:get({}):len()"#);
    assert!(
        out.starts_with("false key \"1\" occurs twice once the keys are strings"),
        "{out}"
    );
    assert!(out.ends_with("ba2"), "{out}");
}

#[test]
fn only_a_key_that_occurs_twice_stays_unsupported() {
    let out = run(r#"
        local c = yaml.edit("m:\n  a: 1\n  a: 2\ntag: !x 1\n")
        local d = c:get({"m"})
        return typeof(d) .. " " .. typeof(c:get({"tag"})) .. " " .. tostring(pcall(function() return d:parse() end))
          .. " " .. typeof(yaml.edit("m:\n  a: 1\n  a: 2\n", {duplicate_keys = "last"}):get({"m"}))"#);
    assert_eq!(out, "yaml.unsupported yaml.tagged false yaml.map");
}

#[test]
fn every_value_method_is_false_or_nil_for_the_yaml_kinds() {
    let out = run(r#"
        local c = yaml.edit("t: !Ref x\nb: !!binary aGk=\nm: {1: a}\n")
        local t, b, m = c:get({"t"}), c:get({"b"}), c:get({"m"})
        local names = {"null","bool","int","float","number","string","seq","date","time","datetime","expr"}
        local bad = {}
        for _, v in {t, b} do
          for _, n in names do if v["is_" .. n](v) then table.insert(bad, n) end end
          if v:as_string() ~= nil or v:as_map() ~= nil or v:len() ~= nil or v:keys() ~= nil or v:get("x") ~= nil then table.insert(bad, "as") end
        end
        return table.concat(bad, ",") .. "|" .. tostring(m:is_map()) .. tostring(m:as_map()) .. tostring(t:is_binary()) .. tostring(b:is_tagged()) .. tostring(m:kind())"#);
    assert_eq!(out, "|truenilfalsefalsemap");
}
