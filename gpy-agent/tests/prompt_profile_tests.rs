//! What `GPY_PROFILE=1` makes `gpy prompt` write to `profile.log`: the plugin
//! discovery and theme resolve/parse sums on the phase line, and for each git
//! subprocess the program that ran and git's own time. Without it a prompt
//! leaves neither a profile log nor a git trace file behind.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test setup fails loudly")]

mod common;

use common::cli_harness::CliTestEnv;
use common::git::init_with_commit;
use std::fs;
use std::path::{Path, PathBuf};

/// Run `gpy prompt bash` in `dir` with the agent off, profiling on or off.
fn prompt(env: &CliTestEnv, dir: &Path, profile: bool) {
    let mut command = env.gpy_command();
    command
        .args(["prompt", "bash", "--status", "0", "--pid"])
        .arg(std::process::id().to_string())
        .current_dir(dir)
        .env("PWD", dir)
        .env("GPY_AGENT_ENABLED", "0")
        .env_remove("GPY_PROFILE");
    if profile {
        command.env("GPY_PROFILE", "1");
    }
    let output = command.output().expect("run gpy prompt");
    assert!(output.status.success(), "{output:?}");
}

fn cache_root(env: &CliTestEnv) -> PathBuf {
    env.xdg_cache_home().join("gpy")
}

fn profile_log(env: &CliTestEnv) -> String {
    fs::read_to_string(cache_root(env).join("profile.log")).expect("profile.log written")
}

/// The value of `key` on `line`.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split(' ')
        .find_map(|part| part.strip_prefix(key)?.strip_prefix('='))
}

/// The numeric value of `key` on `line`; panics when there is none.
fn number(line: &str, key: &str) -> u64 {
    field(line, key)
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("no numeric {key} in {line}"))
}

/// Git trace files the profiler left in the cache root.
fn trace_files(env: &CliTestEnv) -> Vec<PathBuf> {
    fs::read_dir(cache_root(env)).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("git-trace2-"))
                })
                .collect()
        },
    )
}

/// A repository with one commit under `env`'s root, by its canonical path.
fn repo_in(env: &CliTestEnv) -> PathBuf {
    let dir = env.root().join("repo");
    init_with_commit(&dir);
    fs::canonicalize(&dir).expect("canonical repo")
}

/// A theme only a plugin provides is found through plugin discovery inside
/// the theme load, the case that once hid in `theme_load_us`.
#[test]
fn phase_line_counts_plugin_discovery_and_splits_the_theme_load() {
    let env = CliTestEnv::with_config("[ui]\ntheme = \"community\"\n").expect("test env");
    let plugin = env.plugins_dir().join("acme");
    fs::create_dir_all(plugin.join("themes")).expect("plugin themes dir");
    fs::create_dir_all(plugin.join("segments")).expect("plugin segments dir");
    fs::write(
        plugin.join("segments/acme_seg.toml"),
        "command = \"run.sh\"\n",
    )
    .expect("segment manifest");
    fs::write(plugin.join("run.sh"), "echo hi\n").expect("segment script");
    fs::write(
        plugin.join("plugin.toml"),
        "id = \"acme\"\nname = \"Acme\"\nversion = \"0.1.0\"\napi_version = \"v1\"\n\
         entry_type = \"script\"\nprovided_segments = [\"acme_seg\"]\n",
    )
    .expect("plugin manifest");
    fs::write(
        plugin.join("themes/community.toml"),
        "[ui]\n[segments.directory]\nformat = \"PLUGIN_THEME:$path\"\n",
    )
    .expect("plugin theme");
    let dir = env.root().join("plain");
    fs::create_dir_all(&dir).expect("plain dir");

    prompt(&env, &dir, true);

    let log = profile_log(&env);
    let line = log
        .lines()
        .find(|line| line.contains(" shell=bash "))
        .expect("a phase line");
    assert!(number(line, "plugin_discovery_calls") >= 1, "{line}");
    number(line, "plugin_discovery_us");
    assert_eq!(number(line, "theme_resolve_calls"), 1, "{line}");
    assert_eq!(number(line, "theme_parse_calls"), 1, "{line}");
    let load = number(line, "theme_load_us");
    let parts = number(line, "theme_resolve_us").saturating_add(number(line, "theme_parse_us"));
    assert!(
        parts <= load,
        "resolve and parse lie within the load: {line}"
    );
}

#[test]
fn git_subprocess_line_names_the_program_and_splits_out_gits_own_time() {
    let env = CliTestEnv::new().expect("test env");
    let repo = repo_in(&env);

    prompt(&env, &repo, true);

    let log = profile_log(&env);
    let line = log
        .lines()
        .find(|line| line.contains(" timer=git_subprocess "))
        .expect("a git subprocess line");
    let elapsed = number(line, "elapsed_us");
    let main = number(line, "git_main_us");
    assert!(main > 0 && main <= elapsed, "{line}");
    assert_eq!(
        Some(number(line, "git_startup_us")),
        elapsed.checked_sub(main),
        "{line}"
    );
    let program = line
        .split_once(" git_program=")
        .map(|(_, program)| Path::new(program))
        .expect("git_program last");
    assert!(program.is_absolute(), "{line}");
    assert!(trace_files(&env).is_empty(), "{:?}", trace_files(&env));
}

#[test]
fn profiling_off_leaves_no_profile_log_and_no_git_trace() {
    let env = CliTestEnv::new().expect("test env");
    let repo = repo_in(&env);

    prompt(&env, &repo, false);

    assert!(!cache_root(&env).join("profile.log").exists());
    assert!(trace_files(&env).is_empty(), "{:?}", trace_files(&env));
}
