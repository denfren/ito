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
    (
        "yaml",
        "l:\n  - {name: x, kind: a, tag: 1}\n  - {name: y, kind: b}\n  - {name: z, kind: a, tag: 2}\n",
    ),
    (
        "json",
        r#"{"l": [{"name": "x", "kind": "a", "tag": 1}, {"name": "y", "kind": "b"}, {"name": "z", "kind": "a", "tag": 2}]}"#,
    ),
    (
        "toml",
        "[[l]]\nname = \"x\"\nkind = \"a\"\ntag = 1\n\n[[l]]\nname = \"y\"\nkind = \"b\"\n\n[[l]]\nname = \"z\"\nkind = \"a\"\ntag = 2\n",
    ),
];

#[test]
fn a_match_step_picks_one_element_in_every_format() {
    for (m, text) in DOCS {
        let got = eval(&format!(
            r#"local c = {m}.edit({text:?})
               return table.concat({{
                 c:parse({{"l", {{where = {{name = "y"}}}}, "kind"}}),
                 c:parse({{"l", {{where = {{kind = "a"}}, nth = 2}}, "name"}}),
                 c:parse({{"l", {{has_not = {{"tag"}}}}, "name"}}),
                 c:parse({{"l", {{where_not = {{kind = "a"}}}}, "name"}}),
                 c:parse({{"l", {{where = {{tag = 2}}}}, "name"}}),
                 tostring(c:parse({{"l", {{where = {{name = "nope"}}}}, "kind"}})),
                 tostring(c:has({{"l", {{where = {{name = "nope"}}}}}})),
                 tostring(c:has({{"l", {{where = {{kind = "a"}}}}}})),
               }}, " ")"#
        ));
        assert_eq!(got, "b z y y z nil false true", "{m}");
    }
}

#[test]
fn several_matches_raise_with_the_nth_to_pick_and_select_lists_them() {
    for (m, text) in DOCS {
        let e = raises(&format!(
            r#"{m}.edit({text:?}):parse({{"l", {{where = {{kind = "a"}}}}, "name"}})"#
        ));
        assert!(
            e.contains("names 2 places (l[1].name, l[3].name)"),
            "{m}: {e}"
        );
        let e = raises(&format!(
            r#"{m}.edit({text:?}):set({{"l", {{where = {{kind = "a"}}}}, "name"}}, "q")"#
        ));
        assert!(
            e.contains("names 2 places (l[1].name, l[3].name)"),
            "{m}: {e}"
        );
        let got = eval(&format!(
            r#"local out = {{}}
               for _, v in ipairs({m}.edit({text:?}):select({{"l", {{where = {{kind = "a"}}}}}})) do
                 table.insert(out, v:parse({{"name"}}))
               end
               return table.concat(out, ",")"#
        ));
        assert_eq!(got, "x,z", "{m}");
    }
}

#[test]
fn edits_through_a_match_step_and_no_match_raises() {
    for (m, text) in DOCS {
        let got = eval(&format!(
            r#"local c = {m}.edit({text:?})
               c:set({{"l", {{where = {{name = "y"}}}}, "kind"}}, "c")
               return c:parse({{"l", 2, "kind"}})"#
        ));
        assert_eq!(got, "c", "{m}");
        let e = raises(&format!(
            r#"{m}.edit({text:?}):set({{"l", {{where = {{name = "q"}}}}, "kind"}}, "c")"#
        ));
        assert!(e.contains(r#"nothing at l[where name = "q"]"#), "{m}: {e}");
    }
}

#[test]
fn match_step_grammar_and_kind_errors() {
    let (_, text) = DOCS[1];
    for (path, why) in [
        (
            r#"{"l", {where = {name = "x"}, foo = 1}}"#,
            "unknown option `foo`",
        ),
        (r#"{"l", {nth = 0}}"#, "`nth` must be an integer >= 1"),
        (r#"{"l", {has = {1}}}"#, "field names"),
    ] {
        let e = raises(&format!("json.edit({text:?}):parse({path})"));
        assert!(e.contains(why), "{path}: {e}");
    }

    assert_eq!(
        eval(&format!(
            r#"return json.edit({text:?}):parse({{"l", 1, "name"}})"#
        )),
        "x"
    );
}

#[test]
fn writers_refuse_nil_and_rename_moves_its_view() {
    for (m, text, null) in [
        ("yaml", "a:\n  b: 1\n", "the `null` sentinel"),
        ("json", r#"{"a": {"b": 1}}"#, "the `null` sentinel"),
        ("toml", "[a]\nb = 1\n", "TOML has no null"),
    ] {
        for call in [r#"set({"a", "b"}, nil)"#, r#"insert({"a"}, "c", nil)"#] {
            let e = raises(&format!("{m}.edit({text:?}):{call}"));
            assert!(
                e.contains("the value is missing (nil)")
                    && e.contains("c:remove")
                    && e.contains(null),
                "{m} {call}: {e}"
            );
        }
        let got = eval(&format!(
            r#"local c = {m}.edit({text:?})
               local v = c:at({{"a", "b"}})
               v:rename_key({{}}, "z"):set({{}}, 2)
               return tostring(v) .. " " .. tostring(c:parse({{"a", "z"}}))"#
        ));
        assert_eq!(got, format!("<{m}.edit view at a.z> 2"), "{m}");
    }
}

#[test]
fn error_hints_name_positions_and_explain_aliases() {
    let e = raises(r#"yaml.edit("a: 1\na: 2\n"):set({"a"}, 3)"#);
    assert!(e.contains("address one by its position (1 or 2"), "{e}");
    let e = raises(r#"yaml.edit("base: &b\n  v: 1\nx: *b\n"):set({"x", "v"}, 2)"#);
    assert!(
        e.contains("an edit does not go through an alias") && e.contains(r#"c:set({"x"})"#),
        "{e}"
    );
}

#[test]
fn yaml_paths_do_not_go_through_aliases() {
    let src = "res: &res\n  limits:\n    memory: 768Mi\nenv: &env\n  - name: A\nsvc:\n  resources: *res\n  env: *env\n";
    let lua = lua();
    lua.globals().set("src", src).unwrap();

    let got: String = lua
        .load(r#"local c = yaml.edit(src)
               return c:parse({"svc", "resources"}).limits.memory .. " " .. tostring(c:has({"svc", "resources", "limits"}))
                 .. " " .. tostring(c:has({"svc", "resources", yaml.any}))"#)
        .eval()
        .unwrap();
    assert_eq!(got, "768Mi false false");
    for call in [
        r#"get({"svc", "resources", "limits", "memory"})"#,
        r#"get_raw({"svc", "resources", "limits"})"#,
        r#"at({"svc", "resources", "limits"})"#,
        r#"get({"svc", "env", {where = {name = "A"}}})"#,
        r#"get({"svc", "resources", yaml.any})"#,
    ] {
        let e = match lua.load(format!("yaml.edit(src):{call}")).exec() {
            Ok(()) => panic!("expected an error: {call}"),
            Err(e) => e.to_string(),
        };
        assert!(
            e.contains("alias") && e.contains("does not go through"),
            "{call}: {e}"
        );
    }
    let m = "base: &b\n  v: 1\nb:\n  <<: *b\n  w: 2\n";

    assert_eq!(
        eval(&format!(
            r#"return tostring(yaml.edit({m:?}, {{merge_keys = "on"}}):parse({{"b", "v"}}))"#
        )),
        "nil"
    );
    let e = raises(&format!(r#"yaml.edit({m:?}):set({{"b", "<<", "v"}}, 2)"#));
    assert!(
        e.contains(r#"set it in the mapping itself (`c:set({"b", "v"}, ...)`)"#),
        "{e}"
    );
}

#[test]
fn yaml_names_the_document_a_path_is_in_and_an_empty_file_has_no_items() {
    let e = raises(r#"yaml.edit("kind: Secret\n---\nspec:\n  x: 1\n"):parse({"spec", "x"})"#);
    assert!(e.contains("use c:document(2)"), "{e}");
    assert_eq!(eval(r#"return tostring(#yaml.edit(""):items({}))"#), "0");
}

#[test]
fn match_steps_skip_scalar_elements_and_name_misspelled_options() {
    let got = eval(
        r#"local d = yaml.edit("xs:\n  - {name: a}\n  - {name: b}\n  - plain\n  - 3\n")
           return #d:select({"xs", {has_not = {"zzz"}}}) .. " " .. #d:select({"xs", {where_not = {name = "a"}}})"#,
    );
    assert_eq!(got, "2 1");
    let e = raises(r#"yaml.edit("xs: []\n"):parse({"xs", {were = {name = "a"}}})"#);
    assert!(
        e.contains("unknown option `were`") && e.contains("where, where_not"),
        "{e}"
    );
}

#[test]
fn any_is_one_shared_step_for_any_key_or_element() {
    let lua = lua();
    crate::scripting::hcl::register(&lua).unwrap();
    let same: bool = lua
        .load("return yaml.any == json.any and json.any == toml.any and toml.any == hcl.any")
        .eval()
        .unwrap();
    assert!(same);
    let wf = "jobs:\n  build:\n    steps:\n      - uses: a@1\n      - run: make\n  test:\n    steps:\n      - uses: a@1\n";
    lua.globals().set("wf", wf).unwrap();
    let got: String = lua
        .load(r#"local c = yaml.edit(wf)
               for _, v in ipairs(c:select({"jobs", yaml.any, "steps", {has = {"uses"}}})) do v:set({"uses"}, "a@2") end
               return c:parse({"jobs", "build", "steps", 1, "uses"}) .. c:parse({"jobs", "test", "steps", 1, "uses"})
                 .. " " .. #c:select({"jobs", "build", "steps", yaml.any})"#)
        .eval()
        .unwrap();
    assert_eq!(got, "a@2a@2 2");
    let e = lua
        .load(r#"yaml.edit(wf):parse({"jobs", yaml.any, "steps"})"#)
        .exec()
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("names 2 places (jobs.build.steps, jobs.test.steps)"),
        "{e}"
    );
    let e = lua
        .load(r#"yaml.edit(wf):set({"jobs", yaml.any, "steps"}, {})"#)
        .exec()
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("names 2 places (jobs.build.steps, jobs.test.steps)"),
        "{e}"
    );

    let got: String = lua
        .load(r#"return tostring(yaml.edit("a: 1\n"):parse({"a", yaml.any}))"#)
        .eval()
        .unwrap();
    assert_eq!(got, "nil");
    let e = lua
        .load(r#"yaml.edit("a: 1\n"):set({"a", yaml.any}, 2)"#)
        .exec()
        .unwrap_err()
        .to_string();
    assert!(e.contains("nothing at a[any]"), "{e}");
    let got: String = lua
        .load(r#"local out = {}
               for _, v in ipairs(json.edit('{"s": {"w": {"i": "a"}, "d": {"i": "b"}}}'):select({"s", json.any, "i"})) do
                 table.insert(out, v:parse({}))
               end
               return table.concat(out, ",") .. " " .. #toml.edit("[a]\nx = 1\n[b]\nx = 2\n"):select({toml.any, "x"})"#)
        .eval()
        .unwrap();
    assert_eq!(got, "a,b 2");
}

#[test]
fn match_steps_on_mappings_pick_entries_by_their_value_and_reads_take_the_whole_path() {
    let jobs = "jobs:\n  build:\n    uses: ./wf.yml\n  test:\n    steps: [1]\n  lint:\n    uses: ./l.yml\n";
    let got = eval(&format!(
        r#"local c = yaml.edit({jobs:?})
           local out = {{}}
           for _, v in ipairs(c:select({{"jobs", {{has = {{"uses"}}}}}})) do table.insert(out, v:key()) end
           return table.concat(out, ",") .. " " .. c:parse({{"jobs", {{has_not = {{"uses"}}}}, "steps", 1}})
             .. " " .. c:parse({{"jobs", yaml.any, "steps", 1}})
             .. " " .. #c:select({{yaml.any, yaml.any, yaml.any}})"#
    ));

    assert_eq!(got, "build,lint 1 1 3");
}

#[test]
fn reads_and_edits_agree_on_the_place_a_path_names() {
    let wf = "jobs:\n  a:\n    steps:\n      - name: one\n        run: x\n  b:\n    steps:\n      - name: two\n        run: y\n";
    let got = eval(&format!(
        r#"local c = yaml.edit({wf:?})
           local p = {{"jobs", yaml.any, "steps", {{where = {{name = "two"}}}}, "run"}}
           local before = c:parse(p)
           c:set(p, "z")
           c:set({{"jobs", yaml.any, "steps", {{where = {{name = "two"}}}}, "if"}}, "ok")
           return before .. c:parse({{"jobs", "b", "steps", 1, "run"}}) .. c:parse({{"jobs", "b", "steps", 1, "if"}})"#
    ));
    assert_eq!(got, "yzok");
    let e = raises(&format!(
        r#"yaml.edit({wf:?}):set({{"jobs", yaml.any, "steps", 1, "run"}}, "q")"#
    ));
    assert!(
        e.contains("names 2 places (jobs.a.steps[1].run, jobs.b.steps[1].run)"),
        "{e}"
    );
    assert_eq!(
        eval(r#"return tostring(yaml.edit("p: {k: 1}\nq: {k: 2}\n"):has({yaml.any, "k"}))"#),
        "true"
    );
}

#[test]
fn a_read_that_crosses_an_alias_raises_and_a_select_stops_at_it() {
    let al = "res: &res\n  limits: {memory: 1}\nspec:\n  a:\n    resources: *res\n  b:\n    resources:\n      limits: {memory: 2}\n";

    assert_eq!(
        eval(&format!(
            r#"local c = yaml.edit({al:?})
               local out = {{}}
               for _, v in ipairs(c:select({{"spec", yaml.any, "resources", "limits", "memory"}})) do
                 table.insert(out, table.concat(v:path(), "."))
               end
               for _, v in ipairs(c:select({{"spec", yaml.any, "resources"}})) do
                 table.insert(out, v:style({{}}))
               end
               return table.concat(out, ",")"#
        )),
        "spec.b.resources.limits.memory,alias,block"
    );
    for call in [
        r#"get({"spec", "a", "resources", "limits", yaml.any})"#,
        r#"get({"spec", "a", "resources", yaml.any})"#,
    ] {
        let e = raises(&format!("yaml.edit({al:?}):{call}"));
        assert!(
            e.contains("is an alias (*res)")
                || e.contains("is an alias: a path does not go through"),
            "{call}: {e}"
        );
    }
    assert_eq!(
        eval(&format!(
            r#"local c = yaml.edit({al:?})
               return tostring(c:has({{"spec", "a", "resources", yaml.any}})) .. #c:select({{"spec", "b", yaml.any, "limits"}})"#
        )),
        "false1"
    );
}

#[test]
fn an_empty_document_reads_as_empty_and_get_says_so() {
    let text = "---\n# only a comment\n---\na: 1\n";
    assert_eq!(
        eval(&format!(
            r#"local out = {{}}
               for _, d in ipairs(yaml.edit({text:?}):documents()) do
                 table.insert(out, tostring(d:has({{"a"}})) .. #d:items({{}}) .. #d:select({{yaml.any}}))
               end
               return table.concat(out, ",")"#
        )),
        "false00,true11"
    );
    let e = raises(&format!("yaml.edit({text:?}):documents()[1]:parse({{}})"));
    assert!(e.contains("document 1 is empty"), "{e}");
}

#[test]
fn a_key_brought_in_by_a_merge_key_is_not_a_place() {
    let text = "a: &a {v: 1}\nb:\n  <<: *a\n  w: 2\n";
    assert_eq!(
        eval(&format!(
            r#"local c = yaml.edit({text:?}, {{merge_keys = "on"}})
               return tostring(c:parse({{"b", "v"}})) .. tostring(c:has({{"b", "v"}})) .. c:parse({{"b"}}).v .. c:get_raw({{"b", "<<"}})"#
        )),
        "nilfalse1*a"
    );
    let e = raises(&format!("yaml.edit({text:?}):at({{\"b\", \"v\"}})"));
    assert!(e.contains("b has a merge key <<"), "{e}");
}

#[test]
fn edits_below_an_alias_name_it_and_the_document() {
    let text = "a: 1\n---\nr: &r {limits: {memory: 1}}\nw: {resources: *r}\n";
    let e = raises(&format!(
        "yaml.edit({text:?}):document(2):set_anchor({{\"w\", \"resources\", \"limits\"}}, \"q\")"
    ));
    assert!(
        e.contains("c:document(2):set({\"w\", \"resources\"})"),
        "{e}"
    );
    let e = raises(&format!(
        "yaml.edit({text:?}):document(2):parse({{\"w\", {{has = {{\"limits\"}}}}, \"limits\"}})"
    ));
    assert!(
        e.contains("cannot test document 2.w.resources") && e.contains("(*r)"),
        "{e}"
    );
    let e = raises(&format!(
        "yaml.edit({text:?}):document(2):set_anchor({{\"w\", \"resources\"}}, \"q\")"
    ));
    assert!(
        e.contains("w.resources is an alias (*r) and has no anchor"),
        "{e}"
    );
}

#[test]
fn match_filters_test_own_entries_not_merged_keys() {
    let text = "a: &a {k: 1}\nl:\n  - {<<: *a, w: 2}\n  - {k: 1, w: 3}\n";
    for mode in ["error", "on", "literal"] {
        assert_eq!(
            eval(&format!(
                r#"local c = yaml.edit({text:?}, {{merge_keys = {mode:?}}})
                   local out = {{}}
                   for _, v in ipairs(c:select({{"l", {{where = {{k = 1}}}}}})) do table.insert(out, table.concat(v:path(), ".")) end
                   for _, v in ipairs(c:select({{"l", {{has = {{"k"}}}}}})) do table.insert(out, table.concat(v:path(), ".")) end
                   return table.concat(out, ",")"#
            )),
            "l.2,l.2",
            "{mode}"
        );
    }
}

#[test]
fn a_missing_path_says_it_is_required_in_every_format() {
    for (ctor, methods) in [
        (
            r#"json.edit('{"a": 1}')"#,
            ["get", "get_raw", "has", "at", "items", "select", "remove"],
        ),
        (
            "toml.edit('a = 1')",
            ["get", "get_raw", "has", "at", "items", "select", "remove"],
        ),
        (
            "yaml.edit('a: 1')",
            ["get", "get_raw", "has", "at", "items", "select", "remove"],
        ),
    ] {
        for m in methods {
            let e = raises(&format!("local c = {ctor}; c:{m}()"));
            assert!(e.contains("the path is required"), "{ctor} {m}: {e}");
        }
    }
}

#[test]
fn alias_edit_errors_use_the_given_keys() {
    let text = "r: &r [1]\nw: {x: 1, y: *r}\n";
    let e = raises(&format!("yaml.edit({text:?}):sort({{\"w\", \"y\"}})"));
    assert!(
        e.contains("w.y: expected") && e.contains("c:set({\"w\", \"y\"})"),
        "{e}"
    );
    let e = raises(&format!(
        "yaml.edit({text:?}):remove_anchor({{\"w\", \"y\"}})"
    ));
    assert!(
        e.contains("remove_anchor: w.y is an alias (*r) and has no anchor"),
        "{e}"
    );
}

#[test]
fn a_scalar_document_reads_as_its_value_and_empty_text_raises() {
    for text in [
        "\"foo\"",
        "\"foo\"\n",
        "---\n\"foo\"\n",
        "# c\n\"foo\"\n",
        "\n\n  \"foo\"  \n\n",
        "--- \"foo\"\n",
        "---\n# c\n\"foo\" # t\n...\n",
        "foo",
    ] {
        assert_eq!(
            eval(&format!(
                "local c = yaml.edit({text:?}); return tostring(c:has({{}})) .. c:parse({{}})"
            )),
            "truefoo",
            "{text:?}"
        );
    }
    for (text, want) in [
        ("", "the text holds no document"),
        ("# c\n", "the text holds no document"),
        ("\n\n", "the text holds no document"),
        ("---\n", "document 1 is empty"),
        ("---\n# c\n", "document 1 is empty"),
    ] {
        assert_eq!(
            eval(&format!("return tostring(yaml.edit({text:?}):has({{}}))")),
            "false"
        );
        let e = raises(&format!("yaml.edit({text:?}):parse({{}})"));
        assert!(e.contains(want), "{text:?}: {e}");
    }
}

#[test]
fn a_missing_path_is_reported_before_later_arguments() {
    for (ctor, methods) in [
        (
            "yaml.edit('a: 1')",
            &[
                "set",
                "set_raw",
                "insert",
                "insert_raw",
                "move",
                "set_comment",
                "set_anchor",
            ][..],
        ),
        (
            r#"json.edit('{"a": 1}')"#,
            &[
                "set",
                "set_raw",
                "insert",
                "insert_raw",
                "move",
                "set_comment",
            ][..],
        ),
        (
            "toml.edit('a = 1')",
            &[
                "set",
                "set_raw",
                "insert_raw",
                "rename_key",
                "restyle",
                "set_comment",
            ][..],
        ),
        (
            "hcl.edit('a = 1')",
            &["set", "set_raw", "insert", "insert_raw", "set_comment"][..],
        ),
    ] {
        for m in methods {
            let e = raises(&format!("local c = {ctor}; c:{m}()"));
            assert!(e.contains("the path is required"), "{ctor} {m}: {e}");
        }
    }
}

#[test]
fn move_and_rename_key_name_a_missing_argument() {
    for (script, want) in [
        (
            "toml.edit('[a]\\nx = 1\\n'):move({'a', 'x'})",
            "toml.edit: move: the target position is missing",
        ),
        (
            "toml.edit('[a]\\nx = 1\\n'):move({'a', 'x'}, 0)",
            "toml.edit: move: the target position must be an integer >= 1, got 0",
        ),
        (
            r#"json.edit('{"a": 1}'):rename_key({"a"})"#,
            "json.edit: rename_key: the new key is missing",
        ),
        (
            "yaml.edit('a: 1'):rename_key({'a'})",
            "yaml.edit: rename_key: the new key is missing",
        ),
        (
            r#"json.edit('[1, 2]'):move({1}, 0)"#,
            "json.edit: move: the target position must be an integer >= 1, got 0",
        ),
        (
            "hcl.edit('a = 1\\nb = 2\\n'):move({'a'})",
            "hcl.edit: move: the target position is missing",
        ),
        (
            "hcl.edit('a = 1\\nb = 2\\n'):move({'a'}, 0)",
            "hcl.edit: move: the target position must be an integer >= 1, got 0",
        ),
        (
            "hcl.edit('a = 1\\n'):rename_key({'a'})",
            "hcl.edit: rename_key: the new key is missing",
        ),
    ] {
        let e = raises(script);
        assert!(e.contains(want), "{script}: {e}");
    }
}
