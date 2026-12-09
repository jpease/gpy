//! End-to-end CLI tests for `gpy-agent` and `gpy`.

#![allow(clippy::expect_used)]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[path = "common/cli_harness.rs"]
mod cli_harness;
use cli_harness::CliTestEnv;
#[path = "common/git.rs"]
mod git_helpers;

type DelimiterResult = Result<(String, String), Box<dyn std::error::Error>>;

fn load_theme_delimiters() -> DelimiterResult {
    let theme_content = fs::read_to_string("../config/themes/default.toml")?;
    let theme: toml::Value = toml::from_str(&theme_content)?;

    let segment_close = theme
        .get("ui")
        .and_then(|ui| ui.get("segment_close"))
        .and_then(|sc| sc.get("icon"))
        .and_then(|d| d.as_str())
        .unwrap_or("]")
        .to_owned();

    let prompt_close = theme
        .get("ui")
        .and_then(|ui| ui.get("prompt_close"))
        .and_then(|pc| pc.get("icon"))
        .and_then(|d| d.as_str())
        .unwrap_or(")")
        .to_owned();

    Ok((segment_close, prompt_close))
}

fn strip_ansi_codes(output: &str) -> String {
    let re = regex::Regex::new(r"\x1b\[[0-9;]*m").unwrap();
    re.replace_all(output, "").to_string()
}

fn assert_delimiter_absent(output: &str, delimiter: &str, segment_name: &str, context: &str) {
    assert!(
        !output.contains(delimiter),
        "{context}, {segment_name} segment should NOT use delimiter '{delimiter}'. Got: {output}"
    );
}

fn assert_delimiter_present(output: &str, delimiter: &str, segment_name: &str, context: &str) {
    assert!(
        output.contains(delimiter),
        "{context}, {segment_name} segment should use delimiter '{delimiter}'. Got: {output}"
    );
}

/// Template-rendered `git`/`language` segments close with `$sep_close`:
/// `prompt_close` when `is_last`, else `segment_close` (matching the Fish-side
/// non-last cap). The other glyph must be absent.
fn assert_delimiter_usage(output: &str, is_last: bool, segment_name: &str) {
    let (segment_close, prompt_close) =
        load_theme_delimiters().expect("Failed to load theme delimiters");

    let stripped = strip_ansi_codes(output);

    if is_last {
        if !segment_close.is_empty() {
            assert_delimiter_absent(&stripped, &segment_close, segment_name, "template render");
        }
        if !prompt_close.is_empty() {
            assert_delimiter_present(
                &stripped,
                &prompt_close,
                segment_name,
                "template render (is-last)",
            );
        }
    } else {
        if !segment_close.is_empty() {
            assert_delimiter_present(
                &stripped,
                &segment_close,
                segment_name,
                "template render (not-last)",
            );
        }
        if !prompt_close.is_empty() {
            assert_delimiter_absent(
                &stripped,
                &prompt_close,
                segment_name,
                "template render (not-last)",
            );
        }
    }
}

fn run_gpy_agent(args: &[&str]) -> (i32, String, String) {
    match CliTestEnv::new().and_then(|env| env.run_gpy_agent(args)) {
        Ok(output) => (output.exit_code, output.stdout, output.stderr),
        Err(e) => (-1_i32, String::new(), format!("spawn error: {e}")),
    }
}

fn run_gpy_agent_with_config(config_toml: &str, args: &[&str]) -> (i32, String, String) {
    let env = match CliTestEnv::with_config(config_toml) {
        Ok(env) => env,
        Err(e) => return (-1, String::new(), format!("test env error: {e}")),
    };
    match env.run_gpy_agent(args) {
        Ok(output) => (output.exit_code, output.stdout, output.stderr),
        Err(e) => (-1_i32, String::new(), format!("spawn error: {e}")),
    }
}

fn create_test_git_repo() -> Result<TempDir, Box<dyn std::error::Error>> {
    let temp_dir = TempDir::new()?;
    git_helpers::git_init(temp_dir.path());

    Ok(temp_dir)
}

fn create_test_rust_project() -> Result<TempDir, Box<dyn std::error::Error>> {
    let temp_dir = TempDir::new()?;
    let temp_path = temp_dir.path();

    let cargo_toml = r#"[package]
name = "test-project"
version = "0.1.0"
edition = "2021"
"#;
    fs::write(temp_path.join("Cargo.toml"), cargo_toml)?;

    fs::create_dir_all(temp_path.join("src"))?;
    fs::write(temp_path.join("src").join("main.rs"), "fn main() {}")?;

    Ok(temp_dir)
}

/// Run `gpy-agent <args>` with `dir` as its working directory, so a relative
/// `--cwd .` resolves against it.
fn run_gpy_agent_in(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let env = CliTestEnv::new().expect("failed to create CLI test env");
    let output = env
        .gpy_agent_command()
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn gpy-agent");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Words of the `gpy <words>` command at the start of `text`: the leading run
/// of `[a-z][a-z0-9-]*` tokens after `gpy `. Empty for `gpy <TAB>`,
/// `gpy <command> --help` and `gpy-agent ...` (no space after `gpy`).
fn leading_command_words(text: &str) -> Vec<&str> {
    let Some(rest) = text.strip_prefix("gpy ") else {
        return Vec::new();
    };
    rest.split_whitespace()
        .take_while(|word| {
            word.starts_with(|c: char| c.is_ascii_lowercase())
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        .collect()
}

/// Unique, sorted `gpy <words>` command paths documented in `cli-reference.md`.
///
/// Extraction rule: every inline code span, and every line of a fenced block
/// (leading whitespace trimmed), that starts with `gpy ` (with the space, so
/// `gpy-agent` is excluded) yields its leading run of `[a-z][a-z0-9-]*` words.
/// An empty run (`gpy <TAB>`, `gpy <command> --help`) is skipped.
fn documented_command_paths(doc: &str) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::new();
    let mut in_fence = false;
    for line in doc.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let candidates: Vec<&str> = if in_fence {
            vec![line.trim_start()]
        } else {
            line.split('`').skip(1).step_by(2).collect()
        };
        for candidate in candidates {
            let words = leading_command_words(candidate);
            if !words.is_empty() {
                paths.insert(words.join(" "));
            }
        }
    }
    paths.into_iter().collect()
}

/// Every `gpy <words>` command that `docs/user/cli-reference.md` mentions must
/// exist: `gpy <words> --help` must not print clap's `unrecognized subcommand`
/// marker. Argument tails (`config show nosuch`) never produce that marker,
/// so documented invalid examples and placeholders do not trip the guard. See
/// [`documented_command_paths`] for the extraction rule. The reverse direction
/// (CLI commands missing from the docs) and `gpy-agent` are out of scope.
#[test]
fn documented_cli_commands_exist() {
    const MARKER: &str = "unrecognized subcommand";
    let env = CliTestEnv::new().expect("failed to create CLI test env");

    let canary = env
        .run_gpy(&["definitely-not-a-command", "--help"])
        .expect("spawn gpy");
    assert!(
        canary.stderr.contains(MARKER),
        "clap no longer prints `{MARKER}` for an unknown subcommand; update the guard: {canary:?}"
    );

    let paths = documented_command_paths(include_str!("../../docs/user/cli-reference.md"));
    assert!(
        !paths.is_empty(),
        "no commands extracted from cli-reference.md"
    );
    for anchor in ["config show", "plugin list", "theme use"] {
        assert!(
            paths.iter().any(|path| path == anchor),
            "extraction lost the anchor `{anchor}`; got {paths:?}"
        );
    }

    let missing: Vec<&str> = paths
        .iter()
        .filter(|path| {
            let mut args: Vec<&str> = path.split(' ').collect();
            args.push("--help");
            env.run_gpy(&args)
                .expect("spawn gpy")
                .stderr
                .contains(MARKER)
        })
        .map(String::as_str)
        .collect();
    assert!(
        missing.is_empty(),
        "cli-reference.md documents commands the CLI does not have: {missing:?}"
    );
}

#[path = "cli_integration_tests/commands.rs"]
mod commands;
#[path = "cli_integration_tests/git.rs"]
mod git;
#[path = "cli_integration_tests/language.rs"]
mod language;
#[path = "cli_integration_tests/plugins.rs"]
mod plugins;
#[path = "cli_integration_tests/rendering.rs"]
mod rendering;
