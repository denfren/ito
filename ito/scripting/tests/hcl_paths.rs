use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::hcl::register(&lua).unwrap();
    lua
}

const DOC: &str = r#"provider "aws" {
  region = "eu-central-1"
}
provider "aws" {
  alias  = "eu"
  region = "eu-west-1"
}
resource "aws_sg" "s" {
  name = "x" # keep
  ingress {
    from_port = 80
  }
  ingress {
    from_port = var.port
  }
}
resource "aws_instance" "web" {
  ami = "a"
}
moved {
  from = aws_instance.a
  to   = aws_instance.b
}
"#;

fn eval(script: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", DOC).unwrap();
    lua.load(script)
        .eval::<String>()
        .unwrap_or_else(|e| panic!("{e}\nscript:\n{script}"))
}

fn raises(script: &str) -> String {
    let lua = lua();
    lua.globals().set("subject", DOC).unwrap();
    match lua.load(script).exec() {
        Ok(()) => panic!("expected an error\nscript:\n{script}"),
        Err(e) => e.to_string().lines().next().unwrap_or_default().to_string(),
    }
}

fn get(path: &str) -> String {
    eval(&format!("return tostring(hcl.edit(subject):parse({path}))"))
}

#[test]
fn a_block_step_names_a_block_and_a_string_step_never_does() {
    assert_eq!(get(r#"{{"resource", "aws_sg", "s"}, "name"}"#), "x");
    assert_eq!(get(r#"{{"resource", "aws_instance", "web"}, "ami"}"#), "a");
    let e = raises(r#"hcl.edit(subject):parse({"resource", "aws_sg", "s", "name"})"#);
    assert!(
        e.contains(r#"resource names blocks: a path names a block with a table step, write {{"resource", "aws_sg", "s"}, "name"}"#),
        "{e}"
    );

    let e = raises(r#"hcl.edit(subject):parse({{"resource", "aws_sg"}, "name"})"#);
    assert!(
        e.contains("has no block with 1 label(s), but blocks with 2"),
        "{e}"
    );
}

#[test]
fn filters_pick_blocks_by_their_attributes() {
    assert_eq!(
        get(r#"{{"provider", "aws", has_not = {"alias"}}, "region"}"#),
        "eu-central-1"
    );
    assert_eq!(
        get(r#"{{"provider", "aws", has = {"alias"}}, "region"}"#),
        "eu-west-1"
    );
    assert_eq!(
        get(r#"{{"provider", "aws", where = {alias = "eu"}}, "region"}"#),
        "eu-west-1"
    );

    assert_eq!(
        get(r#"{{"provider", "aws", where_not = {alias = "eu"}}, "region"}"#),
        "eu-central-1"
    );
    assert_eq!(
        get(r#"{{"provider", "aws", where = {alias = "us"}}, "region"}"#),
        "nil"
    );
}

#[test]
fn where_compares_an_expression_token_by_token() {
    let raw = |path: &str| {
        eval(&format!(
            "return tostring(hcl.edit(subject):get_raw({path}))"
        ))
    };
    assert_eq!(
        raw(r#"{{"moved", where = {from = hcl.traversal("aws_instance"):attr("a")}}, "to"}"#),
        "aws_instance.b"
    );

    assert_eq!(
        raw(
            r#"{{"resource", "aws_sg", "s"}, {"ingress", where = {from_port = hcl.traversal("var"):attr("port")}}, "from_port"}"#
        ),
        "var.port"
    );
    assert_eq!(
        raw(r#"{{"moved", where = {from = "aws_instance.a"}}, "to"}"#),
        "nil"
    );
    assert_eq!(
        raw(r#"{{"resource", "aws_sg", "s"}, {"ingress", where = {from_port = 80}}, "from_port"}"#),
        "80"
    );
}

#[test]
fn nth_and_any_and_the_single_match_rule() {
    assert_eq!(
        get(r#"{{"resource", "aws_sg", "s"}, {"ingress", nth = 1}, "from_port"}"#),
        "80"
    );
    assert_eq!(
        get(r#"{{"resource", "aws_instance", hcl.any}, "ami"}"#),
        "a"
    );
    let e = raises(r#"hcl.edit(subject):parse({{"provider", "aws"}, "region"})"#);
    assert!(
        e.contains(r#"provider "aws" matches 2 blocks in the document; pick one with nth = 1..2"#),
        "{e}"
    );
    let e = raises(r#"hcl.edit(subject):parse({{"resource", hcl.any, hcl.any}, "ami"})"#);
    assert!(e.contains("matches 2 blocks"), "{e}");

    assert_eq!(
        eval(
            r#"local c = hcl.edit(subject)
               return tostring(c:has({{"resource", "nope", "x"}})) .. tostring(c:has({{"provider", "aws"}}))"#
        ),
        "falsetrue"
    );
}

#[test]
fn select_lists_every_match_and_paths_reach_them_again() {
    let got = eval(
        r##"local c = hcl.edit(subject)
           local out = {}
           for _, v in ipairs(c:select({{"resource", hcl.any, hcl.any}})) do table.insert(out, tostring(v)) end
           for _, v in ipairs(c:select({{"resource", "aws_sg", "s"}, {"ingress"}})) do
             local p = v:path()
             table.insert(out, p[2][1] .. "#" .. tostring(p[2].nth) .. "=" .. c:at(p):get_raw({"from_port"}))
           end
           return table.concat(out, " | ")"##,
    );
    assert_eq!(
        got,
        r#"<hcl.edit view at resource "aws_sg" "s"> | <hcl.edit view at resource "aws_instance" "web"> | ingress#1=80 | ingress#2=var.port"#
    );

    assert_eq!(
        eval(
            r#"local p = hcl.edit(subject):select({{"moved"}})[1]:path() return tostring(p[1].nth) .. p[1][1]"#
        ),
        "nilmoved"
    );
}

#[test]
fn removing_repeated_blocks_while_iterating_goes_backwards() {
    let got = eval(
        r#"local c = hcl.edit(subject)
           local vs = c:select({{"resource", "aws_sg", "s"}, {"ingress"}})
           for i = #vs, 1, -1 do vs[i]:remove({}) end
           return tostring(#c:select({{"resource", "aws_sg", "s"}, {"ingress"}}))"#,
    );
    assert_eq!(got, "0");
}

#[test]
fn writers_create_missing_nested_blocks_named_exactly() {
    let got = eval(
        r#"local c = hcl.edit(subject)
           c:set({{"resource", "aws_instance", "web"}, {"timeouts"}, "create"}, "5m")
           c:set({{"resource", "aws_instance", "web"}, {"lifecycle"}, {"x", "y"}, "a"}, 1)
           return c:parse({{"resource", "aws_instance", "web"}, {"timeouts"}, "create"})
             .. c:parse({{"resource", "aws_instance", "web"}, {"lifecycle"}, {"x", "y"}, "a"})"#,
    );
    assert_eq!(got, "5m1");
    for (path, why) in [
        (
            r#"{{"resource", "aws_instnce", "web"}, "ami"}"#,
            "a top-level block is not created",
        ),
        (
            r#"{{"resource", "aws_instance", "web"}, {"timeouts", nth = 2}, "create"}"#,
            "is never created",
        ),
        (
            r#"{{"resource", "aws_instance", "web"}, {"t", hcl.any}, "create"}"#,
            "is never created",
        ),
    ] {
        let e = raises(&format!("hcl.edit(subject):set({path}, 1)"));
        assert!(e.contains("nothing at") && e.contains(why), "{path}: {e}");
    }

    assert_eq!(
        eval(
            r#"local c = hcl.edit(subject)
               pcall(function() c:set({{"resource", "aws_instance", "web"}, {"timeouts"}, "bad key"}, 1) end)
               return tostring(c:to_string() == subject)"#
        ),
        "true"
    );
}

#[test]
fn block_step_grammar_errors() {
    for (path, why) in [
        ("{{}}", "empty table"),
        (r#"{{"x", foo = 1}}"#, "unknown option `foo`"),
        (r#"{{"x", nth = 0}}"#, "`nth` must be an integer >= 1"),
        (r#"{{"9x"}}"#, "not an identifier"),
        (r#"{{"x", 1}}"#, "item 2 is"),
        (r#"{{"x", has = {1}}}"#, "attribute names"),
    ] {
        let e = raises(&format!("hcl.edit(subject):parse({path})"));
        assert!(e.contains("bad path") && e.contains(why), "{path}: {e}");
    }

    assert_eq!(
        eval(r#"return hcl.edit('b "" {\n  x = 1\n}\n'):parse({{"b", ""}, "x"}) .. """#),
        "1"
    );
}

#[test]
fn review_fixes_hints_labels_left_out_and_renamed_views() {
    let lua = lua();
    let src = "resource \"a\" \"b\" {\n  n = 1\n}\nresource \"a\" \"c\" {\n  n = 2\n}\n";
    lua.globals().set("src", src).unwrap();
    let raises = |script: &str| match lua.load(script).exec() {
        Ok(()) => panic!("expected an error: {script}"),
        Err(e) => e.to_string().lines().next().unwrap_or_default().to_string(),
    };

    let e = raises(r#"hcl.edit(src):parse({"resource", "a", "c", "n"})"#);
    assert!(e.contains(r#"write {{"resource", "a", "c"}, "n"}"#), "{e}");

    for call in [
        r#"get({{"resource", "a"}, "n"})"#,
        r#"get_raw({{"resource", "a"}})"#,
        r#"set({{"resource", "a"}, "n"}, 3)"#,
    ] {
        let e = raises(&format!("hcl.edit(src):{call}"));
        assert!(
            e.contains("has no block with 1 label(s), but blocks with 2"),
            "{call}: {e}"
        );
    }
    let got: String = lua
        .load(r#"local c = hcl.edit(src)
               local v = c:at({{"resource", "a", "b"}})
               v:rename_key({}, {"resource", "a", "z"}):set({"n"}, 9)
               return tostring(c:has({{"resource", "a"}})) .. " " .. tostring(v) .. " " .. c:parse({{"resource", "a", "z"}, "n"})"#)
        .eval()
        .unwrap();
    assert_eq!(got, r#"false <hcl.edit view at resource "a" "z"> 9"#);
    let e = raises(
        r#"local c = hcl.edit(src) c:parse({c:select({{"resource", "a", "c"}})[1]:path(), "n"})"#,
    );
    assert!(e.contains("looks like a whole path"), "{e}");
}
