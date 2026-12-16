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

const DOCS: &[(&str, &str)] = &[
    ("yaml", "a:\n  - x\n  - {k: 1}\n"),
    ("json", r#"{"a": ["x", {"k": 1}]}"#),
    ("toml", "a = [\"x\", { k = 1 }]\n"),
    ("hcl", "a = [\"x\", { k = 1 }]\n"),
];

#[test]
fn a_view_knows_its_path_and_key_in_every_format() {
    for (m, text) in DOCS {
        let got = eval(&format!(
            r#"local c = {m}.edit({text:?})
               local out = {{}}
               for _, v in ipairs(c:items({{"a"}})) do
                 table.insert(out, table.concat(v:path(), ".") .. "=" .. tostring(v:key()))
               end
               local k = c:at({{"a", 2, "k"}})
               table.insert(out, tostring(k:key()))
               -- the path reaches the same place again
               table.insert(out, tostring(c:at(k:path()):parse({{}})))
               table.insert(out, #c:path() .. tostring(c:key()))
               return table.concat(out, " ")"#
        ));
        assert_eq!(got, "a.1=1 a.2=2 k 1 0nil", "{m}");
    }
}

#[test]
fn a_typed_key_comes_back_as_a_typed_value_in_the_path_and_from_key() {
    let got = eval(
        r#"local c = yaml.edit("1: z\ntrue: y\n")
           local out = {}
           for _, v in ipairs(c:items({})) do
             local p = v:path()
             table.insert(out, typeof(p[1]) .. ":" .. tostring(p[1]) .. ":" .. typeof(v:key()))
           end
           return table.concat(out, " ")"#,
    );
    assert_eq!(got, "yaml.int:1:yaml.int yaml.bool:true:yaml.bool");
}

#[test]
fn get_raw_is_what_set_raw_takes_in_every_format() {
    for (m, text) in DOCS {
        let got = eval(&format!(
            r#"local c = {m}.edit({text:?})
               local raw = c:get_raw({{"a", 2}})
               c:set_raw({{"a", 2}}, raw)
               return raw .. "|" .. tostring(c:to_string() == {text:?}) .. "|" .. tostring(c:get_raw({{"zz"}}))"#
        ));
        let raw = got.split('|').next().unwrap();
        assert!(raw.contains('k') && raw.contains('1'), "{m}: {got}");
        assert!(got.ends_with("|true|nil"), "{m}: {got}");
    }

    assert_eq!(
        eval(r#"return hcl.edit("a = \"pre-${var.x}\" # c\n"):get_raw({"a"})"#),
        "\"pre-${var.x}\""
    );

    assert_eq!(
        eval(r#"return toml.edit("d = 1979-05-27 07:32:00\n"):get_raw({"d"})"#),
        "1979-05-27 07:32:00"
    );
}

#[test]
fn toml_get_raw_of_a_section_is_an_error_not_nil() {
    let e = raises(r#"toml.edit("[t]\nk = 1\n"):get_raw({"t"})"#);
    assert!(e.contains("read its entries"), "{e}");
}

#[test]
fn hcl_blocks_have_a_type_and_labels() {
    let got = eval(
        r#"local c = hcl.edit('a = 1\nresource "aws_instance" "web" {\n  ami = "x"\n}\ningress {\n  p = 1\n}\ningress {\n  p = 2\n}\n')
           local out = {}
           for _, v in ipairs(c:items({})) do
             local l = v:labels()
             table.insert(out, v:key() .. "(" .. (l and table.concat(l, ",") or "-") .. ")")
           end
           return table.concat(out, " ")"#,
    );
    assert_eq!(got, "a(-) resource(aws_instance,web) ingress() ingress()");
}

#[test]
fn hcl_select_lists_blocks_in_source_order() {
    let got = eval(
        r#"local c = hcl.edit('ingress {\n  p = 1\n}\negress {\n  p = 9\n}\ningress {\n  p = 2\n}\nsg "x" {\n  rule {\n    n = 1\n  }\n}\n')
           local out = {}
           for _, b in ipairs(c:select({{"ingress"}})) do table.insert(out, b:parse({"p"})) end
           local inner = c:select({{"sg", "x"}, {"rule"}})
           table.insert(out, inner[1]:parse({"n"}))
           table.insert(out, #c:select({{"none"}}))
           return table.concat(out, " ")"#,
    );
    assert_eq!(got, "1 2 1 0");
}
