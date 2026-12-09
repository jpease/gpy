//! A configured theme that fails to load falls back to `default`, and
//! `gpy prompt` says so on stderr once per invocation: inside a repository
//! and outside one alike, while the prompt itself still renders on stdout.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test setup fails loudly")]

mod common;

use common::cli_harness::CliTestEnv;
use common::git::init_with_commit;
use std::fs;
use std::path::Path;

const WARNING_PREFIX: &str = "Warning: [Theme 'no-such-theme' loading] failed (";
const WARNING_SUFFIX: &str = "), using default";

/// A sandbox whose configured theme is `theme`, with the git segment on.
fn sandbox(theme: &str) -> CliTestEnv {
    CliTestEnv::with_config(&format!(
        "[ui]\ntheme = \"{theme}\"\nenabled_segments = [\"directory\", \"git\"]\n"
    ))
    .expect("sandbox")
}

/// `gpy prompt bash` in `dir` with the agent off: (stdout, stderr).
fn prompt(env: &CliTestEnv, dir: &Path) -> (String, String) {
    let output = env
        .gpy_command()
        .args(["prompt", "bash", "--status", "0", "--pid"])
        .arg(std::process::id().to_string())
        .current_dir(dir)
        .env("PWD", dir)
        .env("GPY_AGENT_ENABLED", "0")
        .env_remove("GPY_PROFILE")
        .output()
        .expect("run gpy prompt");
    assert!(output.status.success(), "{output:?}");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn plain_dir(env: &CliTestEnv) -> std::path::PathBuf {
    let dir = env.root().join("plain");
    fs::create_dir_all(&dir).expect("plain dir");
    fs::canonicalize(&dir).expect("canonical plain dir")
}

fn repo(env: &CliTestEnv) -> std::path::PathBuf {
    let dir = env.root().join("repo");
    init_with_commit(&dir);
    fs::canonicalize(&dir).expect("canonical repo")
}

fn assert_warned_once(stderr: &str) {
    assert_eq!(
        stderr.matches("Theme 'no-such-theme'").count(),
        1,
        "{stderr:?}"
    );
    let line = stderr.trim_end();
    assert!(
        line.starts_with(WARNING_PREFIX) && line.ends_with(WARNING_SUFFIX),
        "{stderr:?}"
    );
}

#[test]
fn broken_theme_outside_a_repository_warns_once_and_renders_default() {
    let env = sandbox("no-such-theme");
    let (stdout, stderr) = prompt(&env, &plain_dir(&env));
    assert_warned_once(&stderr);
    assert_ne!(stdout.trim(), "", "the prompt still renders");
    assert!(!stdout.contains("Warning"), "{stdout:?}");

    let working = sandbox("default");
    let (expected, _) = prompt(&working, &plain_dir(&working));
    // Same fallback render as the working default theme (paths differ per
    // sandbox, so compare the symbol line only).
    assert_eq!(stdout.lines().last(), expected.lines().last());
}

#[test]
fn broken_theme_inside_a_repository_warns_exactly_once() {
    let env = sandbox("no-such-theme");
    let (stdout, stderr) = prompt(&env, &repo(&env));
    assert_warned_once(&stderr);
    assert_ne!(stdout.trim(), "");
}

#[test]
fn working_theme_warns_nowhere() {
    let env = sandbox("default");
    assert_eq!(prompt(&env, &plain_dir(&env)).1, "");
    assert_eq!(prompt(&env, &repo(&env)).1, "");
}
