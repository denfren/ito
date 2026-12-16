use assert_cmd::Command;
use assert_cmd::assert::Assert;
use predicates::prelude::*;

fn ito() -> Command {
    Command::cargo_bin("ito").unwrap()
}

fn ied() -> Command {
    Command::cargo_bin("ied").unwrap()
}

trait RunScript {
    fn run_script(&mut self, src: &str, args: &[&str]) -> Assert;
}

impl RunScript for Command {
    fn run_script(&mut self, src: &str, args: &[&str]) -> Assert {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("s.luau");
        std::fs::write(&script, src).unwrap();
        self.arg(&script).args(args).assert()
    }
}

const ECHO: &str = r#"
local up = cli.opt("u/upper", "shout it")
local word = cli.arg("word", "what to say")
function main()
    cli.parse()
    local w = word()
    if up() then w = w:upper() end
    print(w)
end
"#;

#[test]
fn every_binary_has_cli() {
    ito()
        .run_script("print(type(cli))", &[])
        .success()
        .stdout(predicate::str::contains("table"));

    ied()
        .run_script("print(type(cli))", &[])
        .success()
        .stdout(predicate::str::contains("table"));
}

#[test]
fn parses_options_and_positionals() {
    ito()
        .run_script(ECHO, &["--upper", "hello"])
        .success()
        .stdout(predicate::str::contains("HELLO"));
}

const EDIT: &str = r#"
local suffix = cli.opt("s/suffix=", "text to append")
local target = cli.arg("target", "file to edit")
function main()
    cli.parse()
    local p = target()
    fs.write(p, fs.read(p) .. (suffix() or "!"))
end
"#;

fn fixture() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f.txt"), "hello").unwrap();
    let path = dir.path().to_str().unwrap().to_string();
    (dir, path)
}

#[test]
fn ied_diff_reports_the_change() {
    let (dir, path) = fixture();
    ied()
        .args(["-C", &path, "--diff"])
        .run_script(EDIT, &["-s", "?", "f.txt"])
        .success()
        .stdout(predicate::str::contains("+hello?"));

    let on_disk = std::fs::read_to_string(dir.path().join("f.txt")).unwrap();
    assert_eq!(on_disk, "hello");
}

#[test]
fn ied_help_replaces_the_report() {
    let (dir, path) = fixture();
    ied()
        .args(["-C", &path, "--diff"])
        .run_script(EDIT, &["--help"])
        .success()
        .stdout(predicate::str::contains("Usage:").and(predicate::str::contains("+hello?").not()));
    let on_disk = std::fs::read_to_string(dir.path().join("f.txt")).unwrap();
    assert_eq!(on_disk, "hello");
}

#[test]
fn ied_usage_error_writes_no_report() {
    let (_dir, path) = fixture();
    ied()
        .args(["-C", &path, "--diff"])
        .run_script(EDIT, &["--nope"])
        .code(2)
        .stdout(predicate::str::is_empty());
}

#[test]
fn ied_help_does_not_write_even_under_w() {
    let (dir, path) = fixture();
    ied()
        .args(["-C", &path, "--write"])
        .run_script(EDIT, &["--help"])
        .success();
    let on_disk = std::fs::read_to_string(dir.path().join("f.txt")).unwrap();
    assert_eq!(on_disk, "hello");
}

#[test]
fn help_goes_to_stdout_and_exits_zero() {
    ito()
        .run_script(ECHO, &["--help"])
        .success()
        .stdout(predicate::str::contains("-u, --upper"))
        .stderr(predicate::str::is_empty());
}

#[test]
fn usage_errors_go_to_stderr_and_exit_two() {
    ito()
        .run_script(ECHO, &["--bogus"])
        .code(2)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("unknown option \"--bogus\""));
}

#[test]
fn a_missing_required_argument_is_a_usage_error() {
    ito()
        .run_script(ECHO, &[])
        .code(2)
        .stderr(predicate::str::contains("missing required argument <word>"));
}

#[test]
fn help_beats_a_missing_required_argument() {
    ito()
        .run_script(ECHO, &["--help"])
        .success()
        .stdout(predicate::str::contains("Usage:"));
}

#[test]
fn a_script_error_is_still_exit_three() {
    ito()
        .run_script(r#"cli.parse() error("boom")"#, &[])
        .code(3);
}

#[test]
fn a_bad_spec_is_a_script_error_not_a_usage_error() {
    ito()
        .run_script(r#"cli.opt("ab/cd=x")"#, &[])
        .code(3)
        .stderr(predicate::str::contains("bad option spec"));
}

#[test]
fn usage_line_names_no_program() {
    ito()
        .run_script(ECHO, &["--help"])
        .success()
        .stdout(predicate::str::contains("ito").not());
}

#[test]
fn help_after_the_script_is_the_scripts_own() {
    ito()
        .run_script(ECHO, &["--help"])
        .success()
        .stdout(predicate::str::contains("what to say"))
        .stdout(predicate::str::contains("full ito standard library").not());
}

#[test]
fn binary_flag_spellings_reach_cli_parse() {
    ito()
        .run_script(
            r#"local v = cli.opt("v/verbose", "chatty")
               function main() cli.parse() print("v=" .. tostring(v())) end"#,
            &["-v"],
        )
        .success()
        .stdout(predicate::str::contains("v=true"));
}
