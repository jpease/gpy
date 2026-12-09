use super::*;

#[test]
fn test_cli_version_command() {
    let (exit_code, stdout, _stderr) = run_gpy_agent(&["--version"]);

    assert_eq!(exit_code, 0_i32);
    assert!(stdout.contains("gpy-agent"));
}

fn assert_config_get(key: &str, expected: &str) {
    let (exit_code, stdout, stderr) =
        match CliTestEnv::new().and_then(|env| env.run_gpy(&["config", "get", key])) {
            Ok(output) => (output.exit_code, output.stdout, output.stderr),
            Err(e) => (-1_i32, String::new(), format!("spawn error: {e}")),
        };
    assert_eq!(exit_code, 0_i32, "config get {key} failed: {stderr}");
    assert_eq!(stdout.trim(), expected);
}

#[test]
fn test_cli_config_get_outputs_expected_values() {
    assert_config_get("agent.supervisor.enabled", "true");
    assert_config_get("agent.supervisor.check_interval_seconds", "30");
    assert_config_get(
        "ui.enabled_segments",
        "clock duration language directory git",
    );
}

#[test]
fn test_cli_config_reload_succeeds_without_agent() {
    let (exit_code, _stdout, stderr) = run_gpy_agent(&["config", "reload"]);
    assert_eq!(
        exit_code, 0_i32,
        "config reload should exit successfully: {stderr}"
    );
}

// The background agent exists only on Unix.
#[cfg(unix)]
#[test]
fn test_cli_start_respects_agent_enabled_false() {
    const DISABLED_CONFIG: &str = r#"
[agent]
enabled = false
timeout_seconds = 5
live_updates = true

[agent.supervisor]
enabled = true
check_interval_seconds = 30
max_restart_attempts = 5

[git]
show_upstream = true
timeout_seconds = 10
skip_paths = []

[language]
show_versions = true
cache_ttl_hours = 24
enabled_languages = []
display = "icon"

[ui]
show_icons = true
theme = "default"
directory.max_length = 80
enabled_segments = ["clock", "duration", "directory", "git"]
"#;

    let (exit_code, stdout, stderr) = run_gpy_agent_with_config(DISABLED_CONFIG, &["start"]);
    assert_eq!(
        exit_code, 6_i32,
        "start must exit 6 when disabled: {stderr}"
    );
    assert!(
        stderr.contains("Agent disabled in config"),
        "expected disabled notice in stderr, got '{stderr}'"
    );
    assert!(
        stdout.trim().is_empty(),
        "expected no stdout output when agent is disabled, got '{stdout}'"
    );
}

/// `start` refuses on native Windows before consulting `agent.enabled`.
#[cfg(windows)]
#[test]
fn test_cli_start_is_unsupported_on_native_windows() {
    let (exit_code, stdout, stderr) = run_gpy_agent_with_config("", &["start"]);
    assert_eq!(exit_code, 1_i32, "start must fail on Windows: {stderr}");
    assert!(
        stderr.contains("not yet implemented for native Windows"),
        "expected the unsupported-platform notice in stderr, got '{stderr}'"
    );
    assert!(
        stdout.trim().is_empty(),
        "expected no stdout output, got '{stdout}'"
    );
}

#[test]
fn test_cli_oneshot_git_succeeds_when_agent_disabled() {
    const DISABLED_CONFIG: &str = r#"
[agent]
enabled = false
timeout_seconds = 5
live_updates = true

[agent.supervisor]
enabled = true
check_interval_seconds = 30
max_restart_attempts = 5

[git]
show_upstream = true
timeout_seconds = 10
skip_paths = []

[language]
show_versions = true
cache_ttl_hours = 24
enabled_languages = []
display = "icon"

[ui]
show_icons = true
theme = "default"
directory.max_length = 80
enabled_segments = ["clock", "duration", "directory", "git"]
"#;

    let (exit_code, stdout, stderr) =
        run_gpy_agent_with_config(DISABLED_CONFIG, &["oneshot", "git", "--cwd", "."]);
    assert_eq!(exit_code, 0_i32, "oneshot git failed: {stderr}");

    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert!(
        json.get("branch").is_some(),
        "expected branch information in response, got {json}"
    );
}

#[test]
fn test_cli_invalid_command() {
    let (exit_code, _stdout, stderr) = run_gpy_agent(&["invalid-command"]);

    assert_ne!(exit_code, 0_i32);
    assert!(
        stderr.contains("error:"),
        "clap usage error expected: {stderr}"
    );
}

#[test]
fn test_cli_oneshot_missing_operation() {
    let (exit_code, _stdout, stderr) = run_gpy_agent(&["oneshot"]);

    assert_ne!(exit_code, 0_i32);
    // Windows prints `gpy-agent.exe`.
    assert!(
        stderr.contains("Usage: gpy-agent") && stderr.contains("oneshot <COMMAND>"),
        "{stderr}"
    );
}

#[test]
fn test_cli_oneshot_invalid_operation() {
    let (exit_code, _stdout, stderr) = run_gpy_agent(&["oneshot", "invalid-op"]);

    assert_ne!(exit_code, 0_i32);
    assert!(
        stderr.contains("error:"),
        "clap usage error expected: {stderr}"
    );
}

/// A negative exit code is a value, not a flag, and counts as failure.
#[test]
fn test_cli_oneshot_character_accepts_negative_exit_code() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "character",
        "--exit-code",
        "-1",
        "--format",
        "json",
    ]);

    assert_eq!(exit_code, 0_i32, "oneshot character failed: {stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert_eq!(json.get("success"), Some(&serde_json::json!(false)));
}

#[test]
fn test_cli_status_command() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&["status"]);

    // The shared env may or may not have an agent up; exit code must agree.
    assert!(!stdout.is_empty(), "status prints a report: {stderr}");
    assert!(stdout.contains("state: "), "{stdout}");
    let responding = stdout.contains("state: running");
    assert_eq!(
        exit_code,
        if responding { 0_i32 } else { 3_i32 },
        "exit code must reflect liveness. stdout: {stdout} stderr: {stderr}"
    );
}

#[test]
fn test_cli_concurrent_oneshot_commands() {
    use std::thread;

    let handles: Vec<_> = (0_i32..5_i32)
        .map(|_| {
            thread::spawn(|| {
                let temp_repo = create_test_git_repo().expect("Failed to create test git repo");
                let temp_path = temp_repo.path();

                let output = Command::new(env!("CARGO_BIN_EXE_gpy-agent"))
                    .args([
                        "oneshot",
                        "git",
                        "--cwd",
                        temp_path.to_string_lossy().as_ref(),
                    ])
                    .output()
                    .expect("Failed to run command");

                std::mem::drop(temp_repo);
                output
            })
        })
        .collect();

    for handle in handles {
        let output = handle.join().unwrap();
        assert!(output.status.success());
        let json: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("stdout should be JSON");
        assert!(json.get("branch").is_some(), "no branch in {json}");
    }
}

#[test]
fn test_invalid_subcommand() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&["invalid-command"]);

    assert_ne!(exit_code, 0_i32, "Invalid subcommand should fail");

    let output = format!("{stdout}{stderr}");
    assert!(
        output.to_lowercase().contains("error")
            || output.to_lowercase().contains("usage")
            || output.to_lowercase().contains("invalid")
            || output.to_lowercase().contains("unrecognized"),
        "Should provide error message for invalid subcommand. Got: {output}"
    );
}

#[test]
fn test_oneshot_missing_operation() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&["oneshot"]);

    assert_ne!(exit_code, 0_i32, "oneshot without operation should fail");

    let output = format!("{stdout}{stderr}");
    assert!(
        !output.is_empty(),
        "Should provide error message. Got: {output}"
    );
}

#[test]
fn test_oneshot_invalid_operation() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&["oneshot", "invalid-op"]);

    assert_ne!(
        exit_code, 0_i32,
        "oneshot with invalid operation should fail"
    );

    let output = format!("{stdout}{stderr}");
    assert!(
        !output.is_empty(),
        "Should provide error message for invalid operation. Got: {output}"
    );
}

#[test]
fn test_version_flag() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&["--version"]);

    assert_eq!(exit_code, 0_i32, "Version flag should succeed");

    let output = format!("{stdout}{stderr}");
    assert!(
        !output.is_empty(),
        "Version output should not be empty. Got: {output}"
    );
}

#[test]
fn test_empty_arguments() {
    let (exit_code, stdout, stderr) = run_gpy_agent(&[]);

    assert_ne!(exit_code, 0_i32, "No arguments should fail or show help");

    let output = format!("{stdout}{stderr}");
    assert!(!output.is_empty(), "Should provide some output");
}
