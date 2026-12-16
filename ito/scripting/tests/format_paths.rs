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

const PORTS: &str =
    r#"local c = yaml.edit("ports:\n  200: ok\n  '300': s\n  ~: n\n  true: b\n  1.5: f\n")"#;

#[test]
fn yaml_typed_keys_address_non_string_keys() {
    let got = eval(&format!(
        r#"{PORTS}
        return table.concat({{
            c:parse({{"ports", yaml.int(200)}}),
            c:parse({{"ports", "300"}}),
            c:parse({{"ports", yaml.null()}}),
            c:parse({{"ports", yaml.bool(true)}}),
            c:parse({{"ports", yaml.float(1.5)}}),
            c:parse({{"ports", "300"}}),
            tostring(c:has({{"ports", yaml.int(404)}})),
        }}, ",")"#
    ));
    assert_eq!(got, "ok,s,n,b,f,s,false");
    let got = eval(&format!(
        r#"{PORTS}
        c:set({{"ports", yaml.int(200)}}, "changed")
         :insert({{"ports"}}, yaml.int(404), "nf")
         :rename_key({{"ports", yaml.int(404)}}, yaml.int(405))
         :remove({{"ports", yaml.null()}})
        return c:to_string()"#
    ));
    assert_eq!(
        got,
        "ports:\n  200: changed\n  '300': s\n  true: b\n  1.5: f\n  405: nf\n"
    );
}

#[test]
fn yaml_a_string_step_for_an_integer_key_says_how_to_address_it() {
    for call in [
        r#"c:parse({"ports", "200"})"#,
        r#"c:set({"ports", "200"}, 1)"#,
    ] {
        let e = raises(&format!("{PORTS}\n{call}"));
        assert_eq!(
            e,
            "runtime error: yaml.edit: no string key \"200\" at ports, but entry 1 has the \
             integer key yaml.int(200); address it with yaml.int(200) in the path (or by its \
             position, 1)",
            "{call}"
        );
    }
    let e = raises(&format!(r#"{PORTS} c:parse({{"ports", yaml.int(300)}})"#));
    assert!(e.contains("address it with \"300\" in the path"), "{e}");
    let e = raises(&format!(
        r#"{PORTS} c:insert({{"ports"}}, yaml.int(200), 1)"#
    ));
    assert!(
        e.contains("key yaml.int(200) already exists at ports"),
        "{e}"
    );
}

#[test]
fn bad_typed_keys_are_refused() {
    let e = raises(r#"yaml.edit("a: 1"):parse({yaml.seq{1}})"#);
    assert!(
        e.contains("only a string or a typed scalar") && e.contains("by its position"),
        "{e}"
    );

    let e = raises(r#"yaml.edit("a: 1"):parse({{key = 1}})"#);
    assert!(e.contains("is gone") && e.contains("yaml.int(200)"), "{e}");
    let e = raises(r#"yaml.edit("a: 1"):parse({{kee = 1}})"#);
    assert!(
        e.contains("unknown option `kee`") && e.contains("yaml.int(200)"),
        "{e}"
    );
    let e = raises(r#"json.edit("{}"):parse({{document = 1}})"#);
    assert!(
        e.contains("{document = n}, which is not a path step"),
        "{e}"
    );
}

#[test]
fn string_keyed_formats_refuse_a_typed_key() {
    for (open, fmt) in [
        (r#"json.edit('{"a": {"1": 2}}')"#, "JSON"),
        (r#"toml.edit('a = {"1" = 2}\n')"#, "TOML"),
        (r#"hcl.edit('a = {"1" = 2}\n')"#, "HCL"),
    ] {
        for call in [
            r#"c:parse({"a", yaml.int(1)})"#,
            r#"c:set({"a", yaml.int(1)}, 3)"#,
        ] {
            let e = raises(&format!("local c = {open}\n{call}"));
            assert!(
                e.contains(&format!(
                    "{fmt} keys are strings, so the integer key yaml.int(1) names nothing; use the string key \"1\""
                )),
                "{fmt} {call}: {e}"
            );
        }

        let got = eval(&format!(
            "local c = {open}\nreturn tostring(c:parse({{\"a\", \"1\"}}))"
        ));
        assert_eq!(got, "2", "{fmt}");
    }
}

#[test]
fn comments_read_write_and_remove_alike_in_every_format() {
    for (open, lead, bare) in [
        (
            r#"json.edit('{\n  "a": 1,\n  "b": 2\n}\n', {comments = true})"#,
            "// lead",
            "//",
        ),
        (r#"yaml.edit("a: 1\nb: 2\n")"#, "# lead", "#"),
        (r#"toml.edit("a = 1\nb = 2\n")"#, "# lead", "#"),
        (r#"hcl.edit("a = 1\nb = 2\n")"#, "# lead", "#"),
    ] {
        let got = eval(&format!(
            r#"local c = {open}
            local before = c:to_string()
            c:set_comment({{"a"}}, "lead"):set_trailing_comment({{"a"}}, "tr"):set_comment({{"b"}}, "")
            local text = c:to_string()
            local read = table.concat({{
                c:comment({{"a"}}), c:trailing_comment({{"a"}}),
                "[" .. c:comment({{"b"}}) .. "]",
                tostring(c:trailing_comment({{"b"}})), tostring(c:comment({{"nope"}})),
            }}, ",")
            c:remove_comment({{"a"}}):remove_trailing_comment({{"a"}}):remove_comment({{"b"}})
            return read .. "|" .. tostring(c:to_string() == before) .. "|" .. text"#
        ));
        let (read, rest) = got.split_once('|').unwrap();
        let (restored, text) = rest.split_once('|').unwrap();
        assert_eq!(read, "lead,tr,[],nil,nil", "{open}");
        assert_eq!(restored, "true", "{open}");
        assert!(text.contains(lead), "{open}: {text}");
        assert!(
            text.lines().any(|l| l.trim() == bare),
            "{open}: a bare marker for \"\": {text}"
        );
    }
}

#[test]
fn path_errors_are_worded_alike() {
    for (open, fmt) in [
        (r#"json.edit('{"a": [1, 2]}')"#, "json"),
        (r#"yaml.edit("a: [1, 2]\n")"#, "yaml"),
        (r#"toml.edit("a = [1, 2]\n")"#, "toml"),
        (r#"hcl.edit("a = [1, 2]\n")"#, "hcl"),
    ] {
        let e = raises(&format!("local c = {open}\nc:remove({{\"nope\"}})"));
        assert_eq!(e, format!("runtime error: {fmt}.edit: nothing at nope"));
        let e = raises(&format!("local c = {open}\nc:remove({{\"a\", 5}})"));
        assert_eq!(
            e,
            format!("runtime error: {fmt}.edit: index 5 is out of range for the 2 items at a")
        );
        let e = raises(&format!("local c = {open}\nc:parse({{\"a\", 0}})"));
        assert!(e.contains("bad path (element 2 is 0"), "{fmt}: {e}");
    }
}
