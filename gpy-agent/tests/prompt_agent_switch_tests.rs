//! `agent.enabled = false` keeps `gpy prompt` away from the agent also when
//! another value in the file fails validation and the prompt falls back to
//! the default config, where the agent is on.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test setup fails loudly")]

mod common;

use common::cli_harness::CliTestEnv;
use std::path::{Path, PathBuf};

/// Every `*.session` file below `dir`.
fn session_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(session_files(&path));
        } else if path.extension().is_some_and(|ext| ext == "session") {
            found.push(path);
        }
    }
    found
}

/// The supervisor is what shows agent mode from outside: with it due at once
/// and no agent listening, a prompt in agent mode counts a restart in the
/// shell's session file, and one with the agent off leaves the count alone.
#[test]
fn the_kill_switch_holds_in_a_config_that_fails_validation() {
    let env =
        CliTestEnv::with_config("[agent]\nenabled = false\n[ui]\ntheme = 42\n").expect("sandbox");
    let output = env
        .gpy_command()
        .args(["prompt", "bash", "--status", "0", "--pid"])
        .arg(std::process::id().to_string())
        .current_dir(env.root())
        .env("PWD", env.root())
        .env("GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS", "0")
        .env_remove("GPY_AGENT_ENABLED")
        .env_remove("GPY_AGENT_SUPERVISOR_ENABLED")
        .env_remove("GPY_PROFILE")
        .output()
        .expect("run gpy prompt");
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Config loading"),
        "the config was expected to fail validation: {stderr:?}"
    );

    let sessions = session_files(env.xdg_runtime_dir());
    let [session] = sessions.as_slice() else {
        panic!("expected one session file, found {sessions:?}");
    };
    let state = std::fs::read_to_string(session).expect("read the session file");
    assert!(
        state.contains(r#""restarts":0"#),
        "the prompt supervised an agent that is switched off: {state}"
    );
}
