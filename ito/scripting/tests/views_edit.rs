use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::json::register(&lua).unwrap();
    crate::scripting::yaml::register(&lua).unwrap();
    crate::scripting::toml::register(&lua).unwrap();
    crate::scripting::hcl::register(&lua).unwrap();
    lua
}

const FORMATS: [&str; 4] = ["yaml", "json", "toml", "hcl"];

fn servers(fmt: &str) -> &'static str {
    match fmt {
        "yaml" => "name: x\nservers:\n  - host: a\n    port: 1\n  - host: b\n    port: 2\n",
        "json" => {
            "{\n  \"name\": \"x\",\n  \"servers\": [\n    {\n      \"host\": \"a\",\n      \"port\": 1\n    },\n    {\n      \"host\": \"b\",\n      \"port\": 2\n    }\n  ]\n}\n"
        }
        "toml" => {
            "name = \"x\"\n\n[[servers]]\nhost = \"a\"\nport = 1\n\n[[servers]]\nhost = \"b\"\nport = 2\n"
        }
        "hcl" => {
            "name = \"x\"\nservers = [\n  {\n    host = \"a\"\n    port = 1\n  },\n  {\n    host = \"b\"\n    port = 2\n  },\n]\n"
        }
        _ => unreachable!(),
    }
}

fn open(fmt: &str) -> &'static str {
    match fmt {
        "json" => "json.edit(subject, { comments = true })",
        "yaml" => "yaml.edit(subject)",
        "toml" => "toml.edit(subject)",
        "hcl" => "hcl.edit(subject)",
        _ => unreachable!(),
    }
}

fn run_text(fmt: &str, text: &str, body: &str) -> Result<String, String> {
    let lua = lua();
    lua.globals().set("subject", text).unwrap();
    let script = format!("local c = {}\n{body}", open(fmt));
    lua.load(&script).eval::<String>().map_err(|e| {
        let e = e.to_string();
        let line = e.lines().next().unwrap_or("");
        line.trim_start_matches("runtime error: ").to_string()
    })
}

fn ok_text(fmt: &str, text: &str, body: &str) -> String {
    run_text(fmt, text, body).unwrap_or_else(|e| panic!("[{fmt}] {e}\n{body}"))
}

fn err_text(fmt: &str, text: &str, body: &str) -> String {
    match run_text(fmt, text, body) {
        Ok(v) => panic!("[{fmt}] expected an error, got {v:?}\n{body}"),
        Err(e) => e,
    }
}

fn ok(fmt: &str, body: &str) -> String {
    ok_text(fmt, servers(fmt), body)
}

fn err(fmt: &str, body: &str) -> String {
    err_text(fmt, servers(fmt), body)
}

#[test]
fn the_example_of_the_plan() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"for _, srv in ipairs(c:items({"servers"})) do
                 srv:set({"port"}, 8080):set_comment({"port"}, "behind the proxy")
               end
               return table.concat({
                 c:parse({"servers", 1, "port"}), c:parse({"servers", 2, "port"}),
                 c:comment({"servers", 1, "port"}), c:comment({"servers", 2, "port"}),
               }, ",")"#,
        );
        assert_eq!(got, "8080,8080,behind the proxy,behind the proxy", "{fmt}");
    }
}

#[test]
fn at_is_relative_and_composes() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local s = c:at({"servers"})
               local first = s:at({1})
               return table.concat({
                 first:parse({"host"}), s:parse({2, "host"}), c:at({"servers", 2}):parse({"port"}),
                 first:at({"port"}):parse({}), tostring(first:has({"host"})), tostring(first:has({"nope"})),
                 c:at({}):parse({"name"}),
               }, ",")"#,
        );
        assert_eq!(got, "a,b,2,1,true,false,x", "{fmt}");
    }
}

#[test]
fn a_view_has_the_methods_of_the_cursor_and_chains() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local v = c:at({"servers", 1})
               local same = v:set({"port"}, 5) == v
               local same2 = v:set_comment({"port"}, "h"):remove_comment({"port"}) == v
               return table.concat({tostring(same), tostring(same2), tostring(v:parse({"port"}))}, ",")"#,
        );
        assert_eq!(got, "true,true,5", "{fmt}");
    }
}

#[test]
fn edits_are_visible_through_the_root_and_every_view() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local a = c:at({"servers", 1})
               local b = c:at({"servers", 1})
               a:set({"port"}, 11)
               local through_b = b:parse({"port"})
               c:set({"servers", 1, "port"}, 12)
               local through_a = a:parse({"port"})
               b:set({"host"}, "z")
               return table.concat({through_b, through_a, c:parse({"servers", 1, "host"})}, ",")"#,
        );
        assert_eq!(got, "11,12,z", "{fmt}");

        let text = ok(
            fmt,
            r#"c:at({"servers", 2}):set({"port"}, 77); return c:to_string()"#,
        );
        assert!(
            text.contains("77") && text.contains("\"a\"") || !text.contains("\"a\""),
            "{fmt}"
        );
        assert!(text.contains("77"), "{fmt}: {text}");
    }
}

#[test]
fn a_removed_base_fails_with_the_absolute_path() {
    for fmt in FORMATS {
        let e = err(
            fmt,
            r#"local v = c:at({"servers", 2})
               c:remove({"servers", 2})
               return v:parse({"port"})"#,
        );
        assert!(e.contains("nothing at servers[2]"), "{fmt}: {e}");

        for call in [
            r#"v:has({})"#,
            r#"v:set({"port"}, 1)"#,
            r#"v:items({})"#,
            r#"v:at({"port"})"#,
            r#"v:comment({"port"})"#,
        ] {
            let e = err(
                fmt,
                &format!(
                    r#"local v = c:at({{"servers", 2}})
                       c:remove({{"servers", 2}})
                       return tostring({call})"#
                ),
            );
            assert!(e.contains("nothing at servers[2]"), "{fmt} {call}: {e}");
        }
    }
}

#[test]
fn errors_name_the_absolute_path() {
    for fmt in FORMATS {
        let e = err(fmt, r#"c:at({"servers", 1}):set({"host", "deep"}, 1)"#);
        assert!(e.contains("servers[1].host"), "{fmt}: {e}");

        let e = err(fmt, r#"c:at({"servers"}):at({3})"#);
        assert!(
            e.contains("servers[3]") || e.contains("nothing at"),
            "{fmt}: {e}"
        );
    }
}

#[test]
fn a_stale_index_view_follows_the_position() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local first = c:at({"servers", 1})
               c:remove({"servers", 1})
               return first:parse({"host"})"#,
        );
        assert_eq!(got, "b", "{fmt}");
    }
}

#[test]
fn items_of_a_sequence_and_a_mapping() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local list = c:items({"servers"})
               local fields = c:items({"servers", 2})
               return table.concat({
                 #list, list[1]:parse({"host"}), list[2]:parse({"host"}),
                 #fields, fields[1]:parse({}), fields[2]:parse({}),
               }, ",")"#,
        );
        assert_eq!(got, "2,a,b,2,b,2", "{fmt}");

        let got = ok(
            fmt,
            r#"local top = c:items({})
               return tostring(#top) .. ":" .. tostring(top[1]:parse({}))"#,
        );
        assert!(got.starts_with("2:"), "{fmt}: {got}");
    }
}

#[test]
fn items_is_by_key_so_a_removed_sibling_does_not_shift_it() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local fields = c:items({"servers", 1})
               fields[1]:set({}, "renamed")
               c:remove({"servers", 1, "port"})
               return fields[1]:parse({})"#,
        );
        assert_eq!(got, "renamed", "{fmt}");

        let e = err(
            fmt,
            r#"local fields = c:items({"servers", 1})
               c:remove({"servers", 1, "port"})
               return tostring(fields[2]:parse({}))"#,
        );
        assert!(e.contains("nothing at servers[1].port"), "{fmt}: {e}");
    }
}

#[test]
fn items_of_a_leaf_or_a_missing_path_is_an_error_with_the_absolute_path() {
    for fmt in FORMATS {
        let e = err(fmt, r#"return tostring(c:items({"servers", 1, "port"}))"#);
        assert!(
            e.contains("servers[1].port") && e.contains("items"),
            "{fmt}: {e}"
        );
        let e = err(fmt, r#"return tostring(c:items({"nope"}))"#);
        assert!(e.contains("nothing at nope"), "{fmt}: {e}");
        let e = err(
            fmt,
            r#"return tostring(c:at({"servers", 1}):items({"host"}))"#,
        );
        assert!(e.contains("servers[1].host"), "{fmt}: {e}");
    }
}

#[test]
fn items_composes_with_views() {
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local s = c:at({"servers"})
               local n = 0
               for _, srv in ipairs(s:items({})) do
                 for _, f in ipairs(srv:items({})) do n = n + 1 end
               end
               return tostring(n)"#,
        );
        assert_eq!(got, "4", "{fmt}");
    }
}

#[test]
fn to_string_only_on_the_root() {
    for fmt in FORMATS {
        let e = err(fmt, r#"return c:at({"servers"}):to_string()"#);
        assert!(
            e.contains(&format!(
                "{fmt}.edit: to_string is only available on the root cursor; a view addresses a place in the text, not a text of its own"
            )),
            "{fmt}: {e}"
        );
        let e = err(fmt, r#"return c:at({}):to_string()"#);
        assert!(
            e.contains("only available on the root cursor"),
            "{fmt}: {e}"
        );
        let e = err(fmt, r#"return c:items({"servers"})[1]:to_string()"#);
        assert!(
            e.contains("only available on the root cursor"),
            "{fmt}: {e}"
        );

        let got = ok(fmt, r#"return tostring(c:at({"servers", 1}))"#);
        assert!(got.contains("view at servers[1]"), "{fmt}: {got}");
        assert_eq!(ok(fmt, "return tostring(c)"), servers(fmt), "{fmt}");
    }
}

#[test]
fn extra_arguments_are_rejected() {
    for fmt in FORMATS {
        let e = err(fmt, r#"return tostring(c:at({"servers"}, 1))"#);
        assert!(e.contains("unexpected argument #2"), "{fmt}: {e}");
        let e = err(fmt, r#"return tostring(c:items({"servers"}, 1))"#);
        assert!(e.contains("unexpected argument #2"), "{fmt}: {e}");
    }
}

#[test]
fn a_callback_that_uses_the_text_is_an_error_not_a_panic() {
    for fmt in FORMATS {
        for inside in [
            r#"c:parse({})"#,
            r#"v:parse({})"#,
            r#"v:set({"x"}, 1)"#,
            r#"c:has({"name"})"#,
        ] {
            let e = err(
                fmt,
                &format!(
                    r#"local v = c:at({{"servers"}})
                       c:sort({{"servers", 1}}, function(a, b) {inside}; return a < b end)
                       return "unreachable""#
                ),
            );
            assert!(
                e.contains("the text is being edited"),
                "{fmt} {inside}: {e}"
            );
        }

        let got = ok(
            fmt,
            r#"local v = c:at({"servers"})
               pcall(function() c:sort({"servers", 1}, function(a, b) return v:parse({}) ~= nil end) end)
               return tostring(c:parse({"name"})) .. tostring(c:to_string() == subject)"#,
        );
        assert_eq!(got, "xtrue", "{fmt}");
    }
}

#[test]
fn layout_is_shared_by_the_views() {
    let wide = ok_text(
        "yaml",
        "a:\n  b: 1\n",
        r#"c:at({"a"}):layout({ indent = 4 })
           c:set({"new"}, { m = { k = 1 } })
           return c:to_string()"#,
    );
    assert!(wide.contains("new:\n    m:\n        k: 1\n"), "{wide}");
    let wide = ok_text(
        "yaml",
        "a:\n  b: 1\n",
        r#"c:layout({ indent = 4 })
           c:at({"a"}):set({"x"}, { m = { k = 1 } })
           return c:to_string()"#,
    );
    assert!(wide.contains("x:\n      m:\n          k: 1\n"), "{wide}");
    for fmt in FORMATS {
        let got = ok(
            fmt,
            r#"local v = c:at({"servers", 1})
               return tostring(v:layout({ indent = 4 }) == v)"#,
        );
        assert_eq!(got, "true", "{fmt}");
    }
    let json = ok_text(
        "json",
        "{\n  \"a\": {}\n}\n",
        r#"c:at({"a"}):layout({ indent = 4 })
           c:set({"n"}, { m = 1 })
           return c:to_string()"#,
    );
    assert!(json.contains("\n      \"m\": 1"), "{json}");
}

#[test]
fn yaml_items_by_typed_key_and_by_position_for_a_repeated_key() {
    let got = ok_text(
        "yaml",
        "200: a\n'300': b\n~: c\ntrue: d\n",
        r#"local out = {}
           for _, v in ipairs(c:items({})) do out[#out + 1] = v:parse({}) end
           c:at({}):items({})[1]:set({}, "A")
           return table.concat(out, ",") .. ":" .. c:parse({yaml.int(200)})"#,
    );
    assert_eq!(got, "a,b,c,d:A");

    let got = ok_text(
        "yaml",
        "200: a\n'300': b\n",
        r#"local v = c:items({})[2]
           c:remove({yaml.int(200)})
           return v:parse({})"#,
    );
    assert_eq!(got, "b");

    let got = ok_text(
        "yaml",
        "k: 1\nk: 2\nz: 3\n",
        r#"local vs = c:items({})
           vs[2]:set({}, 20)
           return table.concat({#vs, vs[1]:parse({}), vs[2]:parse({}), vs[3]:parse({})}, ",")"#,
    );
    assert_eq!(got, "3,1,20,3");

    let got = ok_text(
        "yaml",
        "m: {a: 1, b: [x, y]}\n",
        r#"local m = c:items({"m"})
           return #m .. m[1]:parse({}) .. #m[2]:items({})"#,
    );
    assert_eq!(got, "212");
}

const DOCS: &str = "a: 1\n---\nb: 2\n---\nb: 3\nc: 4\n";

#[test]
fn yaml_documents_are_views_and_items_stay_in_one_document() {
    let got = ok_text(
        "yaml",
        DOCS,
        r#"local docs = c:documents()
           return table.concat({
             #docs, tostring(docs[1]:parse({"a"})), docs[2]:parse({"b"}), docs[3]:parse({"c"}),
             #docs[3]:items({}), #c:items({}), tostring(c:items({})[1]:key()),
           }, ",")"#,
    );
    assert_eq!(got, "3,1,2,4,2,1,a");

    let got = ok_text(
        "yaml",
        DOCS,
        r#"c:document(2):set({"b"}, 20)
           return c:document(2):parse({"b"}) .. "," .. c:to_string()"#,
    );
    assert!(got.starts_with("20,a: 1\n---\nb: 20\n"), "{got}");

    let got = ok_text("yaml", "a: 1\nb: 2\n", r#"return #c:items({})"#);
    assert_eq!(got, "2");

    let e = err_text(
        "yaml",
        DOCS,
        r#"local d = c:document(3)
           c:remove_document(3)
           return tostring(d:parse({"c"}))"#,
    );
    assert!(e.contains("nothing at document 3"), "{e}");
}

#[test]
fn yaml_a_path_has_no_document_step() {
    let e = err_text(
        "yaml",
        DOCS,
        r#"return tostring(c:parse({{document = 2}, "b"}))"#,
    );
    assert!(
        e.contains("not a path step") && e.contains("c:document(n)"),
        "{e}"
    );

    let got = ok_text(
        "yaml",
        DOCS,
        r#"local v = c:document(2):at({"b"})
           return v:parse({}) .. " " .. table.concat(v:path(), ".") .. " " .. v:document_number()"#,
    );
    assert_eq!(got, "2 b 2");
}

#[test]
fn yaml_style_anchor_and_placement_work_on_views() {
    let got = ok_text(
        "yaml",
        "a:\n  b: base\n  c: txt\n",
        r#"local v = c:at({"a"})
           v:set_anchor({"b"}, "x"):set_style({"c"}, "double")
           return tostring(v:anchor({"b"})) .. v:style({"c"}) .. c:to_string()"#,
    );
    assert!(got.starts_with("xdouble"), "{got}");
    assert!(
        got.contains("b: &x base") && got.contains("c: \"txt\""),
        "{got}"
    );
}

#[test]
fn json_items_by_key_and_by_position_for_a_repeated_key() {
    let got = ok_text(
        "json",
        r#"{"a": 1, "k": 2, "k": 3, "b": [4, 5]}"#,
        r#"local vs = c:items({})
           vs[3]:set({}, 30)
           local b = vs[4]:items({})
           return table.concat({#vs, vs[1]:parse({}), vs[2]:parse({}), vs[3]:parse({}), #b, b[2]:parse({})}, ",")"#,
    );
    assert_eq!(got, "4,1,2,30,2,5");
}

#[test]
fn toml_items_of_tables_keys_and_arrays_of_tables() {
    let text = "title = \"t\"\nowner.name = \"n\"\n\n[db]\nports = [1, 2, 3]\nconn = { host = \"h\", user = \"u\" }\n\n[db.pool]\nsize = 4\n\n[[bin]]\nname = \"x\"\n\n[[bin]]\nname = \"y\"\n";
    let got = ok_text(
        "toml",
        text,
        r#"local function count(p) return #c:items(p) end
           return table.concat({
             count({}), count({"owner"}), count({"db"}), count({"db", "ports"}),
             count({"db", "conn"}), count({"bin"}), count({"bin", 2}),
             c:items({"bin"})[2]:parse({"name"}), c:items({"db"})[3]:parse({"size"}),
           }, ",")"#,
    );

    assert_eq!(got, "4,1,3,3,2,2,1,y,4");

    let got = ok_text(
        "toml",
        text,
        r#"c:at({"db", "pool"}):set({"size"}, 5)
           c:at({"db", "conn"}):set({"host"}, "H")
           c:items({"bin"})[1]:set({"name"}, "X")
           return c:parse({"db", "pool", "size"}) .. c:parse({"db", "conn", "host"}) .. c:parse({"bin", 1, "name"})"#,
    );
    assert_eq!(got, "5HX");

    let got = ok_text(
        "toml",
        "[a.b]\nx = 1\n",
        r#"return #c:items({"a"}) .. c:items({"a"})[1]:items({})[1]:parse({})"#,
    );
    assert_eq!(got, "11");
}

const TF: &str = "name = \"x\"\n\nresource \"aws_instance\" \"web\" {\n  ami = \"a\"\n  tags = { env = \"p\", team = \"t\" }\n}\n\nresource \"aws_instance\" \"db\" {\n  ami = \"b\"\n}\n\nlocals {\n  one = 1\n}\n\nlocals {\n  two = 2\n}\n";

#[test]
fn hcl_items_attributes_blocks_and_repeated_blocks() {
    let got = ok_text(
        "hcl",
        TF,
        r#"local top = c:items({})
           local web = top[2]
           local tags = web:items({"tags"})
           return table.concat({
             #top, tostring(top[1]:parse({})), web:parse({"ami"}), #web:items({}),
             #tags, tags[2]:parse({}),
             top[3]:parse({"ami"}), top[4]:parse({"one"}), top[5]:parse({"two"}),
           }, ",")"#,
    );
    assert_eq!(got, "5,x,a,2,2,t,b,1,2");

    let got = ok_text(
        "hcl",
        TF,
        r#"local top = c:items({})
           top[2]:set({"ami"}, "new")
           top[5]:set({"two"}, 22)
           return c:parse({{"resource", "aws_instance", "web"}, "ami"}) .. c:parse({5, "two"})"#,
    );
    assert_eq!(got, "new22");

    let got = ok_text(
        "hcl",
        "a = 1\na = 2\n",
        r#"local vs = c:items({})
           vs[2]:set({}, 20)
           return #vs .. vs[1]:parse({}) .. vs[2]:parse({})"#,
    );
    assert_eq!(got, "2120");

    let got = ok_text(
        "hcl",
        "l = [10, 20, 30]\n",
        r#"local l = c:items({"l"})
           return #l .. l[3]:parse({})"#,
    );
    assert_eq!(got, "330");
}
