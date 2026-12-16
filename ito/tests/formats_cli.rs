use assert_cmd::Command;
use predicates::prelude::*;

fn run(src: &str) -> assert_cmd::assert::Assert {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("s.luau");
    std::fs::write(&script, src).unwrap();
    Command::cargo_bin("ito").unwrap().arg(&script).assert()
}

#[test]
fn json_end_to_end() {
    run(r#"
        local t = json.parse('{"a": [1, 2]}')
        local c = json.edit('{"a": 1}')
        c:set({"a"}, t.a[2])
        print(json.to_string(t), c:to_string())
    "#)
    .success()
    .stdout(predicate::str::contains(r#"{"a":[1,2]}"#))
    .stdout(predicate::str::contains(r#"{"a": 2}"#));
}

#[test]
fn yaml_end_to_end() {
    run(r#"
        local t = yaml.parse("a: [1, 2]\nb: ~\n")
        local c = yaml.edit("a: 1 # keep\n")
        c:set({"a"}, t.a[2])
        print(yaml.to_string({a = t.a[2]}), c:to_string())
    "#)
    .success()
    .stdout(predicate::str::contains("a: 2\n"))
    .stdout(predicate::str::contains("a: 2 # keep\n"));
}

#[test]
fn toml_end_to_end() {
    run(r#"
        local t = toml.parse("a = [1, 2]\n")
        local c = toml.edit("a = 1 # keep\n")
        c:set({"a"}, t.a[2])
        print(toml.to_string({a = t.a[2]}), c:to_string())
    "#)
    .success()
    .stdout(predicate::str::contains("a = 2\n"))
    .stdout(predicate::str::contains("a = 2 # keep\n"));
}

#[test]
fn hcl_end_to_end() {
    run(r#"
        local t = hcl.parse("a = [1, 2]\n")
        local c = hcl.edit("a = 1 # keep\n")
        c:set({"a"}, t.a[2])
        print(hcl.to_body_string({a = t.a[2]}), c:to_string())
    "#)
    .success()
    .stdout(predicate::str::contains("a = 2\n"))
    .stdout(predicate::str::contains("a = 2 # keep\n"));
}

#[test]
fn dotenv_end_to_end() {
    run(r#"
        local t = dotenv.parse("A=1\nB=${A}\n", {expand = "earlier"})
        local c = dotenv.edit("A=1\nB=2\n")
        c:set("A", "3")
        print(t.B, c:to_string())
    "#)
    .success()
    .stdout(predicate::str::contains("1"))
    .stdout(predicate::str::contains("A=3\nB=2\n"));
}

#[test]
fn format_help_topics_are_embedded() {
    for topic in ["json", "yaml", "toml", "hcl", "dotenv"] {
        Command::cargo_bin("ito")
            .unwrap()
            .args(["--doc", topic])
            .assert()
            .success()
            .stdout(predicate::str::is_empty().not());
    }
}
