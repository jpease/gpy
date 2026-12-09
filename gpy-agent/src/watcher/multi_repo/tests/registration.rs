use super::super::*;
use super::{
    Arc, Duration, Error, no_fault, recording_watcher, silent_watcher, temp_repo, test_registry,
    unwatch_log,
};

#[test]
fn parse_commondir_pointer_table() {
    let git_dir = Path::new("/repo/.git/worktrees/feature");
    let cases: &[(&str, Option<&str>)] = &[
        ("../..\n", Some("/repo/.git/worktrees/feature/../..")),
        ("../..", Some("/repo/.git/worktrees/feature/../..")),
        ("/absolute/common\n", Some("/absolute/common")),
        ("", None),
        ("   \n", None),
    ];
    for (input, expected) in cases {
        let actual = crate::git::parse_commondir_pointer(git_dir, input);
        assert_eq!(actual, expected.map(PathBuf::from), "input: {input:?}");
    }
}

#[test]
fn builder_without_callback_names_the_missing_callback() {
    let result = MultiRepoWatcher::builder().build();

    let err = result.err().expect("build without a callback must fail");
    let err_msg = format!("{err}");
    assert!(
        err_msg.contains("callback"),
        "Error message should mention missing callback: {err_msg}"
    );
}

#[test]
fn register_blocks_when_ops_lock_held() {
    use std::sync::{Barrier, mpsc};

    let temp_dir = temp_repo();
    let repo_root = temp_dir.path();

    let watcher = Arc::new(silent_watcher(None));

    let ops_guard = watcher.ops_lock.lock().unwrap();
    let (tx, rx) = mpsc::channel();
    let watcher_clone = Arc::clone(&watcher);
    let repo_path = repo_root.to_path_buf();

    let barrier = Arc::new(Barrier::new(2));
    let barrier_clone = Arc::clone(&barrier);

    std::thread::spawn(move || {
        barrier_clone.wait(); // Sync with main thread
        let _ = watcher_clone.attach_client(42, &repo_path);
        let _ = tx.send(());
    });

    barrier.wait();

    // Negative proof: give the thread a chance to wrongly pass the lock.
    std::thread::sleep(Duration::from_millis(10));

    assert!(
        rx.try_recv().is_err(),
        "attach_client finished while ops_lock was held"
    );

    drop(ops_guard);

    // Long timeout: this asserts eventual progress, not latency, under CI load.
    assert!(
        rx.recv_timeout(Duration::from_secs(20)).is_ok(),
        "attach_client did not complete after lock release"
    );
}

/// Unregister unwatches exactly the armed paths: `git_root` alone for an
/// in-tree `.git`, never `git_dir`.
#[test]
fn unregister_unwatches_exactly_the_armed_paths() {
    let temp_dir = temp_repo();
    let repo_root = temp_dir.path();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();

    let watcher = recording_watcher(test_registry(true), no_fault());

    watcher.attach_client(99, repo_root).unwrap();

    // Precondition: `armed` is `[git_root]` alone for this layout.
    let armed = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&canonical_root)
        .expect("repo tracked")
        .armed
        .clone();
    assert_eq!(
        armed,
        vec![canonical_root.clone()],
        "worktree watching with git_dir under git_root should arm git_root alone"
    );

    watcher.unregister_client(99);

    let unwatched = unwatch_log(&watcher);
    assert_eq!(
        unwatched,
        vec![canonical_root],
        "teardown must unwatch exactly the recorded armed paths -- git_root once, \
         and never git_dir, which was never armed as its own watch"
    );
}

/// A failed worktree watch degrades to `.git`-only; the repo stays tracked.
#[test]
fn worktree_watch_failure_degrades_to_gitdir_only() {
    let temp_dir = temp_repo();
    let repo_root = temp_dir.path();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();

    // Fault only `git_root`; the essential .git watch must still succeed.
    let faulty_root = canonical_root.clone();
    let watcher = recording_watcher(
        test_registry(true),
        Arc::new(move |path: &Path| {
            (path == faulty_root).then(|| Error::watcher("injected worktree watch failure (test)"))
        }),
    );

    let result = watcher.attach_client(7, repo_root);

    assert!(
        result.is_ok(),
        "registration must succeed despite worktree watch failure: {result:?}"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        1,
        "repo should still be tracked after the worktree fallback"
    );

    // One statement so the guard drops before `watched_roots()` relocks.
    let degraded_worktree = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&canonical_root)
        .expect("repo tracked under canonical root")
        .worktree
        .effective();
    assert!(
        !degraded_worktree,
        "worktree flag must degrade to false after fallback"
    );
    assert!(
        watcher.watched_roots().contains(&canonical_root),
        "degraded repo must remain visible to the periodic reconcile"
    );
}

/// A failed `.git` watch surfaces the error and tracks nothing.
#[test]
fn gitdir_watch_failure_rolls_back_without_tracking() {
    let temp_dir = temp_repo();
    let repo_root = temp_dir.path();

    // Fault every path: recursive root watch fails, then the .git fallback.
    let watcher = recording_watcher(
        Arc::new(WatchRegistry::new()),
        Arc::new(|_path: &Path| Some(Error::watcher("injected git-dir watch failure (test)"))),
    );

    let result = watcher.attach_client(8, repo_root);

    assert!(
        result.is_err(),
        "registration should surface the essential .git watch failure"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        0,
        "no repo should be tracked after a rolled-back watch setup"
    );
}

/// Registering after `stop()` must error rather than track an unwatched repo.
#[test]
fn attach_client_errors_when_coordinator_is_gone() {
    let temp_dir = temp_repo();
    let repo_root = temp_dir.path();

    let watcher = silent_watcher(None);

    watcher.stop();

    let result = watcher.attach_client(9, repo_root);
    assert!(
        result.is_err(),
        "registration must fail rather than silently record an unwatched repo"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        0,
        "no repo should be tracked when the coordinator is gone"
    );
}
