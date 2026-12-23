//! Script segments drawn by `gpy prompt` with the agent disabled: a replaced
//! script against the session state its predecessor left.

use crate::harness::{Run, Shell};
use std::path::{Path, PathBuf};

/// The line a segment prints when the circuit breaker turns it off.
const DISABLED: &str = "disabled for this shell";

/// Scaffold plugin `id` and give it a script with body `body`.
fn scaffold(shell: &Shell, id: &str, body: &str) -> PathBuf {
    shell
        .sandbox
        .gpy(&["plugin", "new", id])
        .assert_success("gpy plugin new");
    let dir = shell.sandbox.env.plugins_dir().join(id);
    write_script(&dir, id, body);
    dir
}

fn write_script(plugin: &Path, id: &str, body: &str) {
    std::fs::write(
        plugin.join(format!("bin/{id}.sh")),
        format!("#!/bin/sh\n{body}\n"),
    )
    .expect("write script");
}

/// The prompt of the shell's command number `cmd`.
fn render(shell: &Shell, cmd: &str) -> Run {
    let mut command = shell.command(shell.root());
    command.args(["--cmd", cmd]).env("GPY_AGENT_ENABLED", "0");
    Shell::run(&mut command)
}

/// Install, over plugin `id`, a copy of it whose script has body `body`.
fn reinstall(shell: &Shell, id: &str, body: &str) {
    let copy = shell
        .sandbox
        .env
        .private_copy_of(&shell.sandbox.env.plugins_dir().join(id));
    write_script(&copy, id, body);
    shell
        .sandbox
        .gpy(&["plugin", "install", &copy.to_string_lossy(), "--force"])
        .assert_success("gpy plugin install --force");
}

/// A shell whose `slow` segment has timed out twice.
fn tripped_shell() -> Shell {
    let shell = Shell::new("\"slow\"");
    scaffold(&shell, "slow", "sleep 1");
    render(&shell, "1");
    let second = render(&shell, "2");
    assert!(second.stderr.contains(DISABLED), "{}", second.stderr);
    shell
}

#[test]
fn reinstalled_script_is_no_longer_off() {
    let shell = tripped_shell();
    reinstall(&shell, "slow", "echo FIXED");

    let run = render(&shell, "3");

    assert!(run.stdout.contains("FIXED"), "{:?}", run.stdout);
}

#[test]
fn reinstall_of_the_same_version_drops_the_cached_text() {
    let shell = Shell::new("\"seg\"");
    let dir = scaffold(&shell, "seg", "echo OLD");
    let manifest = dir.join("segments/seg.toml");
    let text = std::fs::read_to_string(&manifest).expect("read segment manifest");
    std::fs::write(&manifest, text.replace("ttl_secs = 5", "ttl_secs = 600"))
        .expect("write segment manifest");
    let first = render(&shell, "1");
    assert!(first.stdout.contains("OLD"), "{:?}", first.stdout);

    reinstall(&shell, "seg", "echo NEW");
    let second = render(&shell, "2");

    assert!(second.stdout.contains("NEW"), "{:?}", second.stdout);
    assert!(!second.stdout.contains("OLD"), "{:?}", second.stdout);
}

#[test]
fn an_unchanged_script_stays_off() {
    let shell = tripped_shell();

    for cmd in ["3", "4"] {
        let run = render(&shell, cmd);
        assert!(!run.stderr.contains(DISABLED), "{cmd}: {}", run.stderr);
    }
}

#[test]
fn a_repaint_after_a_reinstall_keeps_the_text() {
    let shell = Shell::new("\"seg\"");
    scaffold(&shell, "seg", "echo OLD");
    render(&shell, "1");

    reinstall(&shell, "seg", "echo NEW");
    let repaint = render(&shell, "1");

    assert!(repaint.stdout.contains("OLD"), "{:?}", repaint.stdout);
}
