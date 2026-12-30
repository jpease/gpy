//! `gpy doctor` verdicts: agent state, IPC client, versions; Unix-only.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests assert by panicking"
)]

mod common;

use common::agent_sandbox::AgentSandbox;
use common::cli_harness::{CliCommandResult, lone_gpy};
use common::fake_agent::{Behaviour, FakeAgent};
use common::fixtures::bind_silent_socket;
use std::path::Path;
use std::time::Duration;

const ALL_PASSED: &str = "ok: All checks passed.";

/// The summary headline when warnings were printed but no check failed.
const NO_FAILURE: &str = "No check failed;";

/// `gpy doctor` from a `gpy` with no sibling `gpy-agent`, PATH holding just
/// `bin_dir`, and `config` as the user config.
fn doctor_with_agent_path(
    sandbox: &AgentSandbox,
    bin_dir: &Path,
    config: &str,
) -> CliCommandResult {
    sandbox.env.write_config(config).expect("write config");
    sandbox
        .env
        .run_program_with_env(&lone_gpy(&sandbox.env), &["doctor"], &[("PATH", bin_dir)])
        .expect("run gpy doctor")
}

fn make_executable(path: &Path) {
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn doctor_fails_when_a_script_segment_times_out() {
    let sandbox = AgentSandbox::new();
    let plugin = sandbox.env.plugins_dir().join("slow");
    for dir in ["segments", "bin"] {
        std::fs::create_dir_all(plugin.join(dir)).unwrap();
    }
    std::fs::write(
        plugin.join("plugin.toml"),
        "id = \"slow\"\nname = \"slow\"\nversion = \"0.1.0\"\napi_version = \"v1\"\n\
         entry_type = \"script\"\nprovided_segments = [\"slow\"]\n",
    )
    .unwrap();
    std::fs::write(
        plugin.join("segments/slow.toml"),
        "command = \"bin/slow.sh\"\ntimeout_ms = 50\n",
    )
    .unwrap();
    std::fs::write(plugin.join("bin/slow.sh"), "sleep 5\n").unwrap();
    // Discovery refuses group- or world-writable plugin files, whatever the umask.
    for path in ["", "segments", "bin"] {
        make_executable(&plugin.join(path));
    }
    for path in ["plugin.toml", "segments/slow.toml", "bin/slow.sh"] {
        make_executable(&plugin.join(path));
    }
    sandbox
        .env
        .write_config("[ui]\nenabled_segments = [\"slow\"]\n")
        .unwrap();

    let doctor = sandbox.gpy(&["doctor"]);
    assert!(
        doctor.stdout.contains("killed after timeout_ms 50"),
        "{doctor:?}"
    );
    assert_eq!(doctor.exit_code, 1_i32, "{doctor:?}");
}

#[test]
fn doctor_names_the_ci_hosts_line_for_an_unlisted_remote() {
    let sandbox = AgentSandbox::new();
    let repo = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "remote",
            "add",
            "origin",
            "git@git.example.com:group/name.git",
        ],
    ] {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    sandbox
        .env
        .write_config("[git]\nci_enabled = true\nci_hosts = [\"ghe.example.com=github\"]\n")
        .unwrap();

    let output = sandbox
        .env
        .gpy_command()
        .arg("doctor")
        .current_dir(repo.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("ci_hosts = [\"ghe.example.com=github\", \"git.example.com=gitlab\"]"),
        "{stdout}"
    );
}

#[test]
fn doctor_reports_not_running_when_no_agent() {
    let sandbox = AgentSandbox::new();

    let doctor = sandbox.gpy(&["doctor"]);
    assert_eq!(
        doctor.exit_code, 0_i32,
        "a not-running agent only warns: {doctor:?}"
    );
    assert!(
        doctor.stdout.contains("warn: Process: Not running"),
        "{doctor:?}"
    );
    assert!(
        doctor
            .stdout
            .contains("Hint: Start the agent with `gpy start`"),
        "the hint must name the real command: {doctor:?}"
    );
    assert!(
        !doctor.stdout.contains("gpy agent start"),
        "no nonexistent `gpy agent start` command in the hint: {doctor:?}"
    );
    assert!(
        !doctor.stdout.contains("ok: Process: Running"),
        "{doctor:?}"
    );
    assert!(doctor.stdout.contains(NO_FAILURE), "{doctor:?}");
}

#[test]
fn doctor_accepts_agent_disabled_via_config() {
    let sandbox = AgentSandbox::new();
    sandbox
        .env
        .write_config("[agent]\nenabled = false\n")
        .expect("write config");

    let doctor = sandbox.gpy(&["doctor"]);
    assert_eq!(
        doctor.exit_code, 0_i32,
        "a disabled agent is not a health failure: {doctor:?}"
    );
    assert!(
        doctor
            .stdout
            .contains("Process: Disabled via config (agent.enabled = false)"),
        "{doctor:?}"
    );
    assert!(!doctor.stdout.contains("Not running"), "{doctor:?}");
    assert!(
        doctor.stdout.contains("ok: Agent binary: Found ("),
        "the working gpy-agent must pass the binary check: {doctor:?}"
    );
    let sibling = Path::new(env!("CARGO_BIN_EXE_gpy")).with_file_name("gpy-agent");
    assert!(
        doctor
            .stdout
            .contains(&format!("Found ({})", sibling.display())),
        "{doctor:?}"
    );
}

/// `gpy doctor` in `sandbox` with `GPY_AGENT_ENABLED` set to `value`.
fn doctor_with_agent_enabled(sandbox: &AgentSandbox, value: &str) -> CliCommandResult {
    let [(socket_key, socket)] = sandbox.socket_env();
    sandbox
        .env
        .run_gpy_with_env(
            &["doctor"],
            &[(socket_key, socket.as_str()), ("GPY_AGENT_ENABLED", value)],
        )
        .expect("spawn gpy doctor")
}

/// `GPY_AGENT_ENABLED` wins over `agent.enabled` both ways, and doctor
/// names the switch that decided.
#[test]
fn doctor_names_gpy_agent_enabled_when_it_decides() {
    let enabled = AgentSandbox::new();
    let forced_off = doctor_with_agent_enabled(&enabled, "0");
    assert_eq!(forced_off.exit_code, 0_i32, "{forced_off:?}");
    assert!(
        forced_off
            .stdout
            .contains("Process: Disabled via GPY_AGENT_ENABLED"),
        "{forced_off:?}"
    );

    let disabled = AgentSandbox::new();
    disabled
        .env
        .write_config("[agent]\nenabled = false\n")
        .expect("write config");
    let forced_on = doctor_with_agent_enabled(&disabled, "1");
    assert!(
        !forced_on.stdout.contains("Disabled via"),
        "the environment turned the agent on, so it is probed: {forced_on:?}"
    );
    assert!(forced_on.stdout.contains("Not running"), "{forced_on:?}");
}

#[test]
fn doctor_fails_a_gpy_agent_whose_version_probe_fails() {
    let sandbox = AgentSandbox::new();
    let disabled = "[agent]\nenabled = false\n";
    let bin_dir = sandbox.env.root().join("broken-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let agent = bin_dir.join("gpy-agent");
    std::fs::write(&agent, "#!/bin/sh\necho 'loader failed' >&2\nexit 42\n").unwrap();
    make_executable(&agent);

    let broken = doctor_with_agent_path(&sandbox, &bin_dir, disabled);
    assert_eq!(broken.exit_code, 1_i32, "{broken:?}");
    let binary_report = broken
        .stdout
        .split_once("Agent binary:")
        .map(|(_, report)| report)
        .expect("doctor ran the binary check");
    assert!(binary_report.contains("42"), "exit status: {broken:?}");
    assert!(
        binary_report.contains("loader failed"),
        "stderr: {broken:?}"
    );

    let empty_dir = sandbox.env.root().join("empty-bin");
    std::fs::create_dir_all(&empty_dir).unwrap();
    let missing = doctor_with_agent_path(&sandbox, &empty_dir, disabled);
    assert_eq!(missing.exit_code, 1_i32, "{missing:?}");
    assert_ne!(
        missing
            .stdout
            .lines()
            .find(|line| line.contains("Agent binary")),
        broken
            .stdout
            .lines()
            .find(|line| line.contains("Agent binary")),
        "a failing binary must be reported differently from a missing one"
    );
}

#[test]
fn doctor_fails_when_the_socket_does_not_answer() {
    let sandbox = AgentSandbox::new();
    let _listener = bind_silent_socket(&sandbox.socket_path);

    let doctor = sandbox.gpy(&["doctor"]);
    assert_eq!(doctor.exit_code, 1_i32, "{doctor:?}");
    assert!(
        doctor.stdout.contains(&format!(
            "FAIL: Process: Not answering on {}",
            sandbox.socket_path.display()
        )),
        "{doctor:?}"
    );
    assert!(doctor.stdout.contains("gpy restart"), "{doctor:?}");
    assert!(
        doctor.stdout.contains("FAIL: Issues were found."),
        "{doctor:?}"
    );
}

#[test]
fn doctor_warns_on_a_refusing_socket() {
    let sandbox = AgentSandbox::new();
    drop(bind_silent_socket(&sandbox.socket_path));
    assert!(sandbox.socket_path.exists(), "the stale socket file stays");

    let doctor = sandbox.gpy(&["doctor"]);
    assert_eq!(doctor.exit_code, 0_i32, "{doctor:?}");
    assert!(
        doctor.stdout.contains("warn: Process: Not running"),
        "{doctor:?}"
    );
    assert!(doctor.stdout.contains(NO_FAILURE), "{doctor:?}");
}

#[test]
fn doctor_warns_on_a_busy_agent() {
    let sandbox = AgentSandbox::new();
    let _agent =
        FakeAgent::spawn_with(&sandbox.socket_path, Behaviour::DropsUnread, Duration::ZERO);

    let doctor = sandbox.gpy(&["doctor"]);
    assert_eq!(doctor.exit_code, 0_i32, "{doctor:?}");
    assert!(
        doctor
            .stdout
            .lines()
            .any(|line| line.contains("warn:") && line.contains("too busy")),
        "{doctor:?}"
    );
    assert!(doctor.stdout.contains(NO_FAILURE), "{doctor:?}");
}

#[test]
fn doctor_reports_running_with_a_live_agent() {
    let sandbox = AgentSandbox::new();
    sandbox.start_and_wait();

    let doctor = sandbox.gpy(&["doctor"]);
    doctor.assert_success("gpy doctor with a live agent");
    assert!(doctor.stdout.contains("ok: Process: Running"), "{doctor:?}");
    assert!(doctor.stdout.contains(ALL_PASSED), "{doctor:?}");
}

#[test]
fn doctor_fails_on_an_overlong_socket_path() {
    let sandbox = AgentSandbox::new();
    let long = format!("/tmp/{}", "a".repeat(115));
    assert_eq!(long.len(), 120_usize);

    let doctor = sandbox
        .env
        .run_gpy_with_env(&["doctor"], &[("GPY_AGENT_SOCKET_PATH", long.as_str())])
        .expect("run gpy doctor");
    assert_eq!(doctor.exit_code, 1_i32, "{doctor:?}");
    assert!(
        doctor.stdout.contains("Cannot resolve the agent socket"),
        "{doctor:?}"
    );
}

#[test]
fn doctor_prints_versions_without_a_v_prefix() {
    let sandbox = AgentSandbox::new();

    let doctor = sandbox.gpy(&["doctor"]);
    let line = doctor
        .stdout
        .lines()
        .find(|line| line.contains("gpy-core"))
        .unwrap_or_else(|| panic!("no gpy-core line: {doctor:?}"));
    assert!(
        line.contains(&format!("gpy-core {} [builtin]", env!("CARGO_PKG_VERSION"))),
        "{line}"
    );
}

#[test]
fn doctor_does_not_fail_on_an_inactive_broken_theme_override() {
    let sandbox = AgentSandbox::new();
    std::fs::write(
        sandbox.env.themes_dir().join("starship.toml"),
        "[ui]\nseparator = \" \"\n\n[segments.username]\nformat = \"{value}\"\nshow_always = true\n",
    )
    .unwrap();

    let doctor = sandbox.gpy(&["doctor"]);
    assert!(
        doctor
            .stdout
            .lines()
            .any(|line| line.starts_with("   warn: starship") && line.contains("fails to load")),
        "{doctor:?}"
    );
    assert_eq!(doctor.exit_code, 0_i32, "{doctor:?}");
    assert!(doctor.stdout.contains(NO_FAILURE), "{doctor:?}");
}
