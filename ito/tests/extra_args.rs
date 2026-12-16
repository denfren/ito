use assert_cmd::Command;

fn run(src: &str) -> assert_cmd::assert::Assert {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("s.luau");
    std::fs::write(&script, src).unwrap();
    Command::cargo_bin("ito")
        .unwrap()
        .current_dir(dir.path())
        .arg(&script)
        .assert()
}

const PRELUDE: &str = r#"
local function expect_err(f, msg)
    local ok, err = pcall(f)
    assert(not ok, "expected an error: " .. msg)
    err = tostring(err)
    assert(string.find(err, msg, 1, true), "got: " .. err)
end
"#;

fn check(body: &str) {
    run(&format!("{PRELUDE}\n{body}\nprint('done')"))
        .success()
        .stdout("done\n");
}

#[test]
fn sync_function() {
    check(
        r#"
expect_err(function() time.parse_delta("1h", "foo") end,
    "time.parse_delta: unexpected argument #2 (takes at most 1)")
assert(time.parse_delta("1h", nil) == 3600)
expect_err(function() time.now(1) end, "time.now: unexpected argument #1 (takes no arguments)")
expect_err(function() time.parse_delta("1h", nil, 5) end,
    "time.parse_delta: unexpected argument #3 (takes at most 1)")
"#,
    );
}

#[test]
fn async_function() {
    check(
        r#"
task.wait("1ms")
task.wait("1ms", nil)
expect_err(function() task.wait("1ms", "x") end,
    "task.wait: unexpected argument #2 (takes at most 1)")
fs.write("f.txt", "x")
expect_err(function() hash.sha256_file("f.txt", "f.txt") end,
    "hash.sha256_file: unexpected argument #2 (takes at most 1)")
"#,
    );
}

#[test]
fn methods_on_a_handle() {
    check(
        r#"
local c = json.edit('{"a": 1}')
assert(c:parse({"a"}) == 1)
assert(c:parse({"a"}, nil) == 1)
expect_err(function() c:parse({"a"}, "b") end, "c:parse: unexpected argument #2 (takes at most 1)")
-- an async method
local cmd = proc.command({"true"})
expect_err(function() cmd:run("x") end, "cmd:run: unexpected argument #1 (takes no arguments)")
assert(proc.command({"true"}):run().success)
"#,
    );
}

#[test]
fn options_table_function() {
    check(
        r#"
assert(json.parse("[1]", {max_depth = 4})[1] == 1)
assert(json.parse("[1]", nil, nil)[1] == 1)
expect_err(function() json.parse("[1]", {}, "x") end,
    "json.parse: unexpected argument #3 (takes at most 2)")
-- the options table keeps its own key check
expect_err(function() json.parse("[1]", {bogus = true}) end, "json.parse: bad option `bogus`")
"#,
    );
}

#[test]
fn variadic_functions_are_unlimited() {
    check(
        r#"
assert(path.join("a", "b", "c", "d") == "a/b/c/d")
local h = task.spawn(function(a, b, c) return a + b + c end, 1, 2, 3)
assert(task.await(h) == 6)
"#,
    );
}
