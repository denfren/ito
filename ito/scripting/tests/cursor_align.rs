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

const CTORS: &[(&str, &str)] = &[
    ("json", r#"json.edit('{"a": {"x": 1, "y": 2}}')"#),
    ("yaml", "yaml.edit('a:\\n  x: 1\\n  y: 2\\n')"),
    ("toml", "toml.edit('[a]\\nx = 1\\ny = 2\\n')"),
    ("hcl", "hcl.edit('a = { x = 1, y = 2 }\\n')"),
];

#[test]
fn every_cursor_is_a_cursor() {
    for (m, ctor) in CTORS {
        assert_eq!(eval(&format!("return typeof({ctor})")), "Cursor", "{m}");
    }
}

#[test]
fn layout_takes_an_optional_table_everywhere() {
    for (m, ctor) in CTORS {
        for call in ["c:layout()", "c:layout(nil)", "c:layout({})"] {
            let s = format!("local c = {ctor}; return tostring({call} == c)");
            assert_eq!(eval(&s), "true", "{m} {call}");
        }
        let e = raises(&format!("local c = {ctor}; c:layout(5)"));
        assert!(
            e.contains(&format!("{m}.edit: layout: options must be a table, got")),
            "{m}: {e}"
        );
    }
}

#[test]
fn bad_sort_orders_read_the_same_in_every_format() {
    for (m, ctor) in CTORS {
        let e = raises(&format!(r#"local c = {ctor}; c:sort({{"a"}}, "sideways")"#));
        assert!(
            e.ends_with(&format!(
                "{m}.edit: sort: bad order `sideways` (expected \"asc\", \"desc\" or a function)"
            )),
            "{m}: {e}"
        );
        let e = raises(&format!(r#"local c = {ctor}; c:sort({{"a"}}, true)"#));
        assert!(
            e.ends_with(&format!(
                "{m}.edit: sort: bad order of type boolean (expected \"asc\", \"desc\" or a function)"
            )),
            "{m}: {e}"
        );
    }
}

#[test]
fn bad_positions_read_the_same_in_every_format() {
    for (m, ctor) in CTORS {
        let e = raises(&format!(r#"local c = {ctor}; c:move({{"a", "x"}}, 0)"#));
        assert!(
            e.ends_with(&format!(
                "{m}.edit: move: the target position must be an integer >= 1, got 0"
            )),
            "{m}: {e}"
        );
    }
    let e = raises(r#"hcl.edit('a = { x = 1 }\n'):insert({"a"}, "z", 1, 0)"#);
    assert!(
        e.ends_with("hcl.edit: insert: `at` must be an integer >= 1, got 0"),
        "{e}"
    );
    let e = raises(r#"hcl.edit('a = { x = 1 }\n'):insert({"a"}, "z", 1, "x")"#);
    assert!(
        e.ends_with("hcl.edit: insert: `at` must be an integer, got string"),
        "{e}"
    );
    let e = raises(r#"hcl.edit('a = [1]\n'):insert({"a"}, 0, 2)"#);
    assert!(
        e.ends_with("hcl.edit: insert: the position must be an integer >= 1, got 0"),
        "{e}"
    );
}

#[test]
fn comment_setters_require_the_path_in_every_format() {
    for (m, ctor) in CTORS {
        let e = raises(&format!("local c = {ctor}; c:set_comment(nil, 'x')"));
        assert!(
            e.ends_with(&format!(
                "{m}.edit: set_comment: bad path (got nil; the path is required: `{{}}` is the cursor or view itself)"
            )),
            "{m}: {e}"
        );
    }
}

#[test]
fn toml_names_the_real_method_for_a_bad_path() {
    for m in ["get", "get_raw"] {
        let e = raises(&format!("toml.edit('a = 1\\n'):{m}(5)"));
        assert!(e.contains(&format!("toml.edit: {m}:")), "{m}: {e}");
    }
}
