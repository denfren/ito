use mlua::Lua;

fn lua() -> Lua {
    let lua = Lua::new();
    crate::scripting::null::register(&lua).unwrap();
    crate::scripting::codec::register_array(&lua).unwrap();
    crate::scripting::json::register(&lua).unwrap();
    crate::scripting::yaml::register(&lua).unwrap();
    crate::scripting::toml::register(&lua).unwrap();
    crate::scripting::hcl::register(&lua).unwrap();
    crate::scripting::dotenv::register(&lua).unwrap();
    lua
}

const CASES: &[(&str, &str)] = &[
    ("json missing", r#"json.edit('{"a":1}'):remove({"nope"})"#),
    (
        "json missing deep",
        r#"json.edit('{"a":{"b":1}}'):set({"a","x","y"}, 1)"#,
    ),
    (
        "json wrong kind",
        r#"json.edit('{"a":1}'):insert({"a"}, "k", 1)"#,
    ),
    (
        "json wrong kind 2",
        r#"json.edit('{"a":[1]}'):insert({"a"}, "k", 1)"#,
    ),
    (
        "json wrong kind 3",
        r#"json.edit('{"a":1}'):set({"a","b"}, 1)"#,
    ),
    ("json range", r#"json.edit('{"a":[1,2]}'):remove({"a", 9})"#),
    (
        "json range 2",
        r#"json.edit('{"a":[1,2]}'):set({"a", 5}, 1)"#,
    ),
    (
        "json ambiguous",
        r#"json.edit('{"k":1,"k":2}'):set({"k"}, 3)"#,
    ),
    (
        "json ambiguous get",
        r#"json.edit('{"a":{"k":1,"k":2}}'):get({"a","k"})"#,
    ),
    (
        "json key exists",
        r#"json.edit('{"a":1}'):insert({}, "a", 2)"#,
    ),
    (
        "json key type",
        r#"json.edit('{"a":1}'):get({yaml.int(1)})"#,
    ),
    (
        "json key type 2",
        r#"json.edit('{"a":1}'):set({yaml.int(1)}, 1)"#,
    ),
    (
        "json unrepresentable",
        r#"json.edit('{"a":1,'):set({"a"}, 2)"#,
    ),
    ("json parse", r#"json.parse("[1,")"#),
    ("json parse edit", r#"json.edit('{"a" 1}')"#),
    ("json parse bad", r#"json.parse('{"a":1}x')"#),
    (
        "json trivia",
        r#"json.edit('{"a":1}'):set_trivia_before({"a"}, {"x = 1"})"#,
    ),
    (
        "json trivia 2",
        r#"json.edit('{"a":1}'):set_trivia_before({"a"}, {"a\nb"})"#,
    ),
    (
        "json trivia 3",
        r#"json.edit('{"a":[1]}', {comments=true}):set_trivia_inside({"a"}, {"// c"})"#,
    ),
    (
        "json trivia 4",
        r#"json.edit('{"a":1}', {comments=true}):set_trivia_before({"a"}, {"/* , */ ,"})"#,
    ),
    (
        "json trivia nogap",
        r#"json.edit('{"a":"s"}'):set_trivia_inside({"a"}, {" "})"#,
    ),
    (
        "json comment",
        r#"json.edit('{"a":1}', {comments=true}):set_comment({"a"}, "x\ny")"#,
    ),
    (
        "json comment 2",
        r#"json.edit('{"a":1}', {comments=true}):set_trailing_comment({"a"}, "x\ny")"#,
    ),
    (
        "json comment 3",
        r#"json.edit('{"a":1}', {comments=true}):set_comment({"nope"}, "x")"#,
    ),
    (
        "json comment 4",
        r#"json.edit('{"a":1}', {comments=true}):remove_comment({"a", "b"})"#,
    ),
    (
        "json comment 5",
        r#"json.edit('{"a":1}', {comments=true}):set_key_comment({}, "x")"#,
    ),
    (
        "json comment off",
        r#"json.edit('{"a":1}'):set_comment({"a"}, "x")"#,
    ),
    (
        "json layout",
        r#"json.edit('{"a":1}'):layout({indent = 999})"#,
    ),
    ("json move", r#"json.edit('{"a":1}'):move({}, {"a"})"#),
    ("json remove root", r#"json.edit('{"a":1}'):remove({})"#),
    (
        "json rename",
        r#"json.edit('{"a":1,"b":2}'):rename_key({"a"}, "b")"#,
    ),
    (
        "json insert raw",
        r#"json.edit('{"a":1}'):insert_raw({}, "b", "[1,")"#,
    ),
    (
        "json set raw",
        r#"json.edit('{"a":1}'):set_raw({"a"}, "1 2")"#,
    ),
    (
        "json get_raw",
        r#"json.edit('{"k":1,"k":2}'):get_raw({"k"})"#,
    ),
    ("json dup parse", r#"json.parse('{"k":1,"k":2}')"#),
    ("json at", r#"json.edit('{"a":1}'):at({"nope"}):get({})"#),
    ("json items", r#"json.edit('{"a":1}'):items({"a"})"#),
    ("yaml missing", "yaml.edit('a: 1\\n'):remove({\"nope\"})"),
    (
        "yaml wrong kind",
        "yaml.edit('a: 1\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    (
        "yaml wrong kind 2",
        "yaml.edit('a: [1]\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    ("yaml range", "yaml.edit('a: [1, 2]\\n'):remove({\"a\", 9})"),
    (
        "yaml doc range",
        "yaml.edit('a: 1\\n'):remove({{document = 3}, \"a\"})",
    ),
    (
        "yaml ambiguous",
        "yaml.edit('k: 1\\nk: 2\\n'):set({\"k\"}, 3)",
    ),
    ("yaml key type", "yaml.edit('200: x\\n'):get({\"200\"})"),
    (
        "yaml key type 2",
        "yaml.edit('\"200\": x\\n'):set({yaml.int(200)}, 1)",
    ),
    (
        "yaml key exists",
        "yaml.edit('a: 1\\n'):insert({}, \"a\", 2)",
    ),
    ("yaml parse", "yaml.parse('a: [1, 2')"),
    ("yaml parse 2", "yaml.parse('a: b: c')"),
    ("yaml parse edit", "yaml.edit('a: [1, 2')"),
    (
        "yaml trivia",
        "yaml.edit('a: 1\\n'):set_trivia_before({\"a\"}, {\"b: 2\"})",
    ),
    (
        "yaml trivia 2",
        "yaml.edit('a: 1\\n'):set_trivia_before({\"a\"}, {\"a\\nb\"})",
    ),
    (
        "yaml trivia nogap",
        "yaml.edit('a: |\\n  x\\n  y\\n'):set_trivia_inside({\"a\"}, {\"# c\"})",
    ),
    (
        "yaml comment 2",
        "yaml.edit('a: 1\\n'):set_trailing_comment({\"a\"}, \"x\\ny\")",
    ),
    (
        "yaml comment 3",
        "yaml.edit('a: 1\\n'):set_comment({\"nope\"}, \"x\")",
    ),
    (
        "yaml comment 4",
        "yaml.edit('a: 1\\n'):set_key_comment({\"a\"}, \"x\")",
    ),
    (
        "yaml comment 5",
        "yaml.edit('a: [1]\\n'):set_trailing_comment({\"a\", 1}, \"x\")",
    ),
    (
        "yaml anchor",
        "yaml.edit('a: 1\\n'):set_anchor({\"a\"}, \"b c\")",
    ),
    (
        "yaml anchor 2",
        "yaml.edit('a: 1\\n'):remove_anchor({\"nope\"})",
    ),
    (
        "yaml move",
        "yaml.edit('a: [1]\\n'):move({\"a\", 1}, {\"a\", 7})",
    ),
    ("yaml doc", "yaml.edit('a: 1\\n'):remove_document(5)"),
    (
        "yaml alias",
        "yaml.edit('a: &x 1\\nb: *x\\n'):set({\"b\", \"c\"}, 1)",
    ),
    ("yaml layout", "yaml.edit('a: 1\\n'):layout({indent = 0})"),
    (
        "yaml insert raw",
        "yaml.edit('a: 1\\n'):insert_raw({}, \"b\", \"[1,\")",
    ),
    (
        "yaml get ambiguous",
        "yaml.edit('a:\\n  k: 1\\n  k: 2\\n'):get({\"a\", \"k\"})",
    ),
    ("yaml dup parse", "yaml.parse('k: 1\\nk: 2\\n')"),
    (
        "yaml rename",
        "yaml.edit('a: 1\\nb: 2\\n'):rename_key({\"a\"}, \"b\")",
    ),
    ("toml missing", "toml.edit('a = 1\\n'):remove({\"nope\"})"),
    (
        "toml wrong kind",
        "toml.edit('a = 1\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    (
        "toml wrong kind 2",
        "toml.edit('a = [1]\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    (
        "toml range",
        "toml.edit('a = [1, 2]\\n'):remove({\"a\", 9})",
    ),
    (
        "toml key exists",
        "toml.edit('a = 1\\n'):insert({}, \"a\", 2)",
    ),
    ("toml key type", "toml.edit('a = 1\\n'):get({yaml.int(1)})"),
    ("toml parse", "toml.parse('a = ')"),
    ("toml parse 2", "toml.parse('a = 1\\na = 2\\n')"),
    ("toml parse 3", "toml.parse('[a\\nb = 1')"),
    ("toml parse edit", "toml.edit('a = [1,')"),
    (
        "toml trivia",
        "toml.edit('a = 1\\n'):set_trivia_before({\"a\"}, {\"b = 2\"})",
    ),
    (
        "toml trivia 2",
        "toml.edit('a = 1\\n'):set_trivia_before({\"a\"}, {\"a\\nb\"})",
    ),
    (
        "toml trivia nogap",
        "toml.edit('a = \"\"\"x\\ny\"\"\"\\n'):set_trivia_inside({\"a\"}, {\"# c\"})",
    ),
    (
        "toml comment 2",
        "toml.edit('a = 1\\n'):set_trailing_comment({\"a\"}, \"x\\ny\")",
    ),
    (
        "toml comment 3",
        "toml.edit('a = 1\\n'):set_comment({\"nope\"}, \"x\")",
    ),
    (
        "toml layout",
        "toml.edit('a = 1\\n'):layout({indent = 999})",
    ),
    (
        "toml rename",
        "toml.edit('a = 1\\nb = 2\\n'):rename_key({\"a\"}, \"b\")",
    ),
    (
        "toml dotted",
        "toml.edit('a.b = 1\\n[a]\\n'):set({\"a\", \"b\"}, 2)",
    ),
    ("hcl missing", "hcl.edit('a = 1\\n'):remove({\"nope\"})"),
    (
        "hcl wrong kind",
        "hcl.edit('a = 1\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    (
        "hcl wrong kind 2",
        "hcl.edit('a = [1]\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    ("hcl range", "hcl.edit('a = [1, 2]\\n'):remove({\"a\", 9})"),
    (
        "hcl ambiguous",
        "hcl.edit('k = 1\\nk = 2\\n'):set({\"k\"}, 3)",
    ),
    (
        "hcl key exists",
        "hcl.edit('a = 1\\n'):insert({}, \"a\", 2)",
    ),
    ("hcl key type", "hcl.edit('a = 1\\n'):get({yaml.int(1)})"),
    ("hcl parse", "hcl.parse('a = ')"),
    ("hcl parse 2", "hcl.parse('a = \"x')"),
    ("hcl parse edit", "hcl.edit('a = [1,')"),
    (
        "hcl trivia",
        "hcl.edit('a = 1\\n'):set_trivia_before({\"a\"}, {\"b = 2\"})",
    ),
    (
        "hcl trivia 2",
        "hcl.edit('a = 1\\n'):set_trivia_before({\"a\"}, {\"a\\nb\"})",
    ),
    (
        "hcl comment 2",
        "hcl.edit('a = 1\\n'):set_trailing_comment({\"a\"}, \"x\\ny\")",
    ),
    (
        "hcl comment 3",
        "hcl.edit('a = 1\\n'):set_comment({\"nope\"}, \"x\")",
    ),
    (
        "hcl comment 4",
        "hcl.edit('a = 1\\n'):set_key_comment({\"a\"}, \"x\")",
    ),
    (
        "hcl insert name",
        "hcl.edit('a = 1\\n'):insert({}, \"b c\", 1)",
    ),
    (
        "hcl block",
        "hcl.edit('a \"x\" {}\\n'):insert({\"a\"}, \"k\", 1)",
    ),
    (
        "hcl expr",
        "hcl.edit('a = var.x\\n'):set({\"a\", \"b\"}, 1)",
    ),
    ("hcl layout", "hcl.edit('a = 1\\n'):layout({indent = 999})"),
    (
        "hcl rename",
        "hcl.edit('a = 1\\nb = 2\\n'):rename_key({\"a\"}, \"b\")",
    ),
    ("hcl parse dup", "hcl.parse('a = 1\\na = 2\\n')"),
    ("dotenv parse", "dotenv.parse('A =1')"),
    ("dotenv parse 2", "dotenv.parse('A=\"x')"),
    ("dotenv parse 3", "dotenv.parse('=1')"),
    ("dotenv dup", "dotenv.edit('A=1\\nA=2\\n'):set('A', 3)"),
    ("dotenv dup get", "dotenv.edit('A=1\\nA=2\\n'):get('A')"),
    ("dotenv missing", "dotenv.edit('A=1\\n'):remove('B')"),
    (
        "dotenv line",
        "dotenv.edit('A=1\\n'):remove('A', {line = 9})",
    ),
    ("dotenv expand", "dotenv.parse('A=${B}')"),
    (
        "dotenv expand cycle",
        "dotenv.parse('A=${B}\\nB=${A}', {expand = 'any'})",
    ),
    (
        "dotenv expand missing",
        "dotenv.parse('A=${B:?need}', {expand = 'earlier'})",
    ),
    ("dotenv bad name", "dotenv.edit('A=1\\n'):set('a b', 1)"),
    (
        "dotenv bad value",
        "dotenv.edit('A=1\\n'):set('A', 'x\\0y')",
    ),
    ("dotenv utf8", "dotenv.parse('A=\\255')"),
    ("json lone surrogate", r#"json.parse('"\\ud800"')"#),
    ("json big", r#"json.parse('[1e999]')"#),
    (
        "yaml unrep block",
        "yaml.edit('a: |\\n  x\\n'):set_style({\"a\"}, \"plain\")",
    ),
    (
        "yaml unrep set_comment flow",
        "yaml.edit('a: [1, 2]\\n'):set_comment({\"a\", 2}, \"x\")",
    ),
    (
        "yaml set_style bad",
        "yaml.edit('a: 1\\n'):set_style({\"a\"}, \"zig\")",
    ),
    ("yaml alias unknown", "yaml.parse('a: *y')"),
    ("yaml tag", "yaml.parse('a: !Ref x')"),
    ("yaml complex key", "yaml.parse('? [1]\\n: x\\n')"),
    (
        "yaml billion",
        "yaml.parse('a: &a [1,1,1]\\nb: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a,*a]\\nc: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b,*b]\\nd: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c,*c]\\ne: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d,*d]\\nf: &f [*e,*e,*e,*e,*e,*e,*e,*e,*e,*e]\\ng: &g [*f,*f,*f,*f,*f,*f,*f,*f,*f,*f]\\nh: &h [*g,*g,*g,*g,*g,*g,*g,*g,*g,*g]\\ni: [*h,*h,*h,*h,*h,*h,*h,*h,*h,*h]\\n')",
    ),
    (
        "yaml big",
        "yaml.parse('a: 123456789012345678901234567890')",
    ),
    ("yaml depth", "yaml.parse('[[[[1]]]]', {max_depth = 2})"),
    (
        "yaml to_string deep",
        "local t = {} ; local c = t ; for i = 1, 300 do c.a = {} ; c = c.a end ; yaml.to_string(t)",
    ),
    ("yaml fix", "yaml.edit('a: 1\\n'):fix('nope')"),
    ("toml scalar", "toml.parse('a = 0x')"),
    ("toml datetime", "toml.parse('a = 2024-13-45')"),
    ("toml redefined", "toml.parse('[a]\\n[a]\\n')"),
    ("toml not table", "toml.parse('a = 1\\n[a.b]\\n')"),
    ("toml depth", "toml.parse('a = [[[[1]]]]', {max_depth = 2})"),
    (
        "toml unrep inline",
        "toml.edit('a = {b.c = 1}\\n'):set({\"a\", \"b\"}, 2)",
    ),
    (
        "toml unrep comment",
        "toml.edit('a = [1, 2]\\n'):set_comment({\"a\", 1}, \"x\")",
    ),
    (
        "toml comment ctrl",
        "toml.edit('a = 1\\n'):set_comment({\"a\"}, \"x\\0y\")",
    ),
    ("toml move", "toml.edit('a = 1\\n'):move({}, 1)"),
    ("toml remove root", "toml.edit('a = 1\\n'):remove({})"),
    ("toml to_string", "toml.to_string({a = null})"),
    ("hcl clash", "hcl.parse('a = 1\\na {}\\n')"),
    ("hcl depth", "hcl.parse('a = [[[[1]]]]', {max_depth = 2})"),
    (
        "hcl unrep comment",
        "hcl.edit('a = [1, 2]\\n'):set_comment({\"a\", 1}, \"x\")",
    ),
    ("hcl remove root", "hcl.edit('a = 1\\n'):remove({})"),
    (
        "hcl value in path",
        "hcl.edit('a = {b = [1,'):get({\"a\", \"b\"})",
    ),
    (
        "json comment close",
        "json.edit('{\"a\": /* x */ 1}', {comments = true}):set_comment({\"a\"}, \"x\")",
    ),
    ("json depth", "json.parse('[[[[1]]]]', {max_depth = 2})"),
    (
        "json to_string deep",
        "local t = {} ; local c = t ; for i = 1, 300 do c.a = {} ; c = c.a end ; json.to_string(t)",
    ),
    ("dotenv missing key", "dotenv.edit('A=1\\n'):set('', 1)"),
];

const FORBIDDEN: &[&str] = &[
    "::",
    "Seg",
    "SyntaxKind",
    "KeyBuf",
    "Some(",
    "None",
    "at byte",
    " byte ",
    "NodeKind",
    "Option",
    "Err(",
    "Ok(",
    "Result",
    "Vec<",
    "&str",
    "usize",
    "TextSize",
    "TextRange",
    "rowan",
    "remove_leading_comment",
    "remove_trailing_comment",
    "remove_key_comment",
    "set_leading_comment",
    "set_trailing_comment(",
    "insert_member",
    "insert_element",
    "attempt to call",
    "$.\"",
    "$#",
    "of the input",
    "unwrap",
    "panicked",
];

fn leaks(label: &str, msg: &str) -> Vec<String> {
    let mut out = Vec::new();
    for f in FORBIDDEN {
        if msg.contains(f) {
            out.push(format!("{label}: contains `{f}`: {msg}"));
        }
    }
    out
}

#[test]
fn no_failure_message_leaks_rust_vocabulary() {
    let lua = lua();
    let mut all = Vec::new();
    for (label, script) in CASES {
        match lua.load(*script).exec() {
            Ok(()) => all.push(format!("{label}: DID NOT FAIL")),
            Err(e) => {
                let msg = e.to_string();
                let first = msg.lines().next().unwrap_or("").to_string();
                all.extend(leaks(label, &first));
            }
        }
    }
    assert!(all.is_empty(), "boundary leaks:\n{}", all.join("\n"));
}
