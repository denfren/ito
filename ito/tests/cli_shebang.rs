use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::TempDir;

fn ito() -> Command {
    Command::cargo_bin("ito").unwrap()
}

#[test]
fn shebang_line_is_stripped_before_execution() {
    let dir = TempDir::new().unwrap();
    let script = dir.path().join("s.lua");
    fs::write(&script, "#!/usr/bin/env ito\nprint(\"ok\")\n").unwrap();
    ito()
        .args(["-C", dir.path().to_str().unwrap(), script.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("ok"));
}

#[test]
fn shebang_stripping_preserves_line_numbers_in_errors() {
    let dir = TempDir::new().unwrap();
    let script = dir.path().join("s.lua");
    fs::write(
        &script,
        "#!/usr/bin/env ito\nprint(\"ok\")\nerror(\"boom\")\n",
    )
    .unwrap();
    ito()
        .args(["-C", dir.path().to_str().unwrap(), script.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains(":3: boom"));
}

#[test]
fn non_shebang_first_line_starting_with_hash_bang_is_untouched_when_absent() {
    let dir = TempDir::new().unwrap();
    let script = dir.path().join("s.lua");
    fs::write(&script, "print(\"no shebang\")\n").unwrap();
    ito()
        .args(["-C", dir.path().to_str().unwrap(), script.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("no shebang"));
}

#[test]
fn shebang_stripped_for_ied_too() {
    let dir = TempDir::new().unwrap();
    let edit = dir.path().join("e.luau");
    fs::write(&edit, "#!/usr/bin/env ied\nprint(\"edited\")\n").unwrap();
    Command::cargo_bin("ied")
        .unwrap()
        .arg(&edit)
        .assert()
        .success()
        .stdout(predicate::str::contains("edited"));
}

#[cfg(unix)]
fn shebang_script(dir: &std::path::Path, flags: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;

    let bin = assert_cmd::cargo::cargo_bin("ito");
    let script = dir.join("s.ito");
    fs::write(
        &script,
        format!("#!/usr/bin/env -S {} {flags}\n{body}", bin.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn run_shebang_script(dir: &std::path::Path, args: &[&str]) -> assert_cmd::assert::Assert {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(5);
    let output = loop {
        let mut cmd = std::process::Command::new("./s.ito");
        cmd.current_dir(dir).args(args);
        match cmd.output() {
            Ok(output) => break output,
            Err(err) if err.raw_os_error() == Some(libc::ETXTBSY) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("failed to execute ./s.ito: {err}"),
        }
    };
    assert_cmd::assert::Assert::new(output)
}

#[test]
#[cfg(unix)]
fn executed_shebang_script_reports_the_right_line() {
    let dir = TempDir::new().unwrap();
    shebang_script(dir.path(), "", "print(\"ok\")\nerror(\"boom\")\n");
    run_shebang_script(dir.path(), &[])
        .code(3)
        .stderr(predicate::str::contains(":3: boom"));
}

#[test]
#[cfg(unix)]
fn executed_shebang_script_owns_its_arguments() {
    let dir = TempDir::new().unwrap();
    shebang_script(dir.path(), "", "print(table.concat(argv, \"|\"))\n");
    run_shebang_script(dir.path(), &["-v", "--doc", "x"])
        .success()
        .stdout(predicate::str::contains("-v|--doc|x"));
}

#[test]
#[cfg(unix)]
fn shebang_script_with_dash_c_is_found_and_reroots_fs() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("marker.txt"), "outer").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/marker.txt"), "inner").unwrap();
    shebang_script(
        dir.path(),
        "-C sub",
        "print(\"marker=\" .. tostring(fs.read(\"marker.txt\")))\n",
    );

    run_shebang_script(dir.path(), &[])
        .success()
        .stdout(predicate::str::contains("marker=inner"));
}
