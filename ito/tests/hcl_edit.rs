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

fn edit(subject: &str, body: &str) -> String {
    eval(
        subject,
        &format!("local c = hcl.edit(subject)\n{body}\nreturn c:to_string()"),
    )
}

const DOC: &str = r#"# the region
region = "eu"   # where
count  = 2

tags = {
  a = 1
  b = "x"
}

xs = [1, 2, 3]

# the web host
resource "aws_instance" "web" {
  ami = "x"
  ports = [80]
}

resource "aws_instance" "db" {
  ami = "y"
}
"#;

#[test]
fn untouched_text_comes_back_byte_for_byte() {
    assert_eq!(edit(DOC, ""), DOC);
    assert_eq!(edit("a   =   1 # c\n\n\n", ""), "a   =   1 # c\n\n\n");
}

#[test]
fn get_and_has_use_one_based_paths() {
    let out = eval(
        DOC,
        r#"local c = hcl.edit(subject)
           return table.concat({
             c:parse({"region"}), c:parse({"tags", "b"}), c:parse({"xs", 3}),
             c:parse({{"resource", "aws_instance", "web"}, "ami"}),
             c:parse({{"resource", "aws_instance", "web"}, "ports", 1}),
             tostring(c:has({"xs", 4})), tostring(c:has({"xs", 3})),
             tostring(c:parse({"nope"})), tostring(c:has({})),
             c:parse({"tags"}).a,
           }, ",")"#,
    );
    assert_eq!(out, "eu,x,3,x,80,false,true,nil,true,1");
}

#[test]
fn get_reads_attribute_values_not_blocks_or_the_document() {
    for (path, what) in [
        ("{}", "the document is not a value"),
        (
            r#"{{"resource", "aws_instance", "web"}}"#,
            "a block (resource \"aws_instance\" \"web\") is not a value",
        ),
    ] {
        let err = eval_err(DOC, &format!("hcl.edit(subject):parse({path})"));
        assert!(
            err.contains(what) && err.contains("c:items"),
            "{path}: {err}"
        );
    }

    let out = eval(
        DOC,
        r#"local c = hcl.edit(subject)
           local web = c:at({{"resource", "aws_instance", "web"}})
           return web:parse({"ami"}) .. hcl.parse(subject).resource.aws_instance.db.ami"#,
    );
    assert_eq!(out, "xy");

    let out = eval(
        "a = 1\nlocals {\n  x = 1\n}\nb \"l\" {}\n",
        r#"local out = {}
           for _, v in ipairs(hcl.edit(subject):items({})) do
             local l = v:labels()
             table.insert(out, v:key() .. ":" .. (l and ("block" .. #l) or "attribute"))
           end
           return table.concat(out, " ")"#,
    );
    assert_eq!(out, "a:attribute locals:block0 b:block1");
}

#[test]
fn get_reads_literals_and_points_at_get_raw_for_an_expression() {
    let text = "a = var.x\nb = 1\nc = 9007199254740993\n";

    assert_eq!(
        eval(text, r#"return hcl.edit(subject):parse({"a"})"#),
        "${var.x}"
    );

    let err = eval_err(text, r#"hcl.edit(subject):parse({"c"})"#);
    assert!(
        err.contains("hcl.edit:") && err.contains("at `c`") && err.contains("c:get_raw"),
        "{err}"
    );

    assert_eq!(
        eval(text, r#"return tostring(hcl.edit(subject):parse({"b"}))"#),
        "1"
    );

    assert_eq!(
        eval(text, r#"return hcl.edit(subject):get_raw({"a"})"#),
        "var.x"
    );
}

#[test]
fn set_replaces_a_value_and_keeps_everything_else() {
    insta::assert_snapshot!(
        "set_replaces",
        edit(
            DOC,
            r#"c:set({"count"}, 3):set({{"resource", "aws_instance", "web"}, "ami"}, "ami-2")"#
        )
    );
}

#[test]
fn set_adds_a_missing_last_key_but_not_intermediate_ones() {
    assert_eq!(
        edit("a = 1\n", r#"c:set({"b"}, table.array({1, 2}))"#),
        "a = 1\nb = [1, 2]\n"
    );
    let err = eval_err("a = 1\n", r#"hcl.edit(subject):set({"x", "y"}, 1)"#);
    assert!(
        err.starts_with("runtime error: hcl.edit: nothing at x"),
        "{err}"
    );
}

#[test]
fn set_raw_writes_expression_text() {
    assert_eq!(
        edit(
            "a = 1\nb = 2\n",
            r#"c:set_raw({"a"}, "var.x[0]"):set_raw({"b"}, "f(1, 2)")"#
        ),
        "a = var.x[0]\nb = f(1, 2)\n"
    );
    let err = eval_err("a = 1\n", r#"hcl.edit(subject):set_raw({"a"}, "1 +")"#);
    assert!(err.contains("hcl.edit:"), "{err}");
}

#[test]
fn a_refused_edit_changes_nothing() {
    let out = eval(
        "a = 1\n",
        r#"local c = hcl.edit(subject)
           local ok = pcall(function() c:set_raw({"a"}, "(1") end)
           return tostring(ok) .. c:to_string()"#,
    );
    assert_eq!(out, "falsea = 1\n");
}

#[test]
fn insert_adds_attributes_members_and_elements() {
    assert_eq!(
        edit(
            "a = 1\nxs = [1, 3]\no = {\n  k = 1\n}\n",
            r#"c:insert({}, "b", "two", 1)
               :insert({"xs"}, 2, 2)
               :insert({"o"}, "j", true)
               :insert({"xs"}, nil, 4)"#
        ),
        "b = \"two\"\na = 1\nxs = [1, 2, 3, 4]\no = {\n  k = 1\n  j = true\n}\n"
    );
}

#[test]
fn insert_raw_takes_expression_text() {
    assert_eq!(
        edit(
            "a = 1\nxs = [1]\n",
            r#"c:insert_raw({}, "b", "var.x"):insert_raw({"xs"}, nil, "f(2)")"#
        ),
        "a = 1\nxs = [1, f(2)]\nb = var.x\n"
    );
}

#[test]
fn insert_into_a_block_copies_its_indentation() {
    assert_eq!(
        edit(
            "resource \"a\" \"b\" {\n    x = 1\n}\n",
            r#"c:insert({{"resource", "a", "b"}}, "y", {1, 2})"#
        ),
        "resource \"a\" \"b\" {\n    x = 1\n    y = [1, 2]\n}\n"
    );
}

#[test]
fn insert_item_adds_blocks_and_attributes() {
    insta::assert_snapshot!(
        "insert_item_block",
        edit(
            DOC,
            r#"c:insert_item({}, 'resource "aws_instance" "cache" {\n  ami = "z"\n}')
               :insert_item({{"resource", "aws_instance", "web"}}, 'tags {\n  Name = "w"\n}', 1)"#
        )
    );
}

#[test]
fn insert_item_takes_a_builder() {
    let out = edit(
        "a = 1\n",
        r#"c:insert_item({}, hcl.block("rule"):with_label("x"):with_attribute("n", 1))"#,
    );
    assert_eq!(out, "a = 1\nrule \"x\" {\n  n = 1\n}\n");
}

#[test]
fn remove_takes_the_comment_above_unless_asked_not_to() {
    insta::assert_snapshot!(
        "remove_with_comment",
        edit(DOC, r#"c:remove({{"resource", "aws_instance", "web"}})"#)
    );
    assert_eq!(
        edit(
            "# keep me\na = 1\nb = 2\n",
            r#"c:remove({"a"}, {comment = false})"#
        ),
        "# keep me\nb = 2\n"
    );
    assert_eq!(
        edit("# gone\na = 1\nb = 2\n", r#"c:remove({"a"})"#),
        "b = 2\n"
    );
    assert_eq!(
        edit("xs = [1, 2, 3]\n", r#"c:remove({"xs", 2})"#),
        "xs = [1, 3]\n"
    );
}

#[test]
fn remove_errors_use_one_based_positions() {
    let err = eval_err("xs = [1, 2]\n", r#"hcl.edit(subject):remove({"xs", 3})"#);
    assert!(
        err.contains("hcl.edit:") && err.contains("index 3 is out of range for the 2 items at xs"),
        "{err}"
    );
    let err = eval_err("xs = [1, 2]\n", r#"hcl.edit(subject):remove({"nope"})"#);
    assert!(err.contains("nothing at nope"), "{err}");
}

#[test]
fn rename_key_renames_attributes_block_types_and_object_keys() {
    assert_eq!(
        edit(
            "a = 1\no = { k = 1 }\nold \"l\" {\n}\n",
            r#"c:rename_key({"a"}, "b"):rename_key({"o", "k"}, "z"):rename_key({{"old", "l"}}, {"new", "l"})"#
        ),
        "b = 1\no = { z = 1 }\nnew \"l\" {\n}\n"
    );
    let err = eval_err(
        "a = 1\nb = 2\n",
        r#"hcl.edit(subject):rename_key({"a"}, "b")"#,
    );
    assert!(err.contains("already exists"), "{err}");
    let err = eval_err("a = 1\n", r#"hcl.edit(subject):rename_key({"a"}, "a b")"#);
    assert!(err.contains("must be an identifier"), "{err}");
}

#[test]
fn rename_key_of_a_block_takes_its_new_type_and_labels_as_a_list() {
    let doc = "resource \"aws_sg\" \"s\" {\n  name = \"x\" # keep\n}\n";
    assert_eq!(
        edit(
            doc,
            r#"c:rename_key({{"resource", "aws_sg", "s"}}, {"resource", "aws_sg", "t"})"#
        ),
        "resource \"aws_sg\" \"t\" {\n  name = \"x\" # keep\n}\n"
    );

    assert_eq!(
        edit(
            doc,
            r#"c:rename_key({{"resource", "aws_sg", "s"}}, {"data"})"#
        ),
        "data {\n  name = \"x\" # keep\n}\n"
    );
    assert_eq!(
        edit(
            "locals {\n}\n",
            r#"c:rename_key({{"locals"}}, {"variable", "a b"})"#
        ),
        "variable \"a b\" {\n}\n"
    );
    for (new, why) in [
        (
            r#""t""#,
            "is a block; give its new type and labels as a list",
        ),
        ("{}", "needs at least its type"),
        (r#"{"9x"}"#, "is not an identifier"),
        (r#"{"t", 1}"#, "not a string"),
    ] {
        let e = eval_err(
            doc,
            &format!(r#"hcl.edit(subject):rename_key({{{{"resource", "aws_sg", "s"}}}}, {new})"#),
        );
        assert!(e.contains(why), "{new}: {e}");
    }
    let e = eval_err(
        doc,
        r#"hcl.edit(subject):rename_key({{"resource", "aws_sg", "s"}, "name"}, {"x"})"#,
    );
    assert!(e.contains("is not a block"), "{e}");
}

#[test]
fn set_and_insert_write_an_hcl_expr_and_refuse_nil() {
    let doc = "a = 1\nl = [1]\n";
    assert_eq!(
        edit(
            doc,
            r#"c:set({"a"}, hcl.traversal("var"):attr("region")):insert({}, "b", hcl.template(hcl.traversal("var"):attr("x"), "-y"))"#
        ),
        "a = var.region\nl = [1]\nb = \"${var.x}-y\"\n"
    );
    assert_eq!(
        edit(
            doc,
            r#"c:insert({"l"}, nil, hcl.traversal("var"):attr("z"))"#
        ),
        "a = 1\nl = [1, var.z]\n"
    );

    assert_eq!(
        edit(doc, r#"c:set({"a"}, "${var.x}")"#),
        "a = \"$${var.x}\"\nl = [1]\n"
    );
    let e = eval_err(doc, r#"hcl.edit(subject):set({"a"}, nil)"#);
    assert!(e.contains("c:remove") && e.contains("null"), "{e}");
    assert_eq!(edit(doc, r#"c:set({"a"}, null)"#), "a = null\nl = [1]\n");
}

#[test]
fn a_path_into_a_call_or_reference_says_so() {
    let doc = "t = merge(var.tags, { a = 1 })\nr = var.x\nl = [1, { k = 2 }]\n";
    for (call, what) in [
        (r#"get({"t", 2})"#, "t is a call to `merge`"),
        (r#"get_raw({"t", 2, "a"})"#, "t is a call to `merge`"),
        (r#"at({"r", "y"})"#, "r is an expression"),
    ] {
        let e = eval_err(doc, &format!("hcl.edit(subject):{call}"));
        assert!(e.contains(what) && e.contains("c:get_raw"), "{call}: {e}");
    }

    assert_eq!(
        eval(
            doc,
            r#"local c = hcl.edit(subject) return tostring(c:parse({"l", 2, "z"})) .. tostring(c:parse({"l", 9}))"#
        ),
        "nilnil"
    );
}

#[test]
fn move_places_members_and_elements() {
    assert_eq!(
        edit("a = 1\nb = 2\nc = 3\n", r#"c:move({"c"}, 1)"#),
        "c = 3\na = 1\nb = 2\n"
    );
    assert_eq!(
        edit("xs = [1, 2, 3]\n", r#"c:move({"xs", 1}, 3)"#),
        "xs = [2, 3, 1]\n"
    );
    assert_eq!(
        edit("o = {\n  a = 1\n  b = 2\n}\n", r#"c:move({"o", "b"}, 1)"#),
        "o = {\n  b = 2\n  a = 1\n}\n"
    );
}

#[test]
fn sort_orders_asc_desc_and_by_function() {
    let doc = "b = 1\n# about c\nc = 2\na = 3\n";
    assert_eq!(
        edit(doc, r#"c:sort({})"#),
        "a = 3\nb = 1\n# about c\nc = 2\n"
    );
    assert_eq!(
        edit(doc, r#"c:sort({}, "desc")"#),
        "# about c\nc = 2\nb = 1\na = 3\n"
    );
    assert_eq!(
        edit(
            doc,
            r#"c:sort({}, function(x, y) return #x < #y or (#x == #y and x > y) end)"#
        ),
        "# about c\nc = 2\nb = 1\na = 3\n"
    );
    let err = eval_err(doc, r#"hcl.edit(subject):sort({}, "sideways")"#);
    assert!(
        err.contains(
            "hcl.edit: sort: bad order `sideways` (expected \"asc\", \"desc\" or a function)"
        ),
        "{err}"
    );
}

#[test]
fn a_failing_comparator_changes_nothing() {
    let out = eval(
        "b = 1\na = 2\n",
        r#"local c = hcl.edit(subject)
           local ok, e = pcall(function() c:sort({}, function() error("boom") end) end)
           return tostring(ok) .. tostring(e):match("boom") .. c:to_string()"#,
    );
    assert_eq!(out, "falseboomb = 1\na = 2\n");
}

#[test]
fn comments_leading_trailing_and_key() {
    insta::assert_snapshot!(
        "comments",
        edit(
            DOC,
            r#"c:set_comment({"count"}, "how many\nof them")
               :set_trailing_comment({"count"}, "(two)")
               :remove_comment({"region"})
               :remove_trailing_comment({"region"})
               :set_key_comment({{"resource", "aws_instance", "db"}}, "the db")"#
        )
    );
}

#[test]
fn layout_applies_to_later_writes() {
    assert_eq!(
        edit(
            "o {\n  a = 1\n}\n",
            r#"c:layout({indent = 4, newline = "lf"}):insert({{"o"}}, "bb", 2)"#
        ),
        "o {\n  a = 1\n  bb = 2\n}\n"
    );
    assert_eq!(
        edit(
            "long = 1\n",
            r#"c:layout({align_equals = true}):insert({}, "a", 2)"#
        ),
        "long = 1\na    = 2\n"
    );
    let err = eval_err("", r#"hcl.edit(subject):layout({indent = 99})"#);
    assert!(err.contains("too wide"), "{err}");
}

#[test]
fn cursors_chain_and_are_the_same_value() {
    let out = eval(
        "a = 1\n",
        r#"local c = hcl.edit(subject)
           local same = c:set({"a"}, 2) == c
           return tostring(same) .. c:to_string()"#,
    );
    assert_eq!(out, "truea = 2\n");
}

#[test]
fn duplicate_keys_need_a_position() {
    let doc = "a = 1\na = 2\n";
    let err = eval_err(doc, r#"hcl.edit(subject):set({"a"}, 3)"#);
    assert!(err.contains("occurs more than once"), "{err}");
    assert_eq!(edit(doc, r#"c:set({"a", 2}, 3)"#), "a = 1\na = 3\n");
}

#[test]
fn a_document_with_a_broken_value_is_refused_like_in_the_other_formats() {
    for doc in [
        "a = 1 +\nb = 2\n",
        "a = \"\\q\"\n",
        "a = \"${\"\n",
        "a = {\n",
    ] {
        let err = eval_err(doc, "hcl.edit(subject)");
        assert!(
            err.contains("hcl.edit:") && err.contains("line "),
            "{doc:?}: {err}"
        );
    }

    assert_eq!(
        edit("a = var.x\n", r#"c:set({"b"}, 1)"#),
        "a = var.x\nb = 1\n"
    );
}

#[test]
fn a_structurally_broken_document_is_refused_with_its_position() {
    let err = eval_err("a = 1\nb {\n", "hcl.edit(subject)");
    assert!(err.contains("hcl.edit:") && err.contains("line "), "{err}");
}

#[test]
fn edit_options_and_paths_are_checked() {
    let err = eval_err("a = 1\n", "hcl.edit(subject, {bogus = 1})");
    assert!(err.contains("hcl.edit: bad option `bogus`"), "{err}");
    for bad in ["\"a.b\"", "{0}", "{1.5}", "{true}", "{a = 1}"] {
        let err = eval_err("a = 1\n", &format!("hcl.edit(subject):parse({bad})"));
        assert!(err.contains("hcl.edit: bad path"), "{bad}: {err}");
    }
}

#[test]
fn methods_other_formats_have_are_absent() {
    let err = eval_err("a = 1\n", "hcl.edit(subject):restyle({\"a\"}, 1)");
    assert!(err.contains("restyle"), "{err}");
}

#[test]
fn builders_take_typed_expressions_and_validate_them() {
    assert_eq!(
        eval(
            "",
            r#"return hcl.builder():with_attribute("a", hcl.traversal("var"):attr("x"):index(0)):with_attribute("t", hcl.traversal("string")):to_string()"#
        ),
        "a = var.x[0]\nt = string\n"
    );
    for bad in ["1 +", "", "a b", "a\nb = 1"] {
        let err = eval_err("", &format!("hcl.parse_expr({bad:?})"));
        assert!(err.contains("hcl.parse_expr:"), "{bad}: {err}");
    }
    let err = eval_err("", r#"hcl.traversal("a b")"#);
    assert!(err.contains("not a variable name"), "{err}");
}

#[test]
fn builder_renders_blocks_with_labels_and_blank_lines() {
    let out = eval(
        "",
        r#"return hcl.builder()
             :with_attribute("region", "eu")
             :with_block(hcl.block("resource"):with_label("a"):with_label("b")
                 :with_attribute("n", 1)
                 :with_block(hcl.block("inner"):with_attribute("k", table.array({"x"}))))
             :with_attribute("last", true)
             :to_string()"#,
    );
    assert_eq!(
        out,
        "region = \"eu\"\n\nresource \"a\" \"b\" {\n  n = 1\n\n  inner {\n    k = [\"x\"]\n  }\n}\n\nlast = true\n"
    );
}

#[test]
fn builder_comments_and_layout_options() {
    let out = eval(
        "",
        r#"return hcl.builder()
             :with_comment("generated\nby ito")
             :with_attribute("a", 1)
             :with_comment("the a")
             :with_attribute("long_name", {x = 1})
             :with_block(hcl.block("b"):with_comment("a block"):with_attribute("k", 1))
             :to_string({indent = 4, align_equals = true})"#,
    );
    insta::assert_snapshot!("builder_comments", out);
}

#[test]
fn builder_output_reads_back_and_edits() {
    let out = eval(
        "",
        r#"local text = hcl.builder()
               :with_block(hcl.block("v"):with_label("x"):with_attribute("d", {a = 1}))
               :to_string()
           return hcl.parse(text).v.x.d.a .. hcl.edit(text):parse({{"v", "x"}, "d", "a"})"#,
    );
    assert_eq!(out, "11");
}

#[test]
fn builder_validates_names_where_they_are_given() {
    let err = eval_err("", r#"hcl.block("a b")"#);
    assert!(err.contains("invalid identifier"), "{err}");
    let err = eval_err("", r#"hcl.builder():with_attribute("a.b", 1)"#);
    assert!(err.contains("invalid identifier"), "{err}");
    let err = eval_err(
        "",
        r#"hcl.builder():with_attribute("a", 1):with_attribute("a", 2)"#,
    );
    assert!(err.contains("duplicate attribute"), "{err}");
    let err = eval_err("", r#"hcl.builder():with_block(5)"#);
    assert!(err.contains("expected a block"), "{err}");
    let err = eval_err("", r#"hcl.builder():to_string({bogus = 1})"#);
    assert!(err.contains("bad option `bogus`"), "{err}");
}

#[test]
fn duplicate_keys_first_and_last_decide_a_keyed_read() {
    let doc = "a = 1\na = 2\nb = { x = 1, x = 2 }\n";
    let read = |opts: &str, path: &str| {
        eval(
            doc,
            &format!("return tostring(hcl.edit(subject, {opts}):parse({path}))"),
        )
    };
    assert_eq!(read("{duplicate_keys = 'first'}", "{'a'}"), "1");
    assert_eq!(read("{duplicate_keys = 'last'}", "{'a'}"), "2");
    assert_eq!(read("{duplicate_keys = 'first'}", "{'b', 'x'}"), "1");
    assert_eq!(read("{duplicate_keys = 'last'}", "{'b', 'x'}"), "2");

    assert_eq!(read("{duplicate_keys = 'last'}", "{1}"), "1");
    assert_eq!(
        eval(
            doc,
            "return tostring(hcl.edit(subject, {duplicate_keys = 'first'}):has({'a'}))"
        ),
        "true"
    );

    let err = eval_err(doc, "hcl.edit(subject):parse({'a'})");
    assert!(
        err.contains(r#"key "a" occurs more than once at the root (entry 1 on line 1 and entry 2 on line 2); address one by its position"#)
            && err.contains("reading `a`")
            && err.contains(r#""first" or "last""#),
        "{err}"
    );

    let err = eval_err(
        doc,
        "hcl.edit(subject, {duplicate_keys = 'last'}):set({'a'}, 3)",
    );
    assert!(err.contains("occurs more than once"), "{err}");

    let err = eval_err(doc, "hcl.edit(subject, {duplicate_keys = 'keep'})");
    assert!(
        err.contains("error") && err.contains("first") && err.contains("last"),
        "{err}"
    );
}

#[test]
fn ambiguous_key_wording_is_the_family_wording() {
    let doc = "a = 1\na = 2\nb = { x = 1, x = 2 }\n";
    let want = r#"key "a" occurs more than once at the root (entry 1 on line 1 and entry 2 on line 2); address one by its position"#;
    for call in [
        "c:parse({'a'})",
        "c:set({'a'}, 3)",
        "c:comment({'a'})",
        "c:set_comment({'a'}, 'x')",
    ] {
        let err = eval_err(doc, &format!("local c = hcl.edit(subject)\n{call}"));
        assert!(err.contains(want), "{call}: {err}");
        assert!(
            !err.contains("byte") && !err.contains("at $"),
            "{call}: {err}"
        );
    }
    let err = eval_err(doc, "hcl.edit(subject):set({'b', 'x'}, 3)");
    assert!(
        err.contains(r#"key "x" occurs more than once at b (entry 1 on line 3 and entry 2 on line 3); address one by its position"#),
        "{err}"
    );
}
