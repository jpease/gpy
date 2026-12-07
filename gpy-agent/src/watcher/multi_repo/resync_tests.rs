//! Re-arming the active repositories when `git.watch_worktree` changes.

use super::tests::{
    tracked_clients, tracked_worktree, watcher_over_temp_repo, watcher_over_temp_repo_with_fault,
};
use super::*;
use crate::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Resync re-arms every active repo when the flag flips on.
#[test]
fn resync_installs_worktree_watch_on_active_repos() {
    let (temp_dir, watcher) = watcher_over_temp_repo(false);
    let repo_root = temp_dir.path();

    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    assert!(!tracked_worktree(&watcher, &canonical_root));
    assert!(!watcher.registry().root_worktree_watched(&canonical_root));

    watcher.set_watch_worktree(true);
    watcher.resync_watch_worktree();

    assert!(
        tracked_worktree(&watcher, &canonical_root),
        "config reload must re-arm active repos with the worktree watch"
    );
    assert!(
        watcher.registry().root_worktree_watched(&canonical_root),
        "the registry must report the installed worktree watch"
    );
}

/// Resync drops the worktree watch when the flag flips off; repo stays tracked.
#[test]
fn resync_removes_worktree_watch_on_active_repos() {
    let (temp_dir, watcher) = watcher_over_temp_repo(true);
    let repo_root = temp_dir.path();

    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    assert!(tracked_worktree(&watcher, &canonical_root));
    assert!(watcher.registry().root_worktree_watched(&canonical_root));

    watcher.set_watch_worktree(false);
    watcher.resync_watch_worktree();

    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "config reload must drop the worktree watch when disabled"
    );
    assert!(
        !watcher.registry().root_worktree_watched(&canonical_root),
        "the registry must stop reporting the removed worktree watch"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        1,
        "repo must stay tracked with its essential gitdir watch"
    );
}

/// Re-arm must not drop any client from a shared repo's refcount.
#[test]
fn resync_preserves_multiple_registered_clients() {
    let (temp_dir, watcher) = watcher_over_temp_repo(false);
    let repo_root = temp_dir.path();

    for pid in [11_u32, 22_u32, 33_u32] {
        watcher.attach_client(pid, repo_root).unwrap();
    }
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    let before = tracked_clients(&watcher, &canonical_root);
    assert_eq!(before.len(), 3, "all three clients should be registered");

    watcher.set_watch_worktree(true);
    watcher.resync_watch_worktree();

    assert!(tracked_worktree(&watcher, &canonical_root));
    assert_eq!(
        tracked_clients(&watcher, &canonical_root),
        before,
        "reconfiguration must preserve the full client set"
    );
    assert_eq!(watcher.watched_repo_count(), 1);
}

/// A failed resync worktree watch degrades to `.git`-only and is not re-armed
/// on the next resync. The fault only fires on resync (initial register has
/// worktree watching off).
#[test]
fn resync_worktree_failure_degrades_to_gitdir_only() {
    let (temp_dir, watcher) = watcher_over_temp_repo_with_fault(false, |canonical_root| {
        let faulty_root = canonical_root.to_path_buf();
        Arc::new(move |path: &Path| {
            (path == faulty_root).then(|| Error::watcher("injected worktree watch failure (test)"))
        })
    });
    let repo_root = temp_dir.path();
    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();

    watcher.set_watch_worktree(true);
    watcher.resync_watch_worktree();

    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "a failed worktree watch must degrade to .git-only"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        1,
        "the degraded repo must remain tracked and reconcilable"
    );

    // Second pass must be a no-op; a re-arm would flip the flag to true.
    watcher.resync_watch_worktree();
    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "a degraded repo must not thrash its watch on every resync"
    );
}

/// An unchanged flag means resync touches no watch; an armed `.git` fault
/// would corrupt the entry if any re-arm ran.
#[test]
fn resync_is_a_noop_when_nothing_changed() {
    let fault_armed = Arc::new(AtomicBool::new(false));
    let fault_armed_for_closure = Arc::clone(&fault_armed);
    let (temp_dir, watcher) = watcher_over_temp_repo_with_fault(true, move |_root| {
        Arc::new(move |_path: &Path| {
            fault_armed_for_closure
                .load(Ordering::Relaxed)
                .then(|| Error::watcher("injected git-dir watch failure (test)"))
        })
    });
    let repo_root = temp_dir.path();
    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    let identity_before = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&canonical_root)
        .expect("repo tracked")
        .git_dir_id;

    fault_armed.store(true, Ordering::Relaxed);
    watcher.resync_watch_worktree();
    fault_armed.store(false, Ordering::Relaxed);

    assert!(tracked_worktree(&watcher, &canonical_root));
    assert_eq!(
        watcher
            .watched_repos
            .lock()
            .unwrap()
            .get(&canonical_root)
            .expect("repo tracked")
            .git_dir_id,
        identity_before,
        "an unchanged flag must not touch any watch"
    );
}
