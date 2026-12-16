use assert_cmd::Command;
use assert_cmd::assert::Assert;
use predicates::prelude::*;

trait RunScript {
    fn run_script(&mut self, src: &str) -> Assert;
}

impl RunScript for Command {
    fn run_script(&mut self, src: &str) -> Assert {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("s.luau");
        std::fs::write(&script, src).unwrap();
        self.arg(&script).assert()
    }
}

fn ito() -> Command {
    Command::cargo_bin("ito").unwrap()
}

fn signal_self_and_wait(name: &str) -> String {
    format!(
        r#"proc.command({{ "kill", "-{name}", tostring(proc.pid()) }}):run()
           for _ = 1, 200 do
               task.wait("5ms")
           end"#
    )
}

#[test]
fn trap_runs_on_delivery_and_counts_it() {
    let script = format!(
        r#"
        local seen = {{}}
        proc.trap(proc.SIGUSR1, function(sig)
            seen.signal = sig
            seen.count = (seen.count or 0) + 1
        end)
        {}
        print("signal=" .. tostring(seen.signal) .. " count=" .. tostring(seen.count))
        "#,
        signal_self_and_wait("USR1")
    );
    ito()
        .run_script(&script)
        .success()
        .stdout(predicate::str::contains(format!(
            "signal={} count=1",
            libc::SIGUSR1
        )));
}

#[test]
fn retrapping_replaces_rather_than_stacks() {
    let script = format!(
        r#"
        local hits = {{}}
        proc.trap(proc.SIGUSR2, function() table.insert(hits, "first") end)
        proc.trap(proc.SIGUSR2, function() table.insert(hits, "second") end)
        {}
        print("hits=" .. #hits .. " last=" .. hits[#hits])
        "#,
        signal_self_and_wait("USR2")
    );
    ito()
        .run_script(&script)
        .success()
        .stdout(predicate::str::contains("hits=1 last=second"));
}

#[test]
fn untrap_silences_the_signal() {
    let script = format!(
        r#"
        local hits = {{}}
        proc.trap(proc.SIGHUP, function() table.insert(hits, true) end)
        proc.untrap(proc.SIGHUP)
        {}
        print("hits=" .. #hits)
        "#,
        signal_self_and_wait("HUP")
    );
    ito()
        .run_script(&script)
        .success()
        .stdout(predicate::str::contains("hits=0"));
}

#[test]
fn untrap_then_retrap_reuses_the_worker() {
    let script = format!(
        r#"
        local hits = {{}}
        proc.trap(proc.SIGALRM, function() table.insert(hits, "first") end)
        proc.untrap(proc.SIGALRM)
        proc.trap(proc.SIGALRM, function() table.insert(hits, "second") end)
        {}
        print("hits=" .. #hits .. " last=" .. hits[#hits])
        "#,
        signal_self_and_wait("ALRM")
    );
    ito()
        .run_script(&script)
        .success()
        .stdout(predicate::str::contains("hits=1 last=second"));
}

#[test]
fn an_untrapped_signal_keeps_its_default_disposition() {
    let script = r#"
        proc.trap(proc.SIGUSR1, function() end) -- unrelated signal, irrelevant here
        proc.command({ "kill", "-TERM", tostring(proc.pid()) }):run()
        for _ = 1, 200 do
            task.wait("5ms")
        end
        print("should not print: the process should have died of SIGTERM")
    "#;
    let assert = ito().run_script(script);
    let output = assert.get_output();
    assert!(
        !output.status.success(),
        "an untrapped SIGTERM should have killed the process, got: {output:?}"
    );
}

#[test]
fn proc_exit_terminates_immediately_with_the_given_code() {
    ito()
        .run_script("proc.exit(7) print(\"unreachable\")")
        .code(7)
        .stdout(predicate::str::contains("unreachable").not());
}

#[test]
fn proc_exit_defaults_to_zero() {
    ito().run_script("proc.exit()").code(0);
}

#[test]
fn kill_and_stop_are_rejected_by_the_cli_script_too() {
    ito()
        .run_script("proc.trap(proc.SIGKILL, function() end)")
        .code(3)
        .stderr(predicate::str::contains("cannot be trapped"));
}
