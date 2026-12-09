use super::super::*;
use super::{
    Arc, Error, silent_watcher, tracked_worktree, watcher_over_temp_repo,
    watcher_over_temp_repo_with_fault,
};
#[cfg(unix)]
use super::{temp_repo, test_registry};

/// Re-register after `git.watch_worktree` flipped on must re-arm the repo.
#[test]
fn reregister_after_worktree_enabled_rearms_repo() {
    let (temp_dir, watcher) = watcher_over_temp_repo(false);
    let repo_root = temp_dir.path();

    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "repo should start out .git-only"
    );

    watcher.set_watch_worktree(true);
    watcher.attach_client(1, repo_root).unwrap();

    assert!(
        tracked_worktree(&watcher, &canonical_root),
        "re-register after the flag flipped on must install the worktree watch"
    );
}

/// Re-register after it flipped off drops the worktree watch, keeps `.git`.
#[test]
fn reregister_after_worktree_disabled_rearms_repo() {
    let (temp_dir, watcher) = watcher_over_temp_repo(true);
    let repo_root = temp_dir.path();

    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    assert!(
        tracked_worktree(&watcher, &canonical_root),
        "repo should start out watching the worktree"
    );

    watcher.set_watch_worktree(false);
    watcher.attach_client(1, repo_root).unwrap();

    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "re-register after the flag flipped off must drop the worktree watch"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        1,
        "repo must stay tracked (gitdir coverage preserved)"
    );
}

/// A degraded repo must not re-arm on an unchanged-config re-register
/// (compare against requested, not effective, state).
#[test]
fn degraded_worktree_repo_does_not_rearm_on_reregister() {
    let (temp_dir, watcher) = watcher_over_temp_repo_with_fault(true, |canonical_root| {
        let faulty_root = canonical_root.to_path_buf();
        Arc::new(move |path: &Path| {
            (path == faulty_root).then(|| Error::watcher("injected worktree watch failure (test)"))
        })
    });
    let repo_root = temp_dir.path();
    watcher.attach_client(1, repo_root).unwrap();

    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "worktree watch failure should have degraded to .git-only"
    );

    // Injection is off now, so a spurious re-arm would flip the flag to true.
    watcher.attach_client(1, repo_root).unwrap();

    assert!(
        !tracked_worktree(&watcher, &canonical_root),
        "a degraded repo must not re-arm on an unchanged-config re-register"
    );
}

/// A plain re-register keeps the tracked identity stable.
#[cfg(unix)]
#[test]
fn unchanged_gitdir_keeps_identity_on_reregister() {
    let temp_dir = temp_repo();
    let repo_root = temp_dir.path();

    let watcher = silent_watcher(Some(test_registry(false)));

    watcher.attach_client(1, repo_root).unwrap();
    let canonical_root = std::fs::canonicalize(repo_root).unwrap();
    let first_id = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&canonical_root)
        .expect("repo tracked")
        .git_dir_id;

    watcher.attach_client(1, repo_root).unwrap();
    let second_id = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&canonical_root)
        .expect("repo still tracked")
        .git_dir_id;

    assert_eq!(
        first_id, second_id,
        "an unchanged gitdir must not have its identity churned on re-register"
    );
}

/// Two watchers in one process share no attribution or worktree state.
#[test]
fn two_watchers_do_not_share_registry_state() {
    let first = silent_watcher(None);
    let second = silent_watcher(None);

    // External-gitdir attribution.
    let git_dir = PathBuf::from("/super/.git/modules/sub");
    let work_root = PathBuf::from("/super/sub");
    first
        .registry()
        .register_external_gitdir(&git_dir, &work_root);
    let head = git_dir.join("HEAD");
    assert_eq!(
        first.registry().attribute_external_gitdir(&head),
        Some(work_root.clone()),
        "the registering watcher must attribute its own external gitdir"
    );
    assert_eq!(
        second.registry().attribute_external_gitdir(&head),
        None,
        "a second watcher must not see the first watcher's external gitdir"
    );

    let common = PathBuf::from("/main/.git");
    first.registry().register_common_gitdir(&common, &work_root);
    assert_eq!(
        first
            .registry()
            .attribute_common_gitdir(&common.join("packed-refs")),
        vec![work_root.clone()],
    );
    assert!(
        second
            .registry()
            .attribute_common_gitdir(&common.join("packed-refs"))
            .is_empty(),
        "a second watcher must not see the first watcher's common gitdir"
    );

    // Absolute on every host: Windows would absolutize a drive-less path.
    let config_path = std::env::temp_dir().join("nowhere/gpy/config.toml");
    first.registry().register_config_path(&config_path);
    assert!(first.registry().is_registered_config_path(&config_path));
    assert!(
        !second.registry().is_registered_config_path(&config_path),
        "a second watcher must not see the first watcher's config path"
    );

    assert!(first.registry().worktree_enabled());
    assert!(second.registry().worktree_enabled());
    first.set_watch_worktree(false);
    assert!(!first.registry().worktree_enabled());
    assert!(
        second.registry().worktree_enabled(),
        "flipping watch_worktree on one watcher must not change the other"
    );

    first.registry().unregister_external_gitdir(&git_dir);
    first
        .registry()
        .unregister_common_gitdir(&common, &work_root);
    first.registry().unregister_config_path(&config_path);
}
