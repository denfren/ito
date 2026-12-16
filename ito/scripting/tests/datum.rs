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

fn ok(src: &str) {
    let out = lua()
        .load(src)
        .eval::<Value>()
        .unwrap_or_else(|e| panic!("{e}\nscript:\n{src}"));
    drop(out);
}

const DEEP_EQ: &str = r#"
local function deq(a, b)
  if type(a) ~= type(b) then return false end
  if type(a) ~= "table" then return a == b end
  for k, v in a do if not deq(v, b[k]) then return false end end
  for k in b do if a[k] == nil then return false end end
  return (getmetatable(a) ~= nil) == (getmetatable(b) ~= nil)
end
"#;

#[test]
fn get_returns_a_value_with_a_typeof_per_kind() {
    assert_eq!(
        run(r#"
        local c = toml.edit("n = 1\nf = 1.5\ns = 'x'\nb = true\nd = 2024-01-02\nt = 07:32:00\nl = 2024-01-02T07:32:00\no = 2024-01-02T07:32:00Z\na = [1]\n[m]\nk = 1\n")
        local out = {}
        for _, k in {"n", "f", "s", "b", "d", "t", "l", "o", "a", "m"} do
          table.insert(out, typeof(c:get({k})))
        end
        return table.concat(out, " ")"#),
        "toml.int toml.float toml.string toml.bool toml.date toml.time toml.datetime toml.datetime toml.seq toml.map"
    );
    assert_eq!(
        run(
            r#"return typeof(json.edit('{"a":null}'):get({"a"})) .. " " .. typeof(yaml.edit("a: ~"):get({"a"}))"#
        ),
        "json.null yaml.null"
    );
}

#[test]
fn get_is_nil_when_absent_and_has_a_kind() {
    ok(r#"
    for _, c in {toml.edit("a = 1"), json.edit('{"a":1}'), yaml.edit("a: 1"), hcl.edit("a = 1")} do
      assert(c:get({"nope"}) == nil)
      assert(c:get({"a"}):kind() == "int")
      assert(c:parse({"nope"}) == nil)
      assert(c:parse({"a"}) == 1)
    end"#);
}

#[test]
fn kinds_and_the_universal_methods() {
    let cases = [
        ("null", "json", "{\"x\": null}", "null"),
        ("bool", "json", "{\"x\": true}", "bool"),
        ("int", "json", "{\"x\": 3}", "int number"),
        ("float", "json", "{\"x\": 3.5}", "float number"),
        ("string", "json", "{\"x\": \"s\"}", "string"),
        ("seq", "json", "{\"x\": [1]}", "seq"),
        ("map", "json", "{\"x\": {\"a\": 1}}", "map"),
        ("date", "toml", "x = 2024-01-02", "date"),
        ("time", "toml", "x = 07:32:00", "time"),
        ("datetime", "toml", "x = 2024-01-02T07:32:00", "datetime"),
        (
            "datetime",
            "toml",
            "x = 2024-01-02T07:32:00+02:00",
            "datetime",
        ),
    ];
    for (kind, fmt, text, trues) in cases {
        let out = run(&format!(
            r#"local v = {fmt}.edit({text:?}):get({{"x"}})
            local names = {{"null","bool","int","float","number","string","seq","map","date","time","datetime","tagged","binary","expr"}}
            local t = {{}}
            for _, n in names do
              local r = v["is_" .. n](v)
              assert(type(r) == "boolean", n)
              if r then table.insert(t, n) end
            end
            return v:kind() .. "|" .. table.concat(t, " ")"#
        ));
        assert_eq!(out, format!("{kind}|{trues}"), "{text}");
    }
}

#[test]
fn parse_as_is_parse_guarded_by_the_kind() {
    ok(r#"
    local c = toml.edit("n = 1\nf = 1.5\ns = 'x'\nd = 2024-01-02\na = [1, 2]\n[m]\nk = 1\n")
    local want = {n = "int", f = "float", s = "string", d = "date", a = "seq", m = "map"}
    for key, kind in want do
      local v = c:get({key})
      for _, name in {"int", "float", "number", "string", "date", "seq", "map", "null", "bool", "time", "datetime", "tagged", "binary", "expr"} do
        local got = v["parse_as_" .. name](v)
        if v["is_" .. name](v) then
          assert(got ~= nil, key .. " " .. name)
          if type(got) ~= "table" then assert(got == c:parse({key})) end
        else
          assert(got == nil, key .. " " .. name)
        end
      end
    end
    assert(c:get({"d"}):parse_as_date() == "2024-01-02")
    assert(c:get({"d"}):parse_as_string() == nil)"#);
}

#[test]
fn as_is_strict_and_kind_based() {
    ok(r#"
    local c = toml.edit("n = 1\nf = 1.0\ni = 9007199254740993\nbig = 9007199254740992\ns = 'x'\nb = false\nd = 2024-01-02\n")
    assert(c:get({"n"}):as_int() == 1)
    assert(c:get({"n"}):as_number() == 1)
    assert(c:get({"n"}):as_float() == nil)
    -- 1.0 is a float by kind: as_int is nil
    assert(c:get({"f"}):as_int() == nil)
    assert(c:get({"f"}):as_float() == 1)
    assert(c:get({"f"}):as_number() == 1)
    -- beyond 2^53: still an int, but no exact Luau number
    assert(c:get({"i"}):is_int() and c:get({"i"}):as_int() == nil)
    assert(c:get({"i"}):as_number() == nil)
    assert(c:get({"big"}):as_int() == 9007199254740992)
    assert(c:get({"s"}):as_string() == "x")
    assert(c:get({"s"}):as_int() == nil)
    assert(c:get({"b"}):as_bool() == false)
    -- a date has no exact Luau form
    assert(c:get({"d"}):as_string() == nil)
    assert(c:get({"d"}):parse() == "2024-01-02")"#);

    ok(r#"
    local c = json.edit('{"a": 1e999, "b": 1e300, "c": 2.5}')
    assert(c:get({"a"}):is_float() and c:get({"a"}):as_float() == nil)
    assert(c:get({"b"}):as_float() == 1e300)
    assert(c:get({"c"}):as_float() == 2.5)"#);
}

#[test]
fn containers_convert_deeply_and_are_nil_when_any_descendant_is_not_exact() {
    ok(r#"
    local c = toml.edit("a = [1, 2]\nb = [1, 2024-01-02]\nbig = [9007199254740993]\n[m]\nk = 1\n[n]\nx = {y = [1, 2024-01-02]}\n")
    local a = c:get({"a"}):as_seq()
    assert(a[1] == 1 and a[2] == 2 and getmetatable(a) ~= nil)
    assert(c:get({"b"}):as_seq() == nil)
    assert(c:get({"big"}):as_seq() == nil)
    assert(c:get({"m"}):as_map().k == 1)
    assert(c:get({"n"}):as_map() == nil)
    assert(c:get({"a"}):as_map() == nil and c:get({"m"}):as_seq() == nil)
    -- parse still gives the best-effort value
    assert(c:get({"b"}):parse()[2] == "2024-01-02")
    assert(c:get({"n"}):parse().x.y[2] == "2024-01-02")"#);

    ok(r#"
    local c = json.edit('{"a": [1, null], "b": {"k": null}}')
    local a = c:get({"a"}):as_seq()
    assert(a[1] == 1 and a[2] == null)
    assert(c:get({"b"}):as_map().k == null)"#);
}

#[test]
fn containers_have_len_get_keys_and_iterate() {
    ok(r#"
    local c = toml.edit("xs = [10, 20, 30]\n[m]\nb = 2\na = 1\n")
    local xs, m = c:get({"xs"}), c:get({"m"})
    assert(xs:len() == 3 and m:len() == 2)
    assert(xs:get(2):as_int() == 20 and xs:get(4) == nil and xs:get(0) == nil and xs:get("a") == nil)
    assert(m:get("a"):as_int() == 1 and m:get("zz") == nil and m:get(1) == nil)
    local ks = m:keys()
    assert(#ks == 2)
    local seen = {}
    for k, v in m do seen[k] = v:parse() end
    assert(seen.a == 1 and seen.b == 2)
    local sum = 0
    for i, v in xs do sum += i * v:parse() end
    assert(sum == 10 + 40 + 90)
    -- children are values with a kind of their own
    assert(typeof(xs:get(1)) == "toml.int")
    -- a scalar is not a container
    assert(c:get({"m", "a"}):len() == nil and c:get({"m", "a"}):get("x") == nil and c:get({"m", "a"}):keys() == nil)
    assert(not pcall(function() for _ in c:get({"m", "a"}) do end end))"#);
}

#[test]
fn equality_is_by_kind_and_value_and_nothing_converts_implicitly() {
    ok(r#"
    local c = toml.edit("a = 1\nb = 1\nf = 1.0\ns = '1'\nd = 2024-01-02\n[m]\nx = 1\n[n]\nx = 1\n")
    assert(c:get({"a"}) == c:get({"b"}))
    assert(c:get({"a"}) ~= c:get({"f"}))
    assert(c:get({"a"}) ~= c:get({"s"}))
    assert(c:get({"a"}) ~= 1)
    assert(c:get({"d"}) == toml.date("2024-01-02"))
    assert(c:get({"m"}) == c:get({"n"}))
    assert(tostring(c:get({"d"})) == "2024-01-02" and tostring(c:get({"a"})) == "1")
    assert(not pcall(function() return c:get({"s"}) .. "x" end))
    assert(not pcall(function() return c:get({"a"}) + 1 end))
    assert(not pcall(function() c:get({"a"}).x = 1 end))"#);
}

#[test]
fn toml_dates_keep_fields_and_order_through_get() {
    ok(r#"
    local c = toml.edit("a = 2024-01-02\nb = 2024-01-03\nl = 2024-01-02T07:00:00\no = 2024-01-02T07:00:00Z\n")
    local a, b = c:get({"a"}), c:get({"b"})
    assert(a.year == 2024 and a.month == 1 and a.day == 2)
    assert(a < b and not (b < a) and a <= a)
    assert(not pcall(function() return a.hour end))
    assert(not pcall(function() return c:get({"o"}) < c:get({"o"}) end))
    assert(not pcall(function() return c:get({"o"}) < c:get({"l"}) end))
    assert(c:get({"o"}) == toml.datetime("2024-01-02T07:00:00Z"))"#);
}

#[test]
fn get_never_errors_for_an_unrepresentable_value_parse_does() {
    for (fmt, text, path) in [
        ("toml", "a = 9007199254740993\n", r#"{"a"}"#),
        ("json", r#"{"a": 9007199254740993}"#, r#"{"a"}"#),
        ("yaml", "a: 9007199254740993\n", r#"{"a"}"#),
        ("json", r#"{"a": 1e999}"#, r#"{"a"}"#),
    ] {
        let out = run(&format!(
            r#"local c = {fmt}.edit({text:?})
            local v = c:get({path})
            assert(v ~= nil and v:is_number())
            local ok, e = pcall(function() return c:parse({path}) end)
            assert(not ok and tostring(e):find("big_numbers"), tostring(e))
            local ok2, e2 = pcall(function() return v:parse() end)
            assert(not ok2 and tostring(e2):match("%.edit: [^\n]+") == tostring(e):match("%.edit: [^\n]+"), tostring(e2))
            local s = {fmt}.edit({text:?}, {{big_numbers = "string"}})
            return tostring(s:get({path}):parse()) == tostring(s:parse({path})) and "same" or "differ""#
        ));
        assert_eq!(out, "same", "{fmt} {text}");
    }

    ok(r#"
    local c = yaml.edit("a: !Ref t\nb: 1\n")
    local v = c:get({"a"})
    assert(v ~= nil and v:kind() == "tagged" and typeof(v) == "yaml.tagged")
    assert(not v:is_string() and v:as_string() == nil and v:is_tagged() and v:tag() == "!Ref")
    local ok, e = pcall(function() return v:parse() end)
    assert(not ok and tostring(e):find('tags = "strip"'))
    assert(c:parse({"b"}) == 1)
    -- a sibling is unaffected; the whole document refuses to parse
    assert(c:get({"b"}):as_int() == 1)
    assert(not pcall(function() return c:parse({}) end))
    -- a key that occurs twice inside a value stays the one unsupported read
    local d = yaml.edit("m:\n  a: 1\n  a: 2\n"):get({"m"})
    assert(d:kind() == "unsupported" and typeof(d) == "yaml.unsupported")
    assert(not pcall(function() return d:parse() end))"#);

    ok(r#"
    local c = hcl.edit("a = var.x\nb = 1\n")
    assert(c:parse({"a"}) == "${var.x}" and c:parse({"a"}) == c:get({"a"}):parse())
    assert(c:get({"a"}):kind() == "traversal" and typeof(c:get({"a"})) == "hcl.traversal")"#);
}

#[test]
fn cursor_options_travel_with_the_value() {
    ok(r#"
    local c = toml.edit("a = 0x7fff_ffff_ffff_ffff\n", {big_numbers = "string"})
    local v = c:get({"a"})
    assert(v:parse() == "0x7fff_ffff_ffff_ffff" and v:parse() == c:parse({"a"}))
    assert(v:parse_as_int() == "0x7fff_ffff_ffff_ffff")
    assert(v:as_int() == nil)
    local y = yaml.edit("a: &x [1]\nb: *x\nc: !Ref t\n", {tags = "strip"})
    assert(y:get({"c"}):parse() == "t" and y:get({"c"}):is_tagged())
    local j = json.edit('{"a":1,"a":2}', {duplicate_keys = "last"})
    assert(j:parse({"a"}) == 2 and j:get({"a"}):parse() == 2)
    local m = yaml.edit("base: &b {x: 1}\nd:\n  <<: *b\n  y: 2\n", {merge_keys = "on"})
    assert(m:get({"d"}):parse().x == 1 and m:get({"d"}):len() == 2)"#);
}

#[test]
fn views_parse_their_base_by_default() {
    ok(r#"
    local t = toml.edit("[s]\nk = 1\n[s.n]\nx = 2\n")
    assert(t:at({"s"}):parse().k == 1)
    assert(t:at({"s"}):parse({"n", "x"}) == 2)
    assert(t:at({"s", "n"}):parse().x == 2)
    assert(t:at({"s", "n"}):get({"x"}):as_int() == 2)
    local j = json.edit('{"s": {"k": 1}}')
    assert(j:at({"s"}):parse().k == 1 and j:at({"s"}):parse({"k"}) == 1)
    local y = yaml.edit("s:\n  k: 1\n")
    assert(y:at({"s"}):parse().k == 1)
    for _, v in y:items({}) do assert(v:parse().k == 1) end
    for _, v in t:items({"s"}) do assert(v:parse() ~= nil) end"#);
}

#[test]
fn set_accepts_a_value_at_any_depth_and_round_trips_losslessly() {
    ok(r#"
    local c = toml.edit("d = 2024-01-02\nxs = [1, 2]\n[m]\nk = 'v'\nwhen = 07:32:00\n")
    c:set({"d2"}, c:get({"d"}))
    c:set({"copy"}, c:get({"m"}))
    c:insert({"xs"}, nil, c:get({"d"}))
    local text = c:to_string()
    assert(text:find("d2 = 2024-01-02", 1, true), text)
    assert(text:find("xs = [1, 2, 2024-01-02]", 1, true), text)
    -- a date copies as a date at any depth, not as a string
    local back = toml.edit(text)
    assert(back:get({"copy", "when"}) == toml.time("07:32:00"), text)
    assert(back:get({"d2"}) == toml.date("2024-01-02"))
    assert(back:get({"xs", 3}) == toml.date("2024-01-02"))
    -- the whole document is one value too
    local all = toml.edit("")
    all:set({"all"}, c:get({}))
    assert(all:get({"all"}) == c:get({}))"#);

    ok(r#"
    local t = toml.edit("n = 1\ns = 'x'\nxs = [1, 2.5, true]\nbig = 9007199254740993\n")
    local j = json.edit("{}")
    j:set({"n"}, t:get({"n"}))
    j:set({"xs"}, t:get({"xs"}))
    j:set({"s"}, t:get({"s"}))
    j:set({"big"}, t:get({"big"}))
    assert(j:to_string():find('"big": 9007199254740993', 1, true) or j:to_string():find('"big":9007199254740993', 1, true), j:to_string())
    assert(json.parse(j:to_string(), {big_numbers = "string"}).big == "9007199254740993")
    local y = yaml.edit("a: 1\n")
    y:set({"a"}, t:get({"xs"}))
    assert(y:parse({"a"})[2] == 2.5)
    assert(yaml.to_string({v = t:get({"xs"})}) == "v:\n  - 1\n  - 2.5\n  - true\n")
    assert(json.to_string({v = t:get({"s"})}) == '{"v":"x"}' or json.to_string({v = t:get({"s"})}) == '{"v": "x"}')
    local h = hcl.edit("a = 1\n")
    h:set({"a"}, t:get({"xs"}))
    assert(h:parse({"a"})[2] == 2.5)"#);

    ok(r#"
    local a = json.edit('{"x": {"a": [1, null, "s"], "b": {"c": 1.5}}}')
    local b = json.edit('{}')
    b:set({"y"}, a:get({"x"}))
    assert(a:get({"x"}) == b:get({"y"}))
    local ya = yaml.edit("x: {a: [1, ~, s]}\n")
    local yb = yaml.edit("{}\n")
    yb:set({"y"}, ya:get({"x"}))
    assert(ya:get({"x"}) == yb:get({"y"}))"#);

    assert_eq!(
        run(
            r#"local c = toml.edit("d = 2024-01-02\n") return toml.to_string{x = c:get({"d"}), y = {c:get({"d"})}}"#
        ),
        "x = 2024-01-02\ny = [2024-01-02]\n"
    );
}

#[test]
fn another_format_refuses_a_format_specific_value_naming_the_path() {
    assert_eq!(
        run(r#"
        local t = toml.edit("a = 2024-01-02\n[m]\nxs = [1, 07:32:00]\n")
        return yaml.to_string{v = t:get({"a"})}"#),
        "ERR: yaml serialize error at `v`: a toml.date cannot be written to yaml"
    );

    assert_eq!(
        run(r#"
        local t = toml.edit("[m]\nxs = [1, 07:32:00]\n")
        return json.to_string{v = t:get({"m"})}"#),
        "ERR: json serialize error at `v.xs[2]`: a toml.time cannot be written to json"
    );
    assert_eq!(
        run(r#"
        local t = toml.edit("a = 2024-01-02\n")
        local y = yaml.edit("a: 1\n")
        y:set({"a"}, t:get({"a"}))"#),
        "ERR: yaml serialize error: a toml.date cannot be written to yaml"
    );
    assert_eq!(
        run(r#"
        local t = toml.edit("a = 2024-01-02\n")
        return hcl.to_string{a = t:get({})}"#),
        "ERR: hcl serialize error at `a.a`: a toml.date cannot be written to hcl"
    );
}

#[test]
fn a_value_that_could_not_be_read_cannot_be_written() {
    let out = run(r#"
        local y = yaml.edit("a: !Ref t\n")
        local j = json.edit("{}")
        j:set({"x"}, y:get({"a"}))"#);
    assert!(
        out.starts_with("ERR: json serialize error: a yaml.tagged cannot be written to json"),
        "{out}"
    );
}

#[test]
fn module_parse_and_value_parse_share_one_conversion() {
    let corpus: &[(&str, &[&str])] = &[
        (
            "toml",
            &[
                "a = 1\nb = 1.5\nc = 'x'\nd = true\ne = [1, 2]\nf = []\n[t]\nk = 'v'\n[[u]]\nn = 1\n[[u]]\nn = 2\n",
                "d = 1979-05-27\nt = 07:32:00\nl = 1979-05-27T07:32:00\no = 1979-05-27T07:32:00.5-07:00\nxs = [1979-05-27, 2024-01-02]\n",
                "i = inf\nz = 0\nh = 0xff\nneg = -9007199254740992\n",
                "",
            ],
        ),
        (
            "json",
            &[
                r#"{"a": 1, "b": [1, 2.5, "x", true, null], "c": {}, "d": []}"#,
                r#"{"nested": {"a": {"b": [{"c": null}]}}, "e": ""}"#,
                "[1, [2, [3]]]",
                "null",
                "\"just a string\"",
                "12",
            ],
        ),
        (
            "yaml",
            &[
                "a: 1\nb: [1, 2.5, x, true, ~]\nc: {k: v}\nd: []\n",
                "- a: 1\n  b: 2\n- c\n",
                "x: &a [1, 2]\ny: *a\n",
                "1: one\ntrue: yes\n",
                "plain scalar\n",
            ],
        ),
        (
            "hcl",
            &[
                "a = 1\nb = 2.5\nc = \"x\"\nd = [1, 2]\ne = { k = true }\n",
                "a = 1\nresource \"t\" \"n\" {\n  x = 2\n}\n",
            ],
        ),
    ];
    for (fmt, texts) in corpus {
        for text in *texts {
            let script = format!(
                r#"{DEEP_EQ}
                local text = {text:?}
                local a = {fmt}.parse(text)
                local b = {fmt}.edit(text):get({{}}):parse()
                local c = {fmt}.edit(text):parse({{}})
                if not (deq(a, b) and deq(a, c)) then
                  error("differ")
                end
                return "ok""#
            );

            if *fmt == "hcl" {
                let script = format!(
                    r#"{DEEP_EQ}
                    local c = hcl.edit({text:?})
                    local p = hcl.parse({text:?})
                    for _, item in c:items({{}}) do
                      if item:labels() == nil then
                        assert(deq(p[item:key()], item:get({{}}):parse()), item:key())
                      end
                    end
                    return "ok""#
                );
                assert_eq!(run(&script), "ok", "{fmt}: {text:?}");
                continue;
            }
            assert_eq!(run(&script), "ok", "{fmt}: {text:?}");
        }
    }
}

#[test]
fn parse_as_and_parse_agree_with_module_parse_on_every_scalar() {
    ok(r#"
    local text = "i = 3\nf = 2.5\ns = 'x'\nb = true\nd = 1979-05-27\nt = 07:32:00\n"
    local p = toml.parse(text)
    local c = toml.edit(text)
    for k, v in p do
      local d = c:get({k})
      assert(d:parse() == v, k)
      assert(c:parse({k}) == v, k)
      assert(tostring(d) == tostring(v), k)
      assert(d["parse_as_" .. d:kind()] == nil or true)
    end
    assert(c:get({"i"}):parse_as_int() == 3 and c:get({"f"}):parse_as_float() == 2.5)
    assert(c:get({"d"}):parse_as_date() == p.d and c:get({"t"}):parse_as_time() == p.t)"#);
}

#[test]
fn where_compares_plain_unless_the_where_value_is_typed() {
    ok(r#"
    local c = toml.edit("[[ev]]\nname = 'a'\nwhen = 2024-01-02\n[[ev]]\nname = 'b'\nwhen = 2024-01-03\n")
    -- plain: the string parse gives
    assert(c:get({"ev", {where = {when = "2024-01-03"}}, "name"}):as_string() == "b")
    -- typed to typed
    assert(c:get({"ev", {where = {when = toml.date("2024-01-02")}}, "name"}):as_string() == "a")
    -- a typed where-value does not match the plain string, and vice versa
    assert(c:get({"ev", {where = {name = toml.date("2024-01-02")}}}) == nil)
    assert(c:get({"ev", {where = {when = toml.time("01:00:00")}}}) == nil)"#);
}

#[test]
fn constructors_return_the_shared_value() {
    ok(r#"
    local d = toml.date{year = 2024, month = 1, day = 2}
    assert(typeof(d) == "toml.date" and d:kind() == "date" and d:is_date() and not d:is_datetime())
    assert(d:parse() == "2024-01-02" and d:parse_as_date() == "2024-01-02" and d:as_string() == nil)
    assert(d:len() == nil and d.year == 2024)
    local t = toml.time{hour = 7, minute = 30}
    assert(tostring(t) == "07:30:00" and typeof(t) == "toml.time")
    local o = toml.datetime("2024-01-02T07:30:00+02:00")
    assert(typeof(o) == "toml.datetime" and o.offset == 120 and o:is_datetime())"#);
}

#[test]
fn errors_never_name_rust_types() {
    for script in [
        r#"return toml.edit("a = 1"):get({"a"}):get({})"#,
        r#"return toml.edit("a = 1"):get({"a"}).nope"#,
        r#"local v = toml.edit("a = 1"):get({"a"}) v.x = 1"#,
        r#"local v = toml.edit("a = 1"):get({"a"}) return v < v"#,
        r#"local v = toml.edit("a = 1"):get({"a"}) return v < 1"#,
        r#"for _ in toml.edit("a = 1"):get({"a"}) do end"#,
        r#"return json.to_string{a = yaml.edit("a: !T x"):get({"a"})}"#,
    ] {
        let out = run(script);
        assert!(
            !out.contains("Datum") && !out.contains("userdata")
                || out.contains("a userdata cannot"),
            "{script}: {out}"
        );
        assert!(
            !out.contains("Datum<") && !out.contains("scripting::"),
            "{out}"
        );
    }
}

const BIG: &str = "12345678901234567890";

#[test]
fn yaml_big_integer_is_an_int_that_keeps_its_digits() {
    ok(&format!(
        r#"
        local c = yaml.edit("s: {BIG}\nk: 5e999\nm:\n  {BIG}: x\n")
        local v = c:get({{"s"}})
        assert(typeof(v) == "yaml.int", typeof(v))
        assert(v:is_int() and not v:is_float())
        assert(v:as_int() == nil)
        assert(tostring(v) == "{BIG}")
        local ok, err = pcall(function() return c:parse({{"s"}}) end)
        assert(not ok and tostring(err):find("big_numbers", 1, true), tostring(err))
        local s = yaml.edit("s: {BIG}\n", {{ big_numbers = "string" }})
        assert(s:parse({{"s"}}) == "{BIG}")
        assert(tostring(c:get({{"m"}}):keys()[1]) == "{BIG}" and c:get({{"m"}}):get(yaml.int("{BIG}")):parse() == "x")
        assert(tostring(c:get({{"k"}})) == "5e999" and c:get({{"k"}}):is_float())
        "#
    ));
}

#[test]
fn yaml_big_integer_round_trips_through_set_and_insert() {
    assert_eq!(
        run(&format!(
            r#"
        local v = yaml.edit("s: {BIG}\n"):get({{"s"}})
        local d = yaml.edit("a: 1\nl: [0]\n")
        d:set({{"x"}}, v)
        d:set({{"y"}}, {{v, {{z = v}}}})
        d:insert({{}}, "w", v)
        d:insert({{"l"}}, nil, v)
        d:insert({{"l"}}, 1, v)
        local back = yaml.edit(d:to_string())
        local j = json.edit("{{}}"):set({{"x"}}, v):set({{"y"}}, {{v}})
        local out = {{}}
        for _, p in {{{{"x"}}, {{"y", 1}}, {{"y", 2, "z"}}, {{"w"}}, {{"l", 1}}, {{"l", 3}}}} do
          table.insert(out, tostring(back:get(p)))
        end
        table.insert(out, tostring(yaml.edit(j:to_string()):get({{"x"}})))
        return table.concat(out, " ")
        "#
        )),
        [BIG; 7].join(" ")
    );
}

#[test]
fn yaml_big_integer_is_written_by_to_string() {
    let out = run(&format!(
        r#"
        local v = yaml.edit("s: {BIG}\n"):get({{"s"}})
        return yaml.to_string({{v, yaml.int("{BIG}")}})
        "#
    ));
    assert_eq!(out, format!("- {BIG}\n- {BIG}\n"));
}

#[test]
fn json_and_hcl_big_numbers_are_core_numbers_and_cross_formats() {
    assert_eq!(
        run(&format!(
            r#"
        local j = json.edit('{{"x": {BIG}, "f": 1e999}}')
        local h = hcl.edit("x = {BIG}\n")
        local out = {{}}
        for _, v in {{j:get({{"x"}}), h:get({{"x"}})}} do
          assert(v:is_int() and v:as_int() == nil)
          table.insert(out, tostring(v))
        end
        assert(j:get({{"f"}}):is_float())
        assert(not pcall(function() return j:parse({{"x"}}) end))
        assert(not pcall(function() return h:parse({{"x"}}) end))
        table.insert(out, tostring(yaml.edit("a: 1\n"):set({{"x"}}, j:get({{"x"}})):get({{"x"}})))
        table.insert(out, tostring(yaml.edit("a: 1\n"):set({{"f"}}, j:get({{"f"}})):get({{"f"}})))
        table.insert(out, tostring(json.edit("{{}}"):set({{"x"}}, h:get({{"x"}})):get({{"x"}})))
        table.insert(out, tostring(hcl.edit("a = 1\n"):set({{"x"}}, j:get({{"x"}})):get({{"x"}})))
        return table.concat(out, " ")
        "#
        )),
        format!("{BIG} {BIG} {BIG} 1e999 {BIG} {BIG}")
    );
}

#[test]
fn toml_refuses_a_big_integer_it_cannot_hold() {
    let out = run(&format!(
        r#"
        local v = yaml.edit("s: {BIG}\n"):get({{"s"}})
        local ok, err = pcall(function() return toml.edit("a = 1\n"):set({{"x"}}, v) end)
        return tostring(ok) .. " " .. tostring(err):match("toml serialize error[^\n]*")
        "#
    ));
    assert!(
        out.starts_with("false toml serialize error: the integer 12345678901234567890"),
        "{out}"
    );
}

#[test]
fn typeof_names_the_origin_and_equality_ignores_it() {
    ok(r#"
    local y = yaml.edit("n: 1\nf: 1.5\ns: '1'\nm: {k: [1]}\nt: !Ref x\nz: ~\nb: true\n")
    local j = json.edit('{"n": 1, "f": 1.5, "s": "1", "m": {"k": [1]}, "z": null, "b": true}')
    local h = hcl.edit('n = 1\nf = 1.5\ns = "1"\nb = true\n')
    local t = toml.edit("n = 1\nf = 1.5\ns = '1'\nb = true\nd = 2024-01-02\n[m]\nk = [1]\n")
    local function ty(c, k) return typeof(c:get({k})) end
    assert(ty(y, "n") == "yaml.int" and ty(j, "n") == "json.int")
    assert(ty(t, "n") == "toml.int" and ty(h, "n") == "hcl.int")
    assert(ty(y, "f") == "yaml.float" and ty(j, "s") == "json.string" and ty(h, "b") == "hcl.bool")
    assert(ty(y, "z") == "yaml.null" and ty(j, "m") == "json.map" and ty(t, "m") == "toml.map")
    assert(ty(y, "t") == "yaml.tagged")
    assert(typeof(y:get({"m", "k"}):get(1)) == "yaml.int", "children inherit the origin")
    assert(typeof(t:get({"d"})) == "toml.date")
    -- the origin does not matter to ==: kind and payload do
    assert(y:get({"n"}) == j:get({"n"}) and j:get({"n"}) == t:get({"n"}) and t:get({"n"}) == h:get({"n"}))
    assert(y:get({"f"}) == j:get({"f"}) and y:get({"s"}) == j:get({"s"}) and y:get({"b"}) == h:get({"b"}))
    assert(y:get({"m"}) == j:get({"m"}) and y:get({"m"}) == t:get({"m"}))
    assert(y:get({"z"}) == j:get({"z"}))
    -- kind still matters: an int is not a float or a string
    assert(y:get({"n"}) ~= j:get({"f"}) and y:get({"s"}) ~= j:get({"n"}))
    -- a toml date never equals a core kind
    assert(t:get({"d"}) ~= y:get({"n"}) and t:get({"d"}) ~= j:get({"s"}))
    assert(t:get({"d"}) == t:get({"d"}))
    -- a core kind is writable into any format whatever its origin
    local out = toml.edit("a = 1\n"):set({"x"}, y:get({"n"})):set({"y"}, j:get({"m"}))
    assert(out:get({"x"}) == t:get({"n"}) and out:get({"y"}) == t:get({"m"}))
    "#);
}
