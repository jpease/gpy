//! How repository config reaches the agent's git commands: a repository's
//! `core.fsmonitor` command never runs, and `core.excludesFile` and
//! `core.ignorecase` are resolved the way git resolves them.

use super::tests::init_test_repo;
use super::*;
use std::os::unix::fs::PermissionsExt;

fn git(path: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(path)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
}

/// Install a repository-local `core.fsmonitor` hook that creates `marker`
/// whenever git runs it. Both live under `.git`, so the worktree stays clean.
fn install_fsmonitor_hook(repo: &Path) -> PathBuf {
    let git_dir = repo.join(".git");
    let marker = git_dir.join("fsmonitor-ran");
    let hook = git_dir.join("fsmonitor-hook.sh");
    fs::write(
        &hook,
        format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
    )
    .expect("write hook");
    let mut perms = fs::metadata(&hook).expect("stat hook").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&hook, perms).expect("chmod hook");
    git(
        repo,
        &["config", "core.fsmonitor", hook.to_str().expect("utf8")],
    );
    marker
}

/// Entering a repository must not run a command its own config names.
#[test]
fn agent_git_commands_never_run_the_repository_fsmonitor_hook() {
    let (_dir, repo) = init_test_repo();
    let marker = install_fsmonitor_hook(&repo);

    NativeGitBackend::get_complete_status(&repo, 100, true, Duration::from_secs(10))
        .expect("status")
        .expect("a repository");
    let _ = NativeGitBackend::tracked_ignored_files(&repo);
    assert!(!marker.exists(), "the agent ran the fsmonitor hook");

    // Control: plain git runs the hook, so the check above is meaningful.
    git(&repo, &["status", "--porcelain"]);
    assert!(marker.exists(), "plain git status should run the hook");
}

/// A repository that declares a promisor remote must not make the agent run
/// that remote's `uploadpack` program to fetch a missing object.
#[test]
fn agent_git_commands_never_lazy_fetch_from_a_promisor_remote() {
    let (dir, repo) = init_test_repo();
    let marker = repo.join(".git").join("uploadpack-ran");
    let program = repo.join(".git").join("uploadpack.sh");
    fs::write(
        &program,
        format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
    )
    .expect("write program");
    let mut perms = fs::metadata(&program).expect("stat program").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&program, perms).expect("chmod program");
    git(&repo, &["config", "extensions.partialClone", "origin"]);
    git(&repo, &["config", "remote.origin.promisor", "true"]);
    git(
        &repo,
        &[
            "config",
            "remote.origin.url",
            dir.path().to_str().expect("utf8"),
        ],
    );
    git(
        &repo,
        &[
            "config",
            "remote.origin.uploadpack",
            program.to_str().expect("utf8"),
        ],
    );

    // A blob the repository does not hold: only a lazy fetch could supply it.
    let missing = "0123456789abcdef0123456789abcdef01234567";
    let deadline = Instant::now() + Duration::from_secs(10);
    assert!(run_git_quiet_env_until(&repo, &["cat-file", "-p", missing], &[], deadline).is_err());
    assert!(
        !marker.exists(),
        "the agent ran the promisor remote's program"
    );

    // Control: plain git lazy-fetches, so the check above is meaningful.
    let _ = Command::new("git")
        .args(["cat-file", "-p", missing])
        .current_dir(&repo)
        .output();
    assert!(marker.exists(), "plain git should run the promisor program");
}

#[test]
fn partial_clone_status_survives_a_rename_of_a_missing_blob() {
    let (_server_dir, server) = init_test_repo();
    git(&server, &["config", "uploadpack.allowFilter", "true"]);
    git(
        &server,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let content = "original content\n".repeat(200);
    fs::write(server.join("old.txt"), &content).expect("old file");
    git(&server, &["add", "."]);
    git(&server, &["commit", "-qm", "old"]);
    git(&server, &["mv", "old.txt", "new.txt"]);
    fs::write(server.join("new.txt"), format!("{content}tail\n")).expect("new file");
    git(&server, &["commit", "-qam", "rename"]);

    let clone_dir = tempfile::TempDir::new().expect("clone directory");
    let clone = clone_dir.path().join("clone");
    git(
        clone_dir.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            &format!("file://{}", server.display()),
            "clone",
        ],
    );
    git(&clone, &["reset", "--soft", "HEAD~1"]);
    let unavailable = Command::new("git")
        .args(["status", "--porcelain=v2"])
        .env("GIT_NO_LAZY_FETCH", "1")
        .current_dir(&clone)
        .output()
        .expect("status without lazy fetch");
    if unavailable.status.success() {
        return; // Git versions that ignore GIT_NO_LAZY_FETCH already fetched the blob.
    }

    let scan = NativeGitBackend::get_complete_status(&clone, 0, true, Duration::from_secs(10))
        .expect("partial clone status")
        .expect("repository");
    assert_eq!(scan.status.branch, "main");
    assert_eq!(scan.status.behind, 1);
    assert_eq!(scan.status.staged, 2);
    assert!(!scan.status.stale_error);
    let missing = Command::new("git")
        .args(["rev-list", "--objects", "--all", "--missing=print"])
        .current_dir(&clone)
        .output()
        .expect("missing objects");
    assert!(missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stdout)
            .lines()
            .any(|line| line.starts_with('?'))
    );

    let (_ordinary_dir, ordinary) = init_test_repo();
    fs::write(ordinary.join(".git/index"), "garbage").expect("corrupt index");
    assert!(
        NativeGitBackend::get_complete_status(&ordinary, 0, true, Duration::from_secs(10)).is_err()
    );
}

/// A relative `core.excludesFile` is taken against the repository root, an
/// absolute one as written.
#[test]
fn global_excludes_file_follows_core_excludes_file() {
    let (dir, repo) = init_test_repo();

    git(&repo, &["config", "core.excludesFile", "rules/ignore"]);
    assert_eq!(
        NativeGitBackend::global_excludes_file(&repo),
        Some(repo.join("rules").join("ignore"))
    );

    let absolute = dir.path().join("elsewhere").join("ignore");
    git(
        &repo,
        &[
            "config",
            "core.excludesFile",
            absolute.to_str().expect("utf8"),
        ],
    );
    assert_eq!(
        NativeGitBackend::global_excludes_file(&repo),
        Some(absolute)
    );
}

/// `core.ignorecase` is read as git reads it, and is off when unset.
#[test]
fn ignore_case_follows_core_ignorecase() {
    // Isolate the backend's own Git calls, not just fixture commands, without
    // mutating the environment shared by concurrent tests.
    const CHILD: &str = "GPY_TEST_IGNORE_CASE_ISOLATED";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "git::native::repo_config_tests::ignore_case_follows_core_ignorecase",
            ])
            .env(CHILD, "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run isolated ignorecase test");
        assert!(output.status.success(), "isolated test failed: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "the isolated process must run the test: {output:?}"
        );
        return;
    }
    let (_dir, repo) = init_test_repo();

    git(&repo, &["config", "core.ignorecase", "true"]);
    assert_eq!(NativeGitBackend::ignore_case(&repo), Some(true));

    git(&repo, &["config", "core.ignorecase", "false"]);
    assert_eq!(NativeGitBackend::ignore_case(&repo), Some(false));

    git(&repo, &["config", "--unset", "core.ignorecase"]);
    assert_eq!(NativeGitBackend::ignore_case(&repo), Some(false));
}
