//! Stash count without a subprocess where the ref backend allows it.
//!
//! `git stash list` prints the reflog of `refs/stash`. The files backend keeps
//! that reflog as `<common dir>/logs/refs/stash`, one line per entry, and
//! deletes it with the last entry, so counting its lines gives the same number
//! as the command. Reftable keeps reflogs in the ref database, so git is asked.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Read buffer for the stash reflog; one entry is about 200 bytes.
const REFLOG_CHUNK: usize = 4_096;

/// How a repository's stash entries are counted.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StashSource {
    /// The stash segment is off: nothing is counted.
    Disabled,
    /// Files ref backend: the reflog of `refs/stash` is this file.
    Reflog(PathBuf),
    /// Reftable: only git can read the reflog.
    Git,
}

impl StashSource {
    /// The source for the repository whose worktree root is `repo_root`.
    /// The stash is shared by linked worktrees, so it lives in the common
    /// git directory.
    pub(super) fn for_repo(repo_root: &Path, stash_enabled: bool) -> Self {
        if !stash_enabled {
            return Self::Disabled;
        }
        let git_dir = super::NativeGitBackend::resolve_git_dir(repo_root);
        let common_dir = crate::git::resolve_common_dir(&git_dir).unwrap_or(git_dir);
        if common_dir.join("reftable").is_dir() {
            return Self::Git;
        }
        Self::Reflog(common_dir.join("logs").join("refs").join("stash"))
    }

    /// Number of stash entries; zero when they cannot be read.
    pub(super) fn count(&self, repo_root: &Path, deadline: Instant) -> u32 {
        match self {
            Self::Disabled => 0,
            Self::Reflog(path) => count_reflog_entries(path),
            Self::Git => count_with_git(repo_root, deadline),
        }
    }
}

/// Lines in the reflog at `path`. A missing file is an empty stash.
fn count_reflog_entries(path: &Path) -> u32 {
    let Ok(mut file) = crate::fs_util::open_regular_file(path) else {
        return 0;
    };
    let mut chunk = [0_u8; REFLOG_CHUNK];
    let mut entries = 0_usize;
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let newlines = chunk
                    .iter()
                    .take(read)
                    .filter(|byte| **byte == b'\n')
                    .count();
                entries = entries.saturating_add(newlines);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return 0,
        }
    }
    u32::try_from(entries).unwrap_or(u32::MAX)
}

/// Entries printed by `git stash list -z`.
fn count_with_git(repo_root: &Path, deadline: Instant) -> u32 {
    super::run_git_until(repo_root, &["stash", "list", "-z"], deadline)
        .ok()
        .map_or_default(|output| {
            u32::try_from(output.split('\0').filter(|entry| !entry.is_empty()).count())
                .unwrap_or(u32::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::super::NativeGitBackend;
    use super::super::tests::init_test_repo;
    use super::*;
    use std::process::Command;

    fn git(path: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .args(args)
            .current_dir(path)
            .output()
            .unwrap_or_else(|e| panic!("failed to run git {args:?}: {e}"))
    }

    fn git_ok(path: &Path, args: &[&str]) {
        let output = git(path, args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Modify the tracked file and stash the change.
    fn push_stash(path: &Path, label: &str) {
        std::fs::write(path.join("file.txt"), format!("{label}\n")).expect("modify tracked file");
        git_ok(path, &["stash", "push", "-m", label]);
    }

    /// What `git stash list` reports for `path`.
    fn git_stash_entries(path: &Path) -> u32 {
        let output = git(path, &["stash", "list"]);
        assert!(output.status.success(), "git stash list failed");
        u32::try_from(String::from_utf8_lossy(&output.stdout).lines().count()).expect("count")
    }

    /// The count under test for `path`, which must agree with git's.
    fn assert_matches_git(path: &Path, expected: u32, step: &str) {
        assert_eq!(git_stash_entries(path), expected, "fixture, {step}");
        let source = StashSource::for_repo(path, true);
        assert_eq!(
            source.count(path, NativeGitBackend::default_deadline()),
            expected,
            "{step} via {source:?}"
        );
    }

    #[test]
    fn reflog_count_follows_git_stash_list_through_push_drop_pop_and_clear() {
        let (_dir, path) = init_test_repo();
        assert_matches_git(&path, 0, "no stash yet");

        push_stash(&path, "one");
        assert_matches_git(&path, 1, "one entry");
        push_stash(&path, "two");
        push_stash(&path, "three");
        assert_matches_git(&path, 3, "three entries");

        git_ok(&path, &["stash", "drop", "stash@{1}"]);
        assert_matches_git(&path, 2, "after dropping the middle entry");
        git_ok(&path, &["stash", "pop"]);
        git_ok(&path, &["checkout", "--", "file.txt"]);
        assert_matches_git(&path, 1, "after pop");
        git_ok(&path, &["stash", "drop"]);
        assert_matches_git(&path, 0, "after dropping the last entry");

        push_stash(&path, "again");
        push_stash(&path, "and again");
        git_ok(&path, &["stash", "clear"]);
        assert_matches_git(&path, 0, "after clear");
    }

    #[test]
    fn reflog_count_is_shared_with_a_linked_worktree() {
        let (dir, path) = init_test_repo();
        let target = dir.path().join("linked");
        git_ok(
            &path,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                &target.to_string_lossy(),
            ],
        );
        let linked = std::fs::canonicalize(&target).expect("canonicalize worktree");

        push_stash(&path, "from main");
        push_stash(&linked, "from linked");

        assert_matches_git(&path, 2, "main worktree");
        assert_matches_git(&linked, 2, "linked worktree");
    }

    #[test]
    fn reflog_count_holds_when_reflogs_are_disabled_by_config() {
        let (_dir, path) = init_test_repo();
        git_ok(&path, &["config", "core.logAllRefUpdates", "false"]);

        push_stash(&path, "one");
        push_stash(&path, "two");

        assert_matches_git(&path, 2, "core.logAllRefUpdates=false");
    }

    #[test]
    fn reftable_repository_counts_through_git() {
        let dir = tempfile::TempDir::new().expect("create temp dir");
        let path = std::fs::canonicalize(dir.path()).expect("canonicalize temp dir");
        if !git(&path, &["init", "-q", "--ref-format=reftable"])
            .status
            .success()
        {
            return; // git too old for reftable
        }
        for args in [
            &["config", "user.name", "T"][..],
            &["config", "user.email", "t@example.com"][..],
            &["config", "commit.gpgsign", "false"][..],
        ] {
            git_ok(&path, args);
        }
        std::fs::write(path.join("file.txt"), "content\n").expect("write file");
        git_ok(&path, &["add", "."]);
        git_ok(&path, &["commit", "-q", "-m", "init"]);
        push_stash(&path, "one");
        push_stash(&path, "two");

        assert_eq!(StashSource::for_repo(&path, true), StashSource::Git);
        assert_matches_git(&path, 2, "reftable");

        // A full scan runs this count on a thread beside `git status`.
        let scan = NativeGitBackend::get_complete_status(
            &path,
            0,
            true,
            std::time::Duration::from_secs(10),
        )
        .expect("scan should succeed")
        .expect("repository should be found");
        assert_eq!(scan.status.stash_count, 2);
    }

    #[test]
    fn repository_named_worktrees_counts_its_own_stashes() {
        let dir = tempfile::TempDir::new().expect("temp directory");
        let path = dir.path().join("worktrees");
        std::fs::create_dir_all(&path).expect("repository directory");
        git_ok(&path, &["init", "-q"]);
        for args in [
            &["config", "user.name", "T"][..],
            &["config", "user.email", "t@example.com"][..],
            &["config", "commit.gpgsign", "false"][..],
        ] {
            git_ok(&path, args);
        }
        std::fs::write(path.join("file.txt"), "content\n").expect("write file");
        git_ok(&path, &["add", "."]);
        git_ok(&path, &["commit", "-q", "-m", "init"]);
        push_stash(&path, "one");
        push_stash(&path, "two");
        assert_matches_git(&path, 2, "repository named worktrees");
    }

    #[test]
    fn disabled_source_counts_nothing() {
        let (_dir, path) = init_test_repo();
        push_stash(&path, "one");

        let source = StashSource::for_repo(&path, false);

        assert_eq!(source.count(&path, NativeGitBackend::default_deadline()), 0);
    }
}
