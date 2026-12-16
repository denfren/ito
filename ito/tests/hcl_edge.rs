use mlua::{Lua, Value};

fn lua() -> Lua {
    let lua = Lua::new();
    ito::scripting::hcl::register(&lua).unwrap();
    ito::scripting::null::register(&lua).unwrap();
    ito::scripting::codec::register_array(&lua).unwrap();
    ito::scripting::yaml::register(&lua).unwrap();
    lua
}

fn eval_str(subject: &str, script: &str) -> Result<String, String> {
    let lua = lua();
    lua.globals()
        .set("subject", lua.create_string(subject).unwrap())
        .unwrap();
    lua.load(script)
        .eval::<Value>()
        .map(|v| match v {
            Value::String(s) => s.to_string_lossy().to_string(),
            Value::Boolean(b) => b.to_string(),
            Value::Integer(i) => i.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Nil => "nil".to_string(),
            Value::LightUserData(_) => "null".to_string(),
            other => format!("{other:?}"),
        })
        .map_err(|e| e.to_string())
}

fn ok(subject: &str, script: &str) -> String {
    eval_str(subject, script).unwrap_or_else(|e| {
        panic!("expected ok, got error: {e}\nsubject: {subject:?}\nscript: {script}")
    })
}

fn err(subject: &str, script: &str) -> String {
    match eval_str(subject, script) {
        Ok(v) => panic!("expected error, got ok: {v:?}\nsubject: {subject:?}\nscript: {script}"),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// Parsing edge cases (HCL native syntax, default strict options)
// ---------------------------------------------------------------------------

#[test]
fn parse_number_spellings_and_big_numbers() {
    // Valid decimal number forms
    assert_eq!(
        ok(
            "a = 0\nb = -0\n",
            "local v = hcl.parse(subject) return tostring(v.a) .. ',' .. tostring(v.b)"
        ),
        "0,0"
    );
    assert_eq!(ok("a = 01\n", "return hcl.parse(subject).a"), "1");
    assert_eq!(
        ok("a = 12345678901234567890\n", "return hcl.parse(subject).a"),
        "${12345678901234567890}"
    );
    assert_eq!(
        ok("a = -9007199254740993\n", "return hcl.parse(subject).a"),
        "${-9007199254740993}"
    );
    assert_eq!(ok("a = 1e999\n", "return hcl.parse(subject).a"), "${1e999}");
    assert_eq!(
        ok(
            "a = 9007199254740992\n",
            "return tostring(hcl.parse(subject).a)"
        ),
        "9007199254740992"
    );

    // Malformed or non-HCL numeric syntax must be refused, not silently reinterpreted
    for bad in [
        "a = .5\n",
        "a = 1.\n",
        "a = +1\n",
        "a = 0x10\n",
        "a = 1_000\n",
        "a = 1e\n",
        "a = 1e+\n",
    ] {
        let e = err(bad, "return hcl.parse(subject)");
        assert!(e.contains("hcl.parse:"), "{bad:?}: {e}");
    }
}

#[test]
fn bug_parse_duplicate_object_key_accepted_by_default() {
    // docs: duplicate_keys default "error" covers object keys, not only attributes
    err("a = { k = 1, k = 2 }\n", "return hcl.parse(subject)");
}

#[test]
fn bug_parse_block_type_with_inconsistent_label_counts() {
    // docs: "a block type used with different numbers of labels" is an error
    err(
        "x \"a\" {}\nx \"b\" \"c\" {}\n",
        "return hcl.parse(subject)",
    );
}

#[test]
fn bug_parse_underflowing_float_becomes_zero_instead_of_template() {
    // 1e999 is preserved as "${1e999}" because Luau cannot hold it exactly;
    // 1e-999 underflows to zero, silently losing a nonzero boolean value.
    assert_eq!(
        ok("a = 1e-999\n", "return hcl.parse(subject).a"),
        "${1e-999}"
    );
}

#[test]
fn parse_strings_escapes_and_templates() {
    assert_eq!(
        ok(
            r#"a = "\n\t\r\"\\\u0041\U0001F600""#,
            "return hcl.parse(subject).a"
        ),
        "\n\t\r\"\\A😀"
    );
    // Template sequences are kept as written in the JSON-syntax string form
    assert_eq!(
        ok(r#"a = "pre-${var.x}-post""#, "return hcl.parse(subject).a"),
        "pre-${var.x}-post"
    );
    assert_eq!(
        ok(
            r#"a = "%{ if true }x%{ endif }""#,
            "return hcl.parse(subject).a"
        ),
        "%{ if true }x%{ endif }"
    );
    assert_eq!(ok(r#"a = "$${x}""#, "return hcl.parse(subject).a"), "$${x}");
    assert_eq!(ok(r#"a = "%%{x}""#, "return hcl.parse(subject).a"), "%%{x}");
    assert_eq!(ok(r#"a = "var.x""#, "return hcl.parse(subject).a"), "var.x");
    assert_eq!(
        ok(r#"a = "${x ? 1 : 2}""#, "return hcl.parse(subject).a"),
        "${x ? 1 : 2}"
    );

    // Bad escapes and unknown template constructs must be refused
    for bad in [
        r#"a = "\q""#,
        r#"a = "\x41""#,
        r#"a = "\u12""#,
        r#"a = "\uD800""#,
        r#"a = "\U00110000""#,
        "a = \"line\nbreak\"\n",
    ] {
        let e = err(bad, "return hcl.parse(subject)");
        assert!(e.contains("hcl.parse:"), "{bad:?}: {e}");
    }
}

#[test]
fn parse_heredocs_and_indentation() {
    assert_eq!(
        ok(
            "a = <<EOT\nhello ${x}\nEOT\n",
            "return hcl.parse(subject).a"
        ),
        "hello ${x}\n"
    );
    assert_eq!(
        ok("a = <<-EOT\n    hi\n  EOT\n", "return hcl.parse(subject).a"),
        "hi\n"
    );
    // Interpolation and directives in a heredoc still read as template text
    assert_eq!(
        ok(
            "a = <<EOT\nx %{ if y }z%{ endif }\nEOT\n",
            "return hcl.parse(subject).a"
        ),
        "x %{ if y }z%{ endif }\n"
    );
    // Closing marker must start its line and not have trailing content
    for bad in ["a = <<EOT\nhi\nEOT trailing\n", "a = <<EOT\nhi\n"] {
        let e = err(bad, "return hcl.parse(subject)");
        assert!(e.contains("hcl.parse:"), "{bad:?}: {e}");
    }
    // EOF-terminated heredoc: HCL's grammar requires the closing marker to end a line
    err("a = <<EOT\nhi\nEOT", "return hcl.parse(subject)");
}

#[test]
fn parse_structure_conflicts_and_duplicate_keys() {
    // Attribute and block with the same name
    err("a = 1\na {}\n", "return hcl.parse(subject)");
    err("a {}\na = 1\n", "return hcl.parse(subject)");
    // Block type/labels used inconsistently
    err("x {}\nx \"a\" {}\n", "return hcl.parse(subject)");
    err(
        "x \"a\" {}\nx \"a\" \"b\" {}\n",
        "return hcl.parse(subject)",
    );
    // Duplicate object keys are refused by default
    // Labels are part of the block's identity: same type+label repeated is an array
    assert_eq!(
        ok(
            "x \"a\" { n = 1 }\nx \"a\" { n = 2 }\n",
            "local v = hcl.parse(subject) return #v.x.a .. ':' .. v.x.a[1].n .. v.x.a[2].n"
        ),
        "2:12"
    );
    // Different label counts / duplicate attribute handling
    err("a = 1\na = 2\n", "return hcl.parse(subject)");
    assert_eq!(
        ok(
            "a = 1\na = 2\n",
            "return hcl.parse(subject, {duplicate_keys = 'first'}).a"
        ),
        "1"
    );
    assert_eq!(
        ok(
            "a = 1\na = 2\n",
            "return hcl.parse(subject, {duplicate_keys = 'last'}).a"
        ),
        "2"
    );
    assert_eq!(
        ok(
            "a = { k = 1, k = 2 }\n",
            "return hcl.parse(subject, {duplicate_keys = 'last'}).a.k"
        ),
        "2"
    );
}

#[test]
fn parse_objects_keys_comments_and_max_depth() {
    // Hyphens and keywords are valid bare identifiers in HCL
    assert_eq!(
        ok(
            "a = { a-b = 1, null = 2, true = 3, for = 4 }\n",
            "local v = hcl.parse(subject).a return v['a-b'] .. v['null'] .. v['true'] .. v['for']"
        ),
        "1234"
    );
    // Comments are accepted in all whitespace positions
    assert_eq!(
        ok(
            "a = /* x */ [1, // y\n 2] // z\n",
            "local v = hcl.parse(subject) return v.a[1] .. ':' .. v.a[2]"
        ),
        "1:2"
    );
    // max_depth counts the root body as the first level
    err("a = [[1]]\n", "return hcl.parse(subject, {max_depth = 2})");
    assert_eq!(
        ok(
            "a = [[1]]\n",
            "return hcl.parse(subject, {max_depth = 3}).a[1][1]"
        ),
        "1"
    );
    err(
        "a = [[[1]]]\n",
        "return hcl.parse(subject, {max_depth = 3})",
    );
    // Option validation
    err("", "return hcl.parse(subject, {max_depth = 0})");
    err("", "return hcl.parse(subject, {max_depth = 1.5})");
    err("", "return hcl.parse(subject, {duplicate_keys = 'keep'})");
    err("", "return hcl.parse(subject, {unknown = true})");
    err("", "return hcl.parse(subject, 42)");
}

#[test]
fn parse_templates_and_blocks_are_marked_correctly() {
    // Arrays carry the array marker; maps do not
    assert_eq!(
        ok(
            "a = [1]\ne = []\nm = {}\n",
            "local v = hcl.parse(subject) return tostring(getmetatable(v.a) ~= nil) .. tostring(getmetatable(v.e) ~= nil) .. tostring(getmetatable(v.m) ~= nil) .. tostring(getmetatable(v) ~= nil)"
        ),
        "truetruefalsefalse"
    );
    // Empty blocks vanish from the parsed value but still parse
    assert_eq!(
        ok(
            "b {}\n",
            "local v = hcl.parse(subject) return tostring(next(v.b) == nil)"
        ),
        "true"
    );
    // Nested unlabeled and labeled blocks
    assert_eq!(
        ok(
            "locals { a = 1 }\nresource \"t\" \"n\" { ami = \"x\" }\n",
            "local v = hcl.parse(subject) return v.locals.a .. v.resource.t.n.ami"
        ),
        "1x"
    );
}

// ---------------------------------------------------------------------------
// Serialization edge cases (hcl.to_string / hcl.to_body_string)
// ---------------------------------------------------------------------------

#[test]
fn to_string_round_trip_and_errors() {
    // Strings with quotes, newlines and control chars round-trip
    assert_eq!(
        ok(
            "",
            r#"local s = "a\"b\n\t\\"
               local out = hcl.to_string(s)
               local v = hcl.parse("x = " .. out).x
               return v == s and "same" or ("mismatch: " .. v)"#
        ),
        "same"
    );
    // Keys needing quoting in objects are written as quoted object keys
    let out = ok("", r#"return hcl.to_string({["a b"] = 1, ["1x"] = 2})"#);
    assert!(out.contains("\"a b\"") && out.contains("\"1x\""), "{out}");
    // Body writer requires identifier top-level keys
    err("", r#"return hcl.to_body_string({["a b"] = 1})"#);
    assert_eq!(
        ok("", r#"return hcl.to_body_string({a = "x"})"#),
        "a = \"x\"\n"
    );
    err("", "return hcl.to_string(0/0)");
    err("", "return hcl.to_string(1/0)");
    err("", "return hcl.to_string(-1/0)");
    err("", "return hcl.to_string({a = {b = 0/0}})");
    err("", "return hcl.to_string(table.array({1, 2/0}))");
    // Layout options validated
    err("", "return hcl.to_string({}, {indent = 17})");
    err("", "return hcl.to_string({}, {newline = 'cr'})");
    err("", "return hcl.to_string({}, {unknown = true})");
}

#[test]
fn bug_to_string_round_trip_template_markers() {
    // A literal string containing `${` or `%{` must parse back to the same string;
    // currently to_string adds an extra `$`, so each round-trip grows the value.
    for s in ["${x}", "$${x}", "pre-${x}-post", "%{x}", "%%{x}"] {
        let script = format!(
            r#"local s = {:?}
               local out = hcl.to_string(s)
               local back = hcl.parse("x = " .. out).x
               return out .. " => " .. back"#,
            s
        );
        let out = ok("", &script);
        assert!(out.ends_with(&format!(" => {s}")), "not preserved: {out}");
    }
}

#[test]
fn to_body_string_and_layout_formatting() {
    assert_eq!(
        ok(
            "",
            r#"return hcl.to_body_string({b = 2, a = {c = 3}}, {align_equals = true, indent = 4, newline = "crlf"})"#
        ),
        "a = {\r\n    c = 3\r\n}\r\nb = 2\r\n"
    );
    // Alignment only joins consecutive simple attribute lines
    let out = ok(
        "",
        r#"return hcl.to_body_string({short = 1, longer = 2, block = {x = 1}}, {align_equals = true})"#,
    );
    assert!(
        out.contains("short  = 1") && out.contains("longer = 2"),
        "{out}"
    );
}

// ---------------------------------------------------------------------------
// Editing (hcl.edit) edge cases
// ---------------------------------------------------------------------------

#[test]
fn edit_root_and_path_addressing() {
    let doc = "a = 1\nb = { x = 2 }\nresource \"t\" \"n\" { ami = \"x\" }\n";
    // Dotted strings are literal keys, not paths
    assert_eq!(
        ok(
            "a = { \"a.b\" = 1 }\n",
            "return hcl.edit(subject):parse({'a', 'a.b'})"
        ),
        "1"
    );
    assert_eq!(
        ok(
            "a = { \"a.b\" = 1 }\n",
            "return tostring(hcl.edit(subject):parse({'a.b'}))"
        ),
        "nil"
    );
    // Block paths need a list step with all labels
    err(
        doc,
        "return hcl.edit(subject):parse({{'resource','t'}, 'ami'})",
    );
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject):parse({{'resource','t','n'}, 'ami'})"
        ),
        "x"
    );
    assert_eq!(
        ok(
            doc,
            "return tostring(hcl.edit(subject):has({{'resource','t','n'}}))"
        ),
        "true"
    );
    // The document and blocks are not values
    err(doc, "return hcl.edit(subject):parse({})");
    err(
        doc,
        "return hcl.edit(subject):parse({{'resource','t','n'}})",
    );
    // Missing paths read nil/false; edits raise
    assert_eq!(
        ok(doc, "return tostring(hcl.edit(subject):parse({'nope'}))"),
        "nil"
    );
    assert_eq!(
        ok(doc, "return tostring(hcl.edit(subject):get({'nope'}))"),
        "nil"
    );
    err(doc, "return hcl.edit(subject):set({'nope', 'x'}, 1)");
    // Bad path steps
    err(doc, "return hcl.edit(subject):parse({true})");
    err(doc, "return hcl.edit(subject):parse({0})");
    err(
        doc,
        "return hcl.edit(subject):parse({{'resource','t','n','extra'}, 'ami'})",
    );
}

#[test]
fn bug_edit_has_partial_block_step_raises_instead_of_false() {
    // docs: a block step that left out a label is a mistake, but `has` stays false
    let doc = "resource \"t\" \"n\" { ami = \"x\" }\n";
    assert_eq!(
        ok(doc, "return tostring(hcl.edit(subject):has({'resource'}))"),
        "false"
    );
}

#[test]
fn edit_block_filters_ambiguity_and_creation() {
    let doc = "provider \"aws\" {\n  alias = \"a\"\n  region = \"x\"\n}\nprovider \"aws\" {\n  alias = \"b\"\n  region = \"y\"\n}\n";
    // Unfiltered block step matches several: read raises / has true / select lists all
    err(
        doc,
        "return hcl.edit(subject):parse({{'provider','aws'}, 'region'})",
    );
    assert_eq!(
        ok(
            doc,
            "return tostring(hcl.edit(subject):has({{'provider','aws'}}))"
        ),
        "true"
    );
    assert_eq!(
        ok(
            doc,
            "return #hcl.edit(subject):select({{'provider', hcl.any}})"
        ),
        "2"
    );
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject):parse({{'provider','aws', where = {alias = 'b'}}, 'region'})"
        ),
        "y"
    );
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject):parse({{'provider','aws', nth = 1}, 'region'})"
        ),
        "x"
    );
    assert_eq!(
        ok(
            doc,
            "return #hcl.edit(subject):select({{'provider','aws', has_not = {'alias'}}})"
        ),
        "0"
    );
    // Filters are validated
    err(
        doc,
        "return hcl.edit(subject):select({{'provider','aws', where = 1}})",
    );
    // Creation requires an exact, unfiltered block step
    err(
        doc,
        "return hcl.edit(subject):set({{'provider','aws', where = {alias = 'c'}, 'x'}}, 1)",
    );
    // Missing top-level block is never created
    err(
        "a = 1\n",
        "return hcl.edit(subject):set({{'resource','t','n'}, 'x'}, 1)",
    );
    // Nested missing block is created only under an existing parent block
    assert_eq!(
        ok(
            "resource \"t\" \"n\" {\n}\n",
            "return hcl.edit(subject):set({{'resource','t','n'}, {'timeouts'}, 'create'}, '5m'):to_string()"
        ),
        "resource \"t\" \"n\" {\n  timeouts {\n    create = \"5m\"\n  }\n}\n"
    );
    // nth = 2 cannot create a missing block
    err(
        "resource \"t\" \"n\" {}\n",
        "return hcl.edit(subject):set({{'resource','t','n'}, {'timeouts', nth = 2}, 'x'}, 1)",
    );
}

#[test]
fn edit_get_and_parse_expressions_and_big_numbers() {
    let doc = "a = 9007199254740993\nb = var.x + 1\nc = [1, 9007199254740993]\nd = \"lit\"\n";
    // Big int keeps digits in get, refuses parse; copying preserves text
    assert_eq!(
        ok(doc, "return tostring(hcl.edit(subject):get({'a'}))"),
        "9007199254740993"
    );
    err(doc, "return hcl.edit(subject):parse({'a'})");
    assert_eq!(
        ok(
            doc,
            "local c = hcl.edit(subject) c:set({'e'}, c:get({'a'})) return c:to_string()"
        ),
        "a = 9007199254740993\nb = var.x + 1\nc = [1, 9007199254740993]\nd = \"lit\"\ne = 9007199254740993\n"
    );
    // Expressions keep their text and parse as "${...}" templates
    assert_eq!(
        ok(doc, "return hcl.edit(subject):get_raw({'b'})"),
        "var.x + 1"
    );
    assert_eq!(
        ok(doc, "return hcl.edit(subject):parse({'b'})"),
        "${var.x + 1}"
    );
    // Path into a call/reference is a place error, not absent
    err(
        "a = merge(var.x, {k = 1})\n",
        "return hcl.edit(subject):parse({'a', 'k'})",
    );
    err(
        "a = merge(var.x, {k = 1})\n",
        "return hcl.edit(subject):get_raw({'a', 'k'})",
    );
    err(
        "a = \"string\"\n",
        "return hcl.edit(subject):parse({'a', 1})",
    );
    // get_raw does not include trailing comment
    assert_eq!(
        ok("a = 1 # tail\n", "return hcl.edit(subject):get_raw({'a'})"),
        "1"
    );
    assert_eq!(
        ok("a = 1\n", "return hcl.edit(subject):get_raw({})"),
        "a = 1\n"
    );
}

#[test]
fn edit_set_insert_raw_and_type_validation() {
    // set literal escapes template marker; set_raw keeps expression text
    assert_eq!(
        ok(
            "a = 1\n",
            "return hcl.edit(subject):set({'a'}, '${var.x}'):to_string()"
        ),
        "a = \"$${var.x}\"\n"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return hcl.edit(subject):set_raw({'a'}, 'var.x'):to_string()"
        ),
        "a = var.x\n"
    );
    // nil is refused; null sentinel writes null
    err("a = 1\n", "return hcl.edit(subject):set({'a'}, nil)");
    assert_eq!(
        ok(
            "a = 1\n",
            "return hcl.edit(subject):set({'a'}, null):to_string()"
        ),
        "a = null\n"
    );
    // Insert at 1-based positions; out of range / wrong types fail
    assert_eq!(
        ok(
            "xs = [1, 3]\n",
            "return hcl.edit(subject):insert({'xs'}, 2, 2):to_string()"
        ),
        "xs = [1, 2, 3]\n"
    );
    err(
        "xs = [1, 2]\n",
        "return hcl.edit(subject):insert({'xs'}, 4, 9)",
    );
    err(
        "xs = [1, 2]\n",
        "return hcl.edit(subject):insert({'xs'}, 0, 9)",
    );
    err(
        "xs = [1, 2]\n",
        "return hcl.edit(subject):insert({'xs'}, 1.5, 9)",
    );
    err("a = 1\n", "return hcl.edit(subject):insert({}, 'a', 2)");
    // insert_raw validates the expression text as one expression
    err(
        "a = 1\n",
        "return hcl.edit(subject):insert_raw({'b'}, '1 2')",
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_raw({'a'}, 'var.x # comment')",
    );
    // Refused edits leave text unchanged
    assert_eq!(
        ok(
            "a = 1\n",
            "local c = hcl.edit(subject) pcall(function() c:set_raw({'a'}, '1 2') end) return c:to_string()"
        ),
        "a = 1\n"
    );
}

#[test]
fn edit_rename_remove_move_sort_edge_cases() {
    // Rename attributes/object keys, reject invalid identifiers and block strings
    assert_eq!(
        ok(
            "a = 1\n",
            "return hcl.edit(subject):rename_key({'a'}, 'b'):to_string()"
        ),
        "b = 1\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1 }\n",
            "return hcl.edit(subject):rename_key({'a','x'}, 'y'):to_string()"
        ),
        "a = { y = 1 }\n"
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):rename_key({'a'}, '1x')",
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):rename_key({'a'}, 'b c')",
    );
    err(
        "a = 1\nb = 2\n",
        "return hcl.edit(subject):rename_key({'a'}, 'b')",
    );
    // Block rename takes list of type+labels
    assert_eq!(
        ok(
            "b \"x\" {}\n",
            "return hcl.edit(subject):rename_key({{'b','x'}}, {'c'}):to_string()"
        ),
        "c {}\n"
    );
    err(
        "b \"x\" {}\n",
        "return hcl.edit(subject):rename_key({{'b','x'}}, 'c')",
    );
    err(
        "b \"x\" {}\n",
        "return hcl.edit(subject):rename_key({{'b','x'}}, {1})",
    );
    // Move validation and comment-preserving removal
    err("a = 1\nb = 2\n", "return hcl.edit(subject):move({'a'}, 0)");
    err("a = 1\nb = 2\n", "return hcl.edit(subject):move({'a'}, 3)");
    assert_eq!(
        ok(
            "a = 1\nb = 2\n",
            "return hcl.edit(subject):move({'a'}, 2):to_string()"
        ),
        "b = 2\na = 1\n"
    );
    assert_eq!(
        ok(
            "# lead\na = 1 # tail\n\nb = 2\n",
            "return hcl.edit(subject):remove({'a'}, {comment = false}):to_string()"
        ),
        "# lead\n\nb = 2\n"
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):remove({'a'}, {comment = 'yes'})",
    );
    err("a = 1\n", "return hcl.edit(subject):remove({'missing'})");
}

#[test]
fn bug_edit_sort_comparator_accepts_non_bool_as_truthy() {
    // json.edit refuses non-boolean comparator results; hcl.edit must too
    let e = err(
        "b = 1\na = 2\n",
        "return hcl.edit(subject):sort({}, function() return 1 end)",
    );
    assert!(e.contains("boolean"), "{e}");
}

#[test]
fn edit_sort_arrays_objects_and_blocks() {
    assert_eq!(
        ok(
            "b = 1\na = 2\n",
            "return hcl.edit(subject):sort({}):to_string()"
        ),
        "a = 2\nb = 1\n"
    );
    assert_eq!(
        ok(
            "a = { b = 1, a = 2 }\n",
            "return hcl.edit(subject):sort({'a'}):to_string()"
        ),
        "a = { a = 2, b = 1 }\n"
    );
    // Sorting an array must fail
    err("xs = [3, 1, 2]\n", "return hcl.edit(subject):sort({'xs'})");
    // Comparator error and re-entrancy leave the document intact
    assert_eq!(
        ok(
            "b = 1\na = 2\n",
            "local c = hcl.edit(subject) pcall(function() c:sort({}, function() error('boom') end) end) return c:to_string()"
        ),
        "b = 1\na = 2\n"
    );
    err(
        "b = 1\na = 2\n",
        "local c = hcl.edit(subject) return c:sort({}, function(a,b) local _ = c:has({'a'}) return a < b end)",
    );
    // Sort a body that contains blocks and attributes
    let doc = "z = 1\nresource \"t\" \"n\" {}\na = 2\n";
    let out = ok(doc, "return hcl.edit(subject):sort({}):to_string()");
    assert!(
        out.contains("a = 2") && out.contains("z = 1") && out.contains("resource"),
        "{out}"
    );
}

#[test]
fn edit_comments_trivia_and_validation() {
    // Comment reads/writes preserve marker spacing; bare comment reads ""
    let doc = "#old\nb = 1  #tail\n";
    assert_eq!(ok(doc, "return hcl.edit(subject):comment({'b'})"), "old");
    assert_eq!(
        ok(doc, "return hcl.edit(subject):trailing_comment({'b'})"),
        "tail"
    );
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject):set_comment({'b'}, 'new'):to_string()"
        ),
        "#new\nb = 1  #tail\n"
    );
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject):set_trailing_comment({'b'}, 'new'):to_string()"
        ),
        "#old\nb = 1  #new\n"
    );
    // Block key comments
    let bdoc = "resource \"t\" \"n\" { # key\n  a = 1\n}\n";
    assert_eq!(
        ok(
            bdoc,
            "return hcl.edit(subject):key_comment({{'resource','t','n'}})"
        ),
        "key"
    );
    assert_eq!(
        ok(
            bdoc,
            "return hcl.edit(subject):set_key_comment({{'resource','t','n'}}, 'new'):to_string()"
        ),
        "resource \"t\" \"n\" { # new\n  a = 1\n}\n"
    );
    // Key comments only apply to blocks
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_key_comment({'a'}, 'x')",
    );
    // Comment text with line break or closing block marker refused
    err(
        "/* old */\na = 1\n",
        "return hcl.edit(subject):set_comment({'a'}, 'bad */ text')",
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_comment({'a'}, 'a\nb')",
    );
    // Missing vs nil comment text
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_comment({'a'}, nil)",
    );
    // Trivia validation
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_trivia_before({'a'}, {'x'})",
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_trivia_before({'a'}, {'a = 2'})",
    );
    err(
        "a = 1\n",
        "return hcl.edit(subject):set_trivia_before({'a'}, nil)",
    );
    // Trivia round-trip is byte-identical
    let tdoc = "# head\n\na = 1\n\n# lead\nb = 2\n# foot\n";
    assert_eq!(
        ok(
            tdoc,
            "local c = hcl.edit(subject)
             c:set_trivia_before({'a'}, c:trivia_before({'a'}))
              :set_trivia_after({'a'}, c:trivia_after({'a'}))
              :set_trivia_before({'b'}, c:trivia_before({'b'}))
              :set_trivia_after({'b'}, c:trivia_after({'b'}))
             return c:to_string()"
        ),
        tdoc
    );
}

#[test]
fn edit_views_and_layout_edge_cases() {
    let doc = "resource \"t\" \"n\" {\n  a = 1\n  b = 2\n}\nxs = [3, 4]\n";
    // A view is a coordinate; renaming a block moves it with the block
    assert_eq!(
        ok(
            doc,
            "local c = hcl.edit(subject)
             local v = c:at({{'resource','t','n'}})
             v:rename_key({}, {'resource','t','z'}):set({'a'}, 9)
             return c:parse({{'resource','t','z'}, 'a'}) .. ':' .. v:labels()[1]"
        ),
        "9:t"
    );
    // items() lists children in source order; labels() distinguishes blocks
    assert_eq!(
        ok(
            doc,
            "local c = hcl.edit(subject)
             local xs = c:items({})
             return #xs .. ':' .. tostring(xs[1]:labels()[1]) .. ':' .. xs[2]:key()"
        ),
        "2:t:xs"
    );
    // Views cannot render text; missing/stale places use absolute paths
    err(doc, "return hcl.edit(subject):at({'xs'}):to_string()");
    let stale = err(
        "a = 1\nb = 2\n",
        "local c = hcl.edit(subject) local v = c:at({'a'}) c:remove({'a'}) return v:parse()",
    );
    assert!(stale.contains("nothing at a"), "{stale}");
    err("a = 1\n", "return hcl.edit(subject):items({'a'})");
    // Layout applies to the shared text from any cursor and to later writes
    assert_eq!(
        ok(
            "a = 1\n",
            "local c = hcl.edit(subject) c:at({'a'}):layout({indent = 4, newline = 'crlf'}) c:set({'b'}, 2) return c:to_string():gsub('\\r\\n', '<CRLF>')"
        ),
        "a = 1\nb = 2<CRLF>"
    );
    // Path of a block view round-trips and includes nth when twin blocks exist
    let twins = "resource \"t\" \"n\" { a = 1 }\nresource \"t\" \"n\" { a = 2 }\n";
    assert_eq!(
        ok(
            twins,
            "local c = hcl.edit(subject)
             local vs = c:select({{'resource','t','n'}})
             local p = vs[2]:path()
             return #vs .. ':' .. tostring(c:parse({{'resource','t','n', nth = 2}, 'a'})) .. ':' .. tostring(p[1].nth)"
        ),
        "2:2:2"
    );
}

#[test]
fn edit_duplicate_keys_and_options() {
    let doc = "a = 1\na = 2\n";
    // Default reads refuse a repeated key; first/last read one; edits always refuse
    err(doc, "return hcl.edit(subject):parse({'a'})");
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject, {duplicate_keys='first'}):parse({'a'})"
        ),
        "1"
    );
    assert_eq!(
        ok(
            doc,
            "return hcl.edit(subject, {duplicate_keys='last'}):parse({'a'})"
        ),
        "2"
    );
    err(
        doc,
        "return hcl.edit(subject, {duplicate_keys='first'}):set({'a'}, 3)",
    );
    err(
        doc,
        "return hcl.edit(subject, {duplicate_keys='last'}):set({'a'}, 3)",
    );
    // Positioning still addresses one repeated entry
    assert_eq!(ok(doc, "return hcl.edit(subject):parse({2})"), "2");
    err(
        doc,
        "return hcl.edit(subject, {duplicate_keys='maybe'}):parse({'a'})",
    );
    err(doc, "return hcl.edit(subject, {max_depth = 0})");
}

#[test]
fn builder_and_typed_expressions_edge_cases() {
    // Builder rounds through edit and escapes comments/strings
    let out = ok(
        "",
        r#"local b = hcl.builder()
             :with_attribute("region", "eu\"x")
             :with_block(hcl.block("resource"):with_label("t"):with_label("n")
               :with_comment("hi"):with_attribute("ami", "x"))
           return b:to_string()"#,
    );
    assert!(
        out.contains("region = \"eu\\\"x\"") && out.contains("# hi"),
        "{out}"
    );
    // Builder name validation
    err("", "return hcl.builder():with_attribute('a b', 1)");
    err("", "return hcl.builder():with_attribute('1x', 1)");
    err("", "return hcl.block('bad name'):to_string()");
    // Typed expression constructors validate identifiers/operators
    err("", "return hcl.traversal('a b')");
    err("", "return hcl.traversal('1x')");
    err("", "return hcl.unop('??', 1)");
    err(
        "",
        "return hcl.binop('&&', hcl.traversal('a'), hcl.traversal('b'))",
    );
    // Traversal with attribute names and call render/parse
    assert_eq!(
        ok(
            "",
            "return hcl.to_string({x = hcl.traversal('var'):attr('x')})"
        ),
        "{\n  x = var.x\n}"
    );
    assert_eq!(
        ok(
            "",
            "return hcl.to_string({x = hcl.call('f', hcl.traversal('a'), 2)})"
        ),
        "{\n  x = f(a, 2)\n}"
    );
}
// ---------------------------------------------------------------------------
// Cardinality transitions: 0 <-> 1 <-> 2 for lists and maps
// ---------------------------------------------------------------------------

#[test]
fn edit_cardinality_list_and_map_transitions() {
    // List: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "xs = []\n",
            "return hcl.edit(subject):insert({'xs'}, nil, 1):to_string()"
        ),
        "xs = [1]\n"
    );
    assert_eq!(
        ok(
            "xs = []\n",
            "return hcl.edit(subject):set({'xs', 1}, 1):to_string()"
        ),
        "xs = [1]\n"
    );
    assert_eq!(
        ok(
            "xs = []\n",
            "local c = hcl.edit(subject) c:insert({'xs'}, nil, 1) c:insert({'xs'}, nil, 2) return c:to_string()"
        ),
        "xs = [1, 2]\n"
    );
    assert_eq!(
        ok(
            "xs = []\n",
            "local c = hcl.edit(subject) c:insert({'xs'}, nil, 1) c:insert({'xs'}, nil, 2) c:remove({'xs', 1}) return c:to_string()"
        ),
        "xs = [2]\n"
    );
    assert_eq!(
        ok(
            "xs = [1]\n",
            "return hcl.edit(subject):insert({'xs'}, nil, 2):to_string()"
        ),
        "xs = [1, 2]\n"
    );
    assert_eq!(
        ok(
            "xs = [1]\n",
            "return hcl.edit(subject):remove({'xs', 1}):to_string()"
        ),
        "xs = []\n"
    );
    assert_eq!(
        ok(
            "xs = [ 1 ]\n",
            "return hcl.edit(subject):insert({'xs'}, nil, 2):to_string()"
        ),
        "xs = [ 1, 2 ]\n"
    );
    assert_eq!(
        ok(
            "xs = [ 1 ]\n",
            "return hcl.edit(subject):remove({'xs', 1}):to_string()"
        ),
        "xs = [ ]\n"
    );

    // Map: empty -> one -> two -> one -> empty
    assert_eq!(
        ok(
            "a = {}\n",
            "return hcl.edit(subject):insert({'a'}, 'x', 1):to_string()"
        ),
        "a = {x = 1}\n"
    );
    assert_eq!(
        ok(
            "a = {}\n",
            "return hcl.edit(subject):set({'a', 'x'}, 1):to_string()"
        ),
        "a = {x = 1}\n"
    );
    assert_eq!(
        ok(
            "a = {}\n",
            "local c = hcl.edit(subject) c:insert({'a'}, 'x', 1) c:insert({'a'}, 'y', 2) return c:to_string()"
        ),
        "a = {x = 1, y = 2}\n"
    );
    assert_eq!(
        ok(
            "a = {}\n",
            "local c = hcl.edit(subject) c:insert({'a'}, 'x', 1) c:insert({'a'}, 'y', 2) c:remove({'a', 'x'}) return c:to_string()"
        ),
        "a = {y = 2}\n"
    );
    assert_eq!(
        ok(
            "a = {x = 1}\n",
            "return hcl.edit(subject):insert({'a'}, 'y', 2):to_string()"
        ),
        "a = {x = 1, y = 2}\n"
    );
    assert_eq!(
        ok(
            "a = {x = 1}\n",
            "return hcl.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = {}\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1 }\n",
            "return hcl.edit(subject):insert({'a'}, 'y', 2):to_string()"
        ),
        "a = { x = 1, y = 2 }\n"
    );
    assert_eq!(
        ok(
            "a = { x = 1 }\n",
            "return hcl.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = { }\n"
    );

    // Compact/multiline empty block and single-attribute inside a block
    assert_eq!(
        ok(
            "b {}\n",
            "return hcl.edit(subject):insert_item({{'b'}}, 'a = 1'):to_string()"
        ),
        "b {\n  a = 1\n}\n"
    );
    assert_eq!(
        ok(
            "b {}\n",
            "local c = hcl.edit(subject) c:insert_item({{'b'}}, 'a = 1') c:remove({{'b'}, 'a'}) return c:to_string()"
        ),
        "b {\n}\n"
    );
    assert_eq!(
        ok(
            "b { a = 1 }\n",
            "return hcl.edit(subject):insert_item({{'b'}}, 'z = 0'):to_string()"
        ),
        "b {\n  a = 1\n  z = 0\n}\n"
    );
    assert_eq!(
        ok(
            "b { a = 1 }\n",
            "return hcl.edit(subject):remove({{'b'}, 'a'}):to_string()"
        ),
        "b { }\n"
    );

    // Block list (repeated blocks) and root body attributes
    assert_eq!(
        ok(
            "b \"x\" {}\n",
            "return hcl.edit(subject):insert_item({}, 'b \"y\" {}'):to_string()"
        ),
        "b \"x\" {}\nb \"y\" {}\n"
    );
    assert_eq!(
        ok(
            "b \"x\" {}\nb \"y\" {}\n",
            "return hcl.edit(subject):remove({{'b','x'}}):to_string()"
        ),
        "b \"y\" {}\n"
    );
    assert_eq!(
        ok(
            "b \"x\" {}\n",
            "return hcl.edit(subject):remove({{'b','x'}}):to_string()"
        ),
        ""
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return hcl.edit(subject):set({'b'}, 2):to_string()"
        ),
        "a = 1\nb = 2\n"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "return hcl.edit(subject):set({'b'}, 2):remove({'a'}):to_string()"
        ),
        "b = 2\n"
    );
    assert_eq!(
        ok(
            "a = 1\n",
            "local c = hcl.edit(subject) c:set({'b'}, 2) c:remove({'a'}) c:remove({'b'}) return c:to_string()"
        ),
        ""
    );

    // Outer trailing comments stay after the list/map value
    assert_eq!(
        ok(
            "xs = [1] # c\n",
            "return hcl.edit(subject):insert({'xs'}, nil, 2):to_string()"
        ),
        "xs = [1, 2] # c\n"
    );
    assert_eq!(
        ok(
            "xs = [1] # c\n",
            "return hcl.edit(subject):remove({'xs', 1}):to_string()"
        ),
        "xs = [] # c\n"
    );
    assert_eq!(
        ok(
            "a = {x = 1} # c\n",
            "return hcl.edit(subject):remove({'a', 'x'}):to_string()"
        ),
        "a = {} # c\n"
    );
}
