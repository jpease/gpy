//! Real-daemon checks that every Git entry point — direct requests and
//! background work (reconcile ticks, registration scans) — honors
//! `git.skip_paths` and the `git` entry of `ui.enabled_segments`, including skip roots that appear or
//! change while the agent runs, and reloads that newly exclude a repo.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]

mod common;

use common::child_guard::{AgentStopGuard, KillOnDrop};
use common::cli_harness::CliTestEnv;
use common::git;
use common::wait::wait_until;
use gpy_agent::ipc::{Response, wire};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Reconcile tick period for these daemons, in seconds.
const RECONCILE_INTERVAL_SECS: u64 = 1;
/// Absence window: long enough for several reconcile ticks to run. A fixed
/// wait, because the tests sleeping it prove reconcile never publishes.
const SEVERAL_TICKS: Duration = Duration::from_secs(3 * RECONCILE_INTERVAL_SECS);
const WAIT_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A daemonized agent on a private socket, stopped on drop.
struct Daemon {
    socket: PathBuf,
    _stop: AgentStopGuard,
}

impl Daemon {
    fn start(env: &CliTestEnv) -> Self {
        Self::start_with(
            env,
            &[(
                "GPY_RECONCILE_INTERVAL_SECS",
                &RECONCILE_INTERVAL_SECS.to_string(),
            )],
        )
    }

    /// A daemon whose only background Git work is the registration scan: no
    /// watcher and no reconcile tick within a test, so no scan straddles a reload.
    fn start_quiescent(env: &CliTestEnv) -> Self {
        Self::start_with(
            env,
            &[
                ("GPY_RECONCILE_INTERVAL_SECS", "3600"),
                ("GPY_DISABLE_WATCHER", "1"),
            ],
        )
    }

    fn start_with(env: &CliTestEnv, vars: &[(&str, &str)]) -> Self {
        let socket = env.root().join("s");
        // Armed before `start` so a half-started daemon is still stopped.
        let stop = AgentStopGuard::new(env.gpy_agent_command(), socket.clone());
        let started = env
            .gpy_agent_command()
            .envs(vars.iter().copied())
            .args(["start", "--socket"])
            .arg(&socket)
            .output()
            .expect("run gpy-agent start");
        assert!(
            started.status.success(),
            "agent failed to start: {}",
            String::from_utf8_lossy(&started.stderr)
        );
        let accepted = wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || {
            UnixStream::connect(&socket).is_ok()
        });
        assert!(
            accepted,
            "agent never accepted a connection on {}",
            socket.display()
        );
        Self {
            socket,
            _stop: stop,
        }
    }

    fn request(&self, request: &serde_json::Value) -> serde_json::Value {
        let mut stream = UnixStream::connect(&self.socket).expect("connect to agent");
        stream
            .set_read_timeout(Some(WAIT_TIMEOUT))
            .expect("set read timeout");
        writeln!(stream, "{request}").expect("send request");
        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .expect("read response");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad response {line:?}: {e}"))
    }

    /// Register a live disposable process as a client in `cwd`.
    fn register_client(&self, cwd: &Path) -> KillOnDrop {
        let client = KillOnDrop::new(
            Command::new("sleep")
                .arg("600")
                .stdin(Stdio::null())
                .spawn()
                .expect("spawn disposable client"),
        );
        let response = self.request(&serde_json::json!({
            "op": "register",
            "pid": client.id(),
            "cwd": cwd,
        }));
        assert!(
            response.get("error").is_none(),
            "registration failed: {response}"
        );
        client
    }

    /// Whether the agent reports Git disabled for `repo`, as opposed to a status reply.
    fn git_skipped(&self, repo: &Path) -> bool {
        let reply = self.request(&serde_json::json!({
            "op": "git",
            "cwd": repo,
            "format": "json",
        }));
        match reply.get("error").and_then(serde_json::Value::as_str) {
            Some(message) if message.contains("disabled") => true,
            None if reply.get("branch").is_some() => false,
            _ => panic!("unexpected git reply: {reply}"),
        }
    }

    /// `(watched_repos, git cache entries)` from the agent's status report.
    fn watched_and_cached(&self) -> (usize, usize) {
        let status = self.request(&serde_json::json!({ "op": "status" }));
        match wire::decode_control_reply(&status.to_string()) {
            Ok(Response::AgentStatus(report)) => (report.watched_repos, report.cache_entries),
            other => panic!("unexpected status response: {other:?}"),
        }
    }

    /// Apply the on-disk config with a `config_reload` request.
    fn reload_config(&self) {
        let reply = self.request(&serde_json::json!({ "op": "config_reload" }));
        assert_eq!(
            reply.get("status").and_then(serde_json::Value::as_str),
            Some("ok"),
            "config reload failed: {reply}"
        );
    }
}

/// A committed repo named `name` under the env root; returns its canonical path.
fn create_repo(env: &CliTestEnv, name: &str) -> PathBuf {
    let repo = env.root().join(name);
    std::fs::create_dir_all(&repo).expect("create repo dir");
    git::git_init(&repo);
    std::fs::write(repo.join("README.md"), "# test\n").expect("write file");
    git::git(&repo, &["add", "."]);
    git::git(&repo, &["commit", "-q", "-m", "initial"]);
    std::fs::canonicalize(&repo).expect("canonical repo")
}

/// Git instant-prompt cache files for the repo whose final component is
/// `repo_name`. Long keys are chunked into directories, so the relative path
/// is rejoined before matching `<repo_name>.git<variant>`.
fn git_cache_files(env: &CliTestEnv, repo_name: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let root = env.xdg_cache_home();
    let mut files = Vec::new();
    walk(root, &mut files);
    let needle = format!("{repo_name}.git");
    files.retain(|file| {
        file.strip_prefix(root)
            .is_ok_and(|rel| rel.to_string_lossy().replace('/', "").contains(&needle))
    });
    files
}

/// `config.toml` body that unlists the git segment.
const GIT_UNLISTED: &str = "[ui]\nenabled_segments = [\"directory\"]\n";

fn write_config(env: &CliTestEnv, git_section: &str) {
    write_config_with(env, &format!("[git]\n{git_section}\n"));
}

/// Writes `body` (TOML tables) after the `[agent]` table.
fn write_config_with(env: &CliTestEnv, body: &str) {
    env.write_config(&format!("[agent]\nlive_updates = true\n\n{body}"))
        .expect("write config");
}

/// The `.reload` doorbell flag the agent raises for `client`.
fn reload_flag(env: &CliTestEnv, client: &KillOnDrop) -> PathBuf {
    env.xdg_runtime_dir()
        .join("gpy")
        .join("shells")
        .join(format!("{}.reload", client.id()))
}

/// Register `repo`, wait for its git caches, then reload with `excluding`:
/// the caches of `repo_name` must be gone and open shells told to reload.
/// Restoring the config lets the next request (a shell's cold miss) repopulate.
fn assert_reload_drops_then_restores_git_caches(
    env: &CliTestEnv,
    repo: &Path,
    repo_name: &str,
    excluding: &str,
) {
    write_config(env, "");
    let daemon = Daemon::start_quiescent(env);
    let client = daemon.register_client(repo);
    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || !git_cache_files(
            env, repo_name
        )
        .is_empty()),
        "control: the registration scan must publish the repo's git caches"
    );

    let flag = reload_flag(env, &client);
    let _ = std::fs::remove_file(&flag);
    write_config_with(env, excluding);
    daemon.reload_config();
    assert_eq!(
        git_cache_files(env, repo_name),
        Vec::<PathBuf>::new(),
        "a reload that newly excludes the repo must delete its git caches"
    );
    assert!(
        flag.exists(),
        "a reload that newly excludes the repo must ring the reload doorbell"
    );

    write_config(env, "");
    daemon.reload_config();
    assert!(
        !daemon.git_skipped(repo),
        "re-including the repo must serve git status again"
    );
    assert!(
        !git_cache_files(env, repo_name).is_empty(),
        "the first request after re-including the repo must republish its caches"
    );
}

/// A reconcile interval too large for an `Instant` is capped: scheduling its
/// tick used to overflow and abort the daemon before it ever answered.
#[test]
fn huge_reconcile_interval_still_starts_the_daemon() {
    let env = CliTestEnv::new().expect("cli env");
    let huge = u64::MAX.to_string();
    let daemon = Daemon::start_with(&env, &[("GPY_RECONCILE_INTERVAL_SECS", &huge)]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        UnixStream::connect(&daemon.socket).is_ok(),
        "the daemon must still be serving after scheduling its first reconcile tick"
    );
}

#[test]
fn reload_disabling_git_deletes_cached_git_prompts() {
    let env = CliTestEnv::new().expect("cli env");
    // Deep enough that the repo's cache key is chunked into directories.
    let repo = create_repo(&env, &format!("{}/longkeyrepo", "d".repeat(120)));
    assert_reload_drops_then_restores_git_caches(&env, &repo, "longkeyrepo", GIT_UNLISTED);
}

#[test]
fn reload_skipping_a_repo_deletes_its_cached_git_prompts() {
    let env = CliTestEnv::new().expect("cli env");
    let repo = create_repo(&env, "nowskipped");
    assert_reload_drops_then_restores_git_caches(
        &env,
        &repo,
        "nowskipped",
        &format!("[git]\nskip_paths = [\"{}\"]\n", repo.display()),
    );
}

#[test]
fn reconcile_never_scans_or_publishes_a_skipped_repo() {
    let env = CliTestEnv::new().expect("cli env");
    let skipped = create_repo(&env, "skippedrepo");
    let control = create_repo(&env, "controlrepo");
    write_config(&env, &format!("skip_paths = [\"{}\"]", skipped.display()));

    let daemon = Daemon::start(&env);
    let _skipped_client = daemon.register_client(&skipped);
    let _control_client = daemon.register_client(&control);

    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || !git_cache_files(
            &env,
            "controlrepo"
        )
        .is_empty()),
        "control: the registration scan must publish the enabled repo's git cache"
    );
    // Only a background refresh (reconcile) can bring these back.
    for file in git_cache_files(&env, "controlrepo") {
        std::fs::remove_file(file).expect("remove control cache file");
    }
    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || !git_cache_files(
            &env,
            "controlrepo"
        )
        .is_empty()),
        "control: reconcile must keep refreshing the enabled repo"
    );
    std::thread::sleep(SEVERAL_TICKS);

    assert_eq!(
        git_cache_files(&env, "skippedrepo"),
        Vec::<PathBuf>::new(),
        "a skipped repo must never get git instant-cache files"
    );
    assert_eq!(
        daemon.watched_and_cached(),
        (1, 1),
        "a skipped repo is not watched, and only the enabled one may be scanned"
    );
}

#[test]
fn reconcile_never_scans_or_publishes_when_git_disabled() {
    let env = CliTestEnv::new().expect("cli env");
    let repo = create_repo(&env, "disabledrepo");
    write_config_with(&env, GIT_UNLISTED);

    let daemon = Daemon::start(&env);
    let _client = daemon.register_client(&repo);
    std::thread::sleep(SEVERAL_TICKS);

    assert_eq!(
        git_cache_files(&env, "disabledrepo"),
        Vec::<PathBuf>::new(),
        "an unlisted git segment must keep reconcile from publishing git caches"
    );
    assert_eq!(
        daemon.watched_and_cached(),
        (0, 0),
        "with git unlisted the repo is neither watched nor scanned"
    );
}

/// A skip root created after the agent first resolved `skip_paths` takes
/// effect without a restart and agrees with a freshly started agent; moving
/// the symlink elsewhere stops it matching the old target.
#[test]
fn skip_root_created_or_retargeted_while_running_takes_effect() {
    let env = CliTestEnv::new().expect("cli env");
    let target = create_repo(&env, "targetrepo");
    let elsewhere = env.root().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("create retarget dir");
    let link = env.root().join("skiplink");
    write_config(&env, &format!("skip_paths = [\"{}\"]", link.display()));

    let daemon = Daemon::start(&env);
    assert!(
        !daemon.git_skipped(&target),
        "the skip root does not exist yet"
    );

    std::os::unix::fs::symlink(&target, &link).expect("create skip root");
    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || daemon.git_skipped(&target)),
        "a skip root created after first use must take effect without a restart"
    );

    drop(daemon);
    let fresh_daemon = Daemon::start(&env);
    assert!(
        fresh_daemon.git_skipped(&target),
        "control: a fresh agent with identical config skips the repo too"
    );

    std::fs::remove_file(&link).expect("remove skip root");
    std::os::unix::fs::symlink(&elsewhere, &link).expect("retarget skip root");
    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || !fresh_daemon
            .git_skipped(&target)),
        "a retargeted skip root must stop matching its old target"
    );
}

/// `git init` in the directory a registered shell is already in: its next
/// prompt reports the directory again, and the agent starts watching the
/// repository without a `cd`.
#[test]
fn git_init_under_a_registered_shell_is_watched_at_its_next_prompt() {
    let env = CliTestEnv::new().expect("cli env");
    write_config(&env, "");
    let plain = env.root().join("plain");
    std::fs::create_dir_all(&plain).expect("create the directory");
    let dir = std::fs::canonicalize(&plain).expect("canonical directory");
    let shell = KillOnDrop::new(
        Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn the stand-in shell"),
    );
    let prompt = |agent_enabled: &str| {
        let output = env
            .gpy_command()
            .args(["prompt", "bash", "--status", "0", "--pid"])
            .arg(shell.id().to_string())
            .current_dir(&dir)
            .env("PWD", &dir)
            .env("GPY_AGENT_SOCKET_PATH", env.root().join("s"))
            .env("GPY_AGENT_ENABLED", agent_enabled)
            .env("GPY_AGENT_SUPERVISOR_ENABLED", "0")
            .output()
            .expect("run gpy prompt");
        assert!(output.status.success(), "gpy prompt failed: {output:?}");
    };
    // A shell's first prompt starts an agent; this one must not.
    prompt("0");
    let daemon = Daemon::start(&env);
    prompt("1");
    assert_eq!(
        daemon.watched_and_cached().0,
        0,
        "control: no repository yet"
    );

    git::git_init(&dir);
    prompt("1");

    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || daemon
            .watched_and_cached()
            .0
            == 1),
        "the new repository must be watched after the shell's next prompt"
    );
}

/// `skip_paths` is matched against the repository root: an entry at the root
/// skips the repo for direct requests from a subdirectory and for background
/// work alike, while an entry below the root skips neither.
#[test]
fn skip_paths_matches_the_repository_root() {
    let env = CliTestEnv::new().expect("cli env");
    let root_entry = create_repo(&env, "rootentry");
    let sub_entry = create_repo(&env, "subentry");
    for repo in [&root_entry, &sub_entry] {
        std::fs::create_dir_all(repo.join("sub")).expect("create subdirectory");
    }
    write_config(
        &env,
        &format!(
            "skip_paths = [\"{}\", \"{}\"]",
            root_entry.display(),
            sub_entry.join("sub").display()
        ),
    );

    let daemon = Daemon::start(&env);
    let _root_client = daemon.register_client(&root_entry.join("sub"));
    let _sub_client = daemon.register_client(&sub_entry.join("sub"));

    assert!(
        wait_until(WAIT_TIMEOUT, POLL_INTERVAL, || !git_cache_files(
            &env, "subentry"
        )
        .is_empty()),
        "background work must scan a repo whose skip entry lies below its root"
    );
    assert!(
        !daemon.git_skipped(&sub_entry.join("sub")),
        "a direct request from inside a skip entry below the root must not be skipped"
    );
    assert!(
        daemon.git_skipped(&root_entry.join("sub")),
        "a direct request from a subdirectory of a skipped root must be skipped"
    );
    std::thread::sleep(SEVERAL_TICKS);
    assert_eq!(
        git_cache_files(&env, "rootentry"),
        Vec::<PathBuf>::new(),
        "background work must never publish a repo whose root is skipped"
    );
}
