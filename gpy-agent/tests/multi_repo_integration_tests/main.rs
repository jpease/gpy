//! Multi-repository watcher integration tests.

#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

#[path = "../common/git.rs"]
mod git_helpers;
#[path = "../common/wait.rs"]
mod wait;

#[cfg(unix)]
use git_helpers::git_command;
use git_helpers::{git, git_bare, git_init, git_stdout, init_with_commit};
use gpy_agent::ipc::ClientDirectory;
use gpy_agent::watcher::multi_repo::MultiRepoWatcher;
use gpy_agent::watcher::{DebouncedEvent, FileEvent, WatcherConfig};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::tempdir;
use wait::wait_until;

/// File [`arm_watch`] writes in a working tree to prove its watch is live.
const ARM_PROBE: &str = "gpy-arm-probe.txt";
/// How long [`prime_watch`] waits on one probe write before writing it again.
const PROBE_REWRITE: Duration = Duration::from_secs(1);
/// Absence window: past the debounce and a poll cycle, so a wake that was
/// coming has arrived. A fixed wait, because these checks prove a wake never
/// happens.
const ABSENCE_WINDOW: Duration = Duration::from_secs(3);

/// Create `<parent>/<name>` as a git repo on `main` with one commit via [`init_with_commit`].
fn create_git_repo(parent: &Path, name: &str) -> PathBuf {
    let repo_path = parent.join(name);
    init_with_commit(&repo_path);
    repo_path
}

fn create_and_stage_file(repo_path: &Path, filename: &str, content: &str) {
    fs::write(repo_path.join(filename), content).expect("write file");
    git(repo_path, &["add", filename]);
}

/// Shared buffer of the `repo` roots of every debounced event delivered.
type RepoEvents = Arc<Mutex<Vec<PathBuf>>>;

/// Assert `working_dir/.git` is an external-gitdir pointer file, so a
/// mis-laid-out fixture fails loudly instead of passing vacuously.
fn assert_external_gitdir(working_dir: &Path) {
    let dot_git = working_dir.join(".git");
    assert!(
        dot_git.is_file(),
        "expected {} to be a gitdir pointer file (external gitdir layout)",
        dot_git.display()
    );
    let contents = fs::read_to_string(&dot_git).expect("read .git pointer");
    assert!(
        contents.trim_start().starts_with("gitdir:"),
        "expected a `gitdir:` pointer in {}, got: {contents:?}",
        dot_git.display()
    );
}

/// Poll `events` until it contains `expected` or the deadline passes.
fn wait_for_repo(events: &RepoEvents, expected: &Path, budget: Duration) -> bool {
    wait_until(budget, Duration::from_millis(100), || {
        events.lock().unwrap().iter().any(|repo| repo == expected)
    })
}

/// Whether `event` covers only [`ARM_PROBE`] writes.
fn is_probe(event: &DebouncedEvent) -> bool {
    matches!(&event.event, FileEvent::Git { paths } if paths.as_slice().is_some_and(|changed| {
        changed
            .iter()
            .all(|path| path.file_name() == Some(OsStr::new(ARM_PROBE)))
    }))
}

/// What [`recording_watcher`] records for a probe-only event in `repo`: never
/// equal to a repository root, so probes do not count as wakes.
fn probe_marker(repo: &Path) -> PathBuf {
    repo.join(ARM_PROBE)
}

/// Run `probe` until `delivered` holds, repeating it every [`PROBE_REWRITE`].
/// OS watches expose no "armed" signal and a write that lands before a
/// subscription is live is never reported, so a delivered write is the proof.
fn prime_watch(mut probe: impl FnMut(), mut delivered: impl FnMut() -> bool) {
    let mut probed_at: Option<Instant> = None;
    let live = wait_until(Duration::from_secs(20), Duration::from_millis(25), || {
        if delivered() {
            return true;
        }
        if probed_at.is_none_or(|at| at.elapsed() >= PROBE_REWRITE) {
            probe();
            probed_at = Some(Instant::now());
        }
        false
    });
    assert!(live, "the watch never delivered a probe write");
}

/// Prove the watches on the canonical `roots` live with a working-tree probe
/// write in each, then drop every recorded event. Events flush in deadline
/// order, so whatever arming or an earlier step produced (`FSEvents` replays
/// pre-arm fixture writes such as `<common>/config`) lands before the probes
/// and is discarded with them.
fn arm_watch(events: &RepoEvents, roots: &[impl AsRef<Path>]) {
    prime_watch(
        || {
            for root in roots {
                fs::write(root.as_ref().join(ARM_PROBE), b"probe").expect("write arm probe");
            }
        },
        || {
            let seen = events.lock().unwrap();
            roots
                .iter()
                .all(|root| seen.contains(&probe_marker(root.as_ref())))
        },
    );
    events.lock().unwrap().clear();
}

/// Build a watcher that records the `repo` of every debounced Git event, or
/// its [`probe_marker`] for a probe-only event. Other events are not recorded:
/// a language marker's own event names its repository without refreshing git.
fn recording_watcher() -> (MultiRepoWatcher, RepoEvents) {
    let events: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(Box::new(move |event: DebouncedEvent| {
            if !matches!(event.event, FileEvent::Git { .. }) {
                return;
            }
            let recorded = if is_probe(&event) {
                probe_marker(&event.repo)
            } else {
                event.repo
            };
            events_clone.lock().unwrap().push(recorded);
        }))
        .build()
        .expect("create watcher");
    (watcher, events)
}

/// Run `git rev-parse <rev>` in `dir` and return the resolved object id.
fn rev_parse(dir: &Path, rev: &str) -> String {
    git_stdout(dir, &["rev-parse", rev]).trim().to_owned()
}

/// Commit the staged index in `dir`.
fn git_commit(dir: &Path, message: &str) {
    git(dir, &["commit", "-q", "-m", message]);
}

/// A main checkout plus linked worktrees sharing its common git directory.
struct WorktreeFixture {
    /// The main checkout's working root.
    main: PathBuf,
    /// Canonical common git directory (`<main>/.git`) shared by every worktree.
    common: PathBuf,
    /// Canonical working roots of the linked worktrees, in creation order.
    linked: Vec<PathBuf>,
    /// Object id distinct from the seeded remote-tracking ref.
    advanced_sha: String,
}

/// Create `<parent>/<name>` with `branches.len()` linked worktrees.
///
/// Seeds `refs/remotes/origin/main` before any client registers so tests
/// measure fan-out, not poll-backend watch arming.
fn create_worktree_fixture(parent: &Path, name: &str, branches: &[&str]) -> WorktreeFixture {
    let main = create_git_repo(parent, name);

    let seed_sha = rev_parse(&main, "HEAD");
    git(
        &main,
        &["update-ref", "refs/remotes/origin/main", &seed_sha],
    );

    fs::write(main.join("second.txt"), b"second").expect("write second.txt");
    git(&main, &["add", "second.txt"]);
    git_commit(&main, "Second commit");
    let advanced_sha = rev_parse(&main, "HEAD");

    let mut linked = Vec::new();
    for branch in branches {
        let working_dir = parent.join(format!("{name}_{branch}"));
        git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                working_dir.to_str().expect("utf-8 path"),
            ],
        );
        git(&working_dir, &["config", "core.fsmonitor", "false"]);
        assert_external_gitdir(&working_dir);
        linked.push(fs::canonicalize(&working_dir).expect("canonicalize worktree root"));
    }

    WorktreeFixture {
        common: fs::canonicalize(main.join(".git")).expect("canonicalize common dir"),
        main,
        linked,
        advanced_sha,
    }
}

/// Number of debounced events recorded for `root`.
fn wake_count(events: &RepoEvents, root: &Path) -> usize {
    events
        .lock()
        .unwrap()
        .iter()
        .filter(|repo| repo.as_path() == root)
        .count()
}

/// [`arm_watch`] for `watch_worktree = false`, where working-tree writes are
/// ignored: the probe rewrites the shared `<common>/config` from `checkout`
/// until `root` wakes.
fn arm_watch_by_config(events: &RepoEvents, checkout: &Path, root: &Path) {
    let mut generation = 0_u32;
    prime_watch(
        || {
            generation = generation.saturating_add(1);
            git(
                checkout,
                &["config", "gpy.armprobe", &generation.to_string()],
            );
        },
        || wake_count(events, root) > 0,
    );
    events.lock().unwrap().clear();
}

/// An outer repository with a nested repository inside it, both canonical.
fn nested_repos(parent: &Path) -> (PathBuf, PathBuf) {
    let outer = fs::canonicalize(create_git_repo(parent, "outer")).expect("canonical outer");
    let inner = fs::canonicalize(create_git_repo(&outer, "inner")).expect("canonical inner");
    (outer, inner)
}

/// A superproject with one submodule checked out at `sub`.
struct SubmoduleFixture {
    /// Canonical superproject working root.
    super_root: PathBuf,
    /// Canonical submodule working root (`<super>/sub`).
    sub_root: PathBuf,
    /// Uncanonicalized submodule working directory, for running git in.
    sub_dir: PathBuf,
    /// Submodule commit with a tree identical to the tip: switching changes only
    /// the gitlink.
    identical_tree_sha: String,
}

/// Build `<parent>/<name>` with a submodule at `sub` plus an identical-tree
/// commit, so a parent refresh provably can't come from a worktree event.
fn create_submodule_fixture(parent: &Path, name: &str) -> SubmoduleFixture {
    let sub_source = create_git_repo(parent, &format!("{name}_src"));
    let identical_tree_sha = rev_parse(&sub_source, "HEAD");

    // Add a file, then remove it again: the third commit's tree is the first's.
    fs::write(sub_source.join("scratch.txt"), b"scratch").expect("write scratch.txt");
    git(&sub_source, &["add", "scratch.txt"]);
    git_commit(&sub_source, "Add scratch");
    fs::remove_file(sub_source.join("scratch.txt")).expect("remove scratch.txt");
    git(&sub_source, &["add", "-A"]);
    git_commit(&sub_source, "Remove scratch");
    assert_eq!(
        rev_parse(&sub_source, "HEAD^{tree}"),
        rev_parse(&sub_source, &format!("{identical_tree_sha}^{{tree}}")),
        "fixture must offer two submodule commits with the same tree object"
    );

    let super_repo = create_git_repo(parent, name);
    git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            sub_source.to_str().expect("utf-8 path"),
            "sub",
        ],
    );
    let sub_dir = super_repo.join("sub");
    git(&sub_dir, &["config", "core.fsmonitor", "false"]);
    assert_external_gitdir(&sub_dir);
    git_commit(&super_repo, "Add submodule");

    SubmoduleFixture {
        super_root: fs::canonicalize(&super_repo).expect("canonicalize superproject root"),
        sub_root: fs::canonicalize(&sub_dir).expect("canonicalize submodule root"),
        sub_dir,
        identical_tree_sha,
    }
}

mod events;
mod nested;
mod rebase;
mod registration;
#[cfg(target_os = "linux")]
mod rollback;
mod worktrees;
