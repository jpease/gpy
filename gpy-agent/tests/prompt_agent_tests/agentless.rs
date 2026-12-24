//! The language segment with no agent to ask (#243): disabled by config or
//! environment, or unreachable. A cold or stale cache is answered by
//! detection in the prompt's own process; a fresh entry is drawn as it is,
//! and an agent that is merely late is never replaced by a scan.

use crate::common::git::TestRepo;
use crate::common::wait::wait_until;
use crate::harness::{Answer, BOUNDED, LANDING, ScriptedAgent, Shell, backdate, write_entry};
use nix::sys::signal::kill;
use nix::unistd::Pid;
use serial_test::serial;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

const STALE: &str = "STALE-LANG-SENTINEL";

/// A stale TTL: an entry a minute old is stale.
const STALE_TTL: (&str, &str) = ("GPY_LANGUAGE_CACHE_TTL_SECONDS", "5");
pub const OFF: (&str, &str) = ("GPY_AGENT_ENABLED", "0");

/// A shell drawing `segments` with languages as plain names, versions shown
/// or not, the supervisor off and no agent running.
pub fn shell(segments: &str, show_versions: bool) -> Shell {
    let shell = Shell::new(segments);
    configure(&shell, segments, show_versions);
    shell
}

fn configure(shell: &Shell, segments: &str, show_versions: bool) {
    shell
        .sandbox
        .env
        .write_config(&format!(
            "[agent]\nenabled = true\n\n[agent.supervisor]\nenabled = false\n\n\
             [language]\nshow_versions = {show_versions}\ndisplay = \"text\"\n\n\
             [ui]\ntheme = \"default\"\nshow_icons = false\nenabled_segments = [{segments}]\n"
        ))
        .expect("write config");
}

/// `<home>/<name>`, holding an empty file per name in `files`.
pub fn project(shell: &Shell, name: &str, files: &[&str]) -> PathBuf {
    let dir = shell.root().join(name);
    std::fs::create_dir_all(&dir).expect("mkdir");
    for file in files {
        std::fs::write(dir.join(file), "").expect("write file");
    }
    std::fs::canonicalize(dir).expect("canonical directory")
}

/// What an earlier agent left for `dir`, a minute old: an entry holding
/// [`STALE`] for a segment at `variant`, the position-free entry and the
/// presence marker.
fn seed_stale(shell: &Shell, dir: &Path, variant: &str) {
    for path in [
        shell.cache_file(dir, variant, None),
        shell.cache_file(dir, "lang", None),
        shell.lang_marker(dir),
    ] {
        write_entry(&path, STALE);
        backdate(&path);
    }
}

/// Nothing cached, and agent mode off by environment or by config: the
/// project's language is drawn at once.
#[test]
#[serial]
fn cold_language_with_the_agent_disabled_is_detected_in_process() {
    let shell = shell(r#""language""#, false);
    let rust = project(&shell, "rusty", &["Cargo.toml"]);

    let by_env = shell.prompt(&rust, &[OFF]);
    assert!(by_env.stdout.contains("rust"), "env: {}", by_env.stdout);

    shell
        .sandbox
        .env
        .write_config(
            "[agent]\nenabled = false\n\n[language]\nshow_versions = false\ndisplay = \"text\"\n\n\
             [ui]\ntheme = \"default\"\nshow_icons = false\nenabled_segments = [\"language\"]\n",
        )
        .expect("write config");
    let by_config = shell.prompt(&rust, &[]);
    assert!(
        by_config.stdout.contains("rust"),
        "config: {}",
        by_config.stdout
    );
}

/// Agent mode on, but nothing to reach: no socket, or one nobody listens
/// on. The supervisor is off, so nothing starts an agent either.
#[test]
#[serial]
fn cold_language_with_no_reachable_agent_is_detected_in_process() {
    let shell = shell(r#""language""#, false);
    let rust = project(&shell, "rusty", &["Cargo.toml"]);

    let no_socket = shell.prompt(&rust, &[]);
    assert!(
        no_socket.stdout.contains("rust"),
        "no socket: {}",
        no_socket.stdout
    );

    drop(std::os::unix::net::UnixListener::bind(shell.socket()).expect("bind"));
    let dead = shell.prompt(&rust, &[]);
    let _ = std::fs::remove_file(shell.socket());
    assert!(dead.stdout.contains("rust"), "dead socket: {}", dead.stdout);
    assert!(dead.elapsed < BOUNDED, "the prompt took {:?}", dead.elapsed);
}

/// A stale entry from an earlier run names a language the project no longer
/// has: the current one replaces it.
#[test]
#[serial]
fn stale_language_without_an_agent_is_replaced_by_the_current_one() {
    let shell = shell(r#""language""#, false);
    let gone = project(&shell, "moved", &["go.mod"]);
    seed_stale(&shell, &gone, "lang_first_last");

    let run = shell.prompt(&gone, &[OFF, STALE_TTL]);

    assert!(!run.stdout.contains(STALE), "stale drawn: {}", run.stdout);
    assert!(run.stdout.contains("go"), "current missing: {}", run.stdout);
}

/// A stale entry in a project that now has no language: the segment goes,
/// and what is left is drawn as if `language` were not listed.
#[test]
#[serial]
fn stale_language_without_an_agent_clears_when_the_project_has_none() {
    let shell = shell(r#""directory""#, false);
    let plain = project(&shell, "plain", &["notes.txt"]);
    let without = shell.prompt(&plain, &[OFF, STALE_TTL]).stdout;

    configure(&shell, r#""directory", "language""#, false);
    seed_stale(&shell, &plain, "lang_last");
    let cleared = shell.prompt(&plain, &[OFF, STALE_TTL]).stdout;

    assert_eq!(cleared, without);
}

/// A fresh entry is the answer, agent or not: nothing is detected again.
#[test]
#[serial]
fn fresh_language_without_an_agent_is_served_from_the_cache() {
    let shell = shell(r#""language""#, false);
    let dir = project(&shell, "cached", &["go.mod"]);
    for path in [
        shell.cache_file(&dir, "lang_first_last", None),
        shell.cache_file(&dir, "lang", None),
        shell.lang_marker(&dir),
    ] {
        write_entry(&path, "LANG-CACHED-TEXT");
    }

    let run = shell.prompt(&dir, &[OFF]);

    assert!(run.stdout.contains("LANG-CACHED-TEXT"), "{}", run.stdout);
}

/// One render draws git and the language in process: neither fallback
/// uses up the other's.
#[test]
#[serial]
fn git_and_language_are_both_drawn_without_an_agent() {
    let shell = shell(r#""git", "language""#, false);
    let repo = TestRepo::new().with_initial_commit();
    std::fs::write(repo.path().join("Cargo.toml"), "").expect("Cargo.toml");

    let run = shell.prompt(repo.path(), &[OFF]);

    assert!(run.stdout.contains("main"), "no git: {}", run.stdout);
    assert!(run.stdout.contains("rust"), "no language: {}", run.stdout);
}

/// An agent that is connected but silent has the request: the prompt asks,
/// draws no language, and does not scan in its place.
#[test]
#[serial]
fn cold_language_with_a_late_agent_is_omitted_not_detected() {
    let shell = shell(r#""language""#, false);
    let rust = project(&shell, "rusty", &["Cargo.toml"]);
    let agent = ScriptedAgent::spawn(shell.socket(), |_| Answer::Hold);

    let run = shell.prompt(&rust, &[]);

    assert!(!run.stdout.contains("rust"), "scanned: {}", run.stdout);
    assert!(run.elapsed < BOUNDED, "the prompt took {:?}", run.elapsed);
    agent.wait_for_op("lang");
}

/// Long enough for a stub to start on a busy machine.
const BUDGET: (&str, &str) = ("GPY_IPC_COLD_TIMEOUT_MS", "1000");

/// Write an executable `name` running `body` in `<home>/stubs`; the `PATH`
/// that finds it first.
pub fn stub(shell: &Shell, name: &str, body: &str) -> String {
    let dir = shell.root().join("stubs");
    std::fs::create_dir_all(&dir).expect("mkdir stubs");
    let tool = dir.join(name);
    std::fs::write(&tool, format!("#!/bin/sh\n{body}\n")).expect("write stub");
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod stub");
    format!("{}:/usr/bin:/bin", dir.display())
}

/// The lines a stub wrote to `log`.
pub fn lines(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log).map_or_else(
        |_| Vec::new(),
        |text| text.lines().map(str::to_owned).collect(),
    )
}

/// A version tool that hangs is gone when the prompt is, with the processes
/// it started, also when it ignores `SIGTERM`: nothing else would ever end
/// it. A language whose tool answered keeps its pill.
#[test]
#[serial]
fn a_hung_version_probe_does_not_outlive_the_prompt() {
    for ignore_term in ["", "trap '' TERM; "] {
        let shell = shell(r#""language""#, true);
        let app = project(&shell, "app", &["package.json", "go.mod"]);
        let pids = shell.root().join("pids");
        stub(&shell, "go", "echo go version go1.99.0 test/arch");
        let path = stub(
            &shell,
            "node",
            &format!(
                "{ignore_term}sleep 60 & echo $! >>'{log}'; echo $$ >>'{log}'; wait; sleep 60",
                log = pids.display()
            ),
        );

        let run = shell.prompt(&app, &[OFF, BUDGET, ("PATH", &path)]);

        let started = lines(&pids);
        assert_eq!(started.len(), 2, "the stub ran and forked: {started:?}");
        let gone = wait_until(LANDING, Duration::from_millis(20), || {
            started
                .iter()
                .all(|pid| kill(Pid::from_raw(pid.parse().expect("a PID")), None).is_err())
        });
        assert!(gone, "{ignore_term:?}: a probe is still running");
        assert!(run.stdout.contains("1.99.0"), "no go: {}", run.stdout);
        assert!(run.elapsed < BOUNDED, "the prompt took {:?}", run.elapsed);
    }
}

/// A probe that overran is not started again by the shell's next prompts,
/// until the record is a minute old or lies in the future.
#[test]
#[serial]
fn a_probe_that_overran_is_left_out_of_the_next_prompts() {
    let shell = shell(r#""language""#, true);
    let app = project(&shell, "app", &["package.json"]);
    let log = shell.root().join("probes");
    let path = stub(
        &shell,
        "node",
        &format!("echo run >>'{}'; exec sleep 60", log.display()),
    );
    let prompt = || {
        shell.prompt(&app, &[OFF, BUDGET, ("PATH", &path)]);
        lines(&log).len()
    };
    let shift_record = |seconds: i64| {
        let file = shell.session_file();
        let text = std::fs::read_to_string(&file).expect("read session");
        let mut state: serde_json::Value = serde_json::from_str(&text).expect("session JSON");
        let at = state
            .pointer_mut("/slow_probes/0/at")
            .expect("a recorded overrun");
        *at = (at.as_i64().expect("a time") + seconds).into();
        std::fs::write(&file, state.to_string()).expect("write session");
    };

    assert_eq!(prompt(), 1, "the first prompt probes");
    assert_eq!(prompt(), 1, "the next one does not");
    shift_record(-60);
    assert_eq!(prompt(), 2, "a minute later it does again");
    shift_record(3600);
    assert_eq!(prompt(), 3, "a record from the future does not hold");
}

/// The fallback honours the virtualenv the shell has active, as the agent
/// does: its `pyvenv.cfg` names the version, and no interpreter runs.
#[test]
#[serial]
fn agentless_language_draws_the_active_virtualenv_version() {
    let shell = shell(r#""language""#, true);
    let python = project(&shell, "py", &["pyproject.toml"]);
    let venv = project(&shell, "active-venv", &[]);
    std::fs::write(venv.join("pyvenv.cfg"), "home = /x\nversion = 3.9.9\n").expect("pyvenv.cfg");
    let active = venv.to_string_lossy();

    let run = shell.prompt(&python, &[OFF, ("VIRTUAL_ENV", &active)]);

    assert!(run.stdout.contains("3.9.9"), "{}", run.stdout);
    assert!(run.elapsed < BOUNDED, "the prompt took {:?}", run.elapsed);
}
