//! Repository filter and home/root worktree-watch exclusion.

use super::MultiRepoWatcher;
use super::tests::{
    RecordingTarget, init_git_dir, no_fault, recording_watcher, test_registry, tracked_worktree,
};
use crate::watcher::WatchRegistry;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::TempDir;

/// A temp dir holding a bare `.git` directory, and its canonical root.
fn repo_dir() -> (TempDir, PathBuf) {
    let temp_dir = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(temp_dir.path().join(".git")).expect("git dir");
    let root = std::fs::canonicalize(temp_dir.path()).expect("canonical root");
    (temp_dir, root)
}

/// Paths armed for the repository at `root`.
fn armed_paths(watcher: &MultiRepoWatcher<RecordingTarget>, root: &Path) -> Vec<PathBuf> {
    watcher
        .watched_repos
        .lock()
        .expect("repos lock")
        .get(root)
        .expect("repo tracked")
        .armed
        .clone()
}

/// The canonical home directory with a `.git` directory in it.
fn home_repository() -> PathBuf {
    let home = crate::paths::home_path().expect("test home");
    std::fs::create_dir_all(home.join(".git")).expect("home git dir");
    std::fs::canonicalize(&home).expect("canonical home")
}

#[test]
fn home_repository_gets_gitdir_only_watch() {
    let home = home_repository();
    let watcher = recording_watcher(test_registry(true), no_fault());

    watcher.attach_client(1, &home).expect("attach");

    assert!(!tracked_worktree(&watcher, &home));
    assert_eq!(armed_paths(&watcher, &home), vec![home.join(".git")]);
}

#[test]
fn resync_keeps_home_repository_gitdir_only() {
    let home = home_repository();
    let watcher = recording_watcher(test_registry(true), no_fault());
    watcher.attach_client(1, &home).expect("attach");

    watcher.resync_watch_worktree();

    assert!(!tracked_worktree(&watcher, &home));
    assert_eq!(armed_paths(&watcher, &home), vec![home.join(".git")]);
    assert_eq!(watcher.watched_repo_count(), 1);
}

/// A canonical temp dir with an empty worktree root `work` in it.
fn empty_worktree() -> (TempDir, PathBuf, PathBuf) {
    let temp_dir = TempDir::new().expect("temp dir");
    let base = std::fs::canonicalize(temp_dir.path()).expect("canonical base");
    let root = base.join("work");
    std::fs::create_dir_all(&root).expect("worktree root");
    (temp_dir, base, root)
}

fn point_git_at(root: &Path, target: &Path) {
    std::fs::write(root.join(".git"), format!("gitdir: {}\n", target.display()))
        .expect(".git pointer");
}

/// Attaching from `root` must arm nothing at all.
fn assert_arms_nothing(root: &Path) {
    let watcher = recording_watcher(test_registry(true), no_fault());

    watcher.attach_client(1, root).expect("attach");

    assert_eq!(watcher.watched_repo_count(), 0, "{}", root.display());
    let guard = watcher.watcher.lock().expect("watcher lock");
    let target = guard.as_ref().expect("coordinator present");
    for path in [root, Path::new("/")] {
        assert!(!super::WatchTarget::covers(target, path));
    }
}

#[test]
fn gitdir_pointing_at_root_home_or_a_non_repository_is_not_watched() {
    let (_temp, base, root) = empty_worktree();
    let home = home_repository();
    let not_a_repo = base.join("plain");
    std::fs::create_dir_all(&not_a_repo).expect("plain dir");

    for target in [Path::new("/"), home.as_path(), not_a_repo.as_path()] {
        point_git_at(&root, target);
        assert_arms_nothing(&root);
    }
}

#[test]
fn gitdir_or_commondir_above_the_worktree_is_not_watched() {
    let (_temp, base, root) = empty_worktree();
    init_git_dir(&base);
    point_git_at(&root, &base);
    assert_arms_nothing(&root);

    // A real `.git` directory redirected by a `commondir` file.
    std::fs::remove_file(root.join(".git")).expect("remove pointer");
    init_git_dir(&root.join(".git"));
    std::fs::write(root.join(".git/commondir"), "../..\n").expect("commondir");
    assert_arms_nothing(&root);
}

#[test]
fn commondir_that_is_no_repository_is_not_watched() {
    let (_temp, base, root) = empty_worktree();
    let admin = base.join("fake");
    let elsewhere = base.join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("refs")).expect("refs");
    std::fs::create_dir_all(&admin).expect("admin dir");
    std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    point_git_at(&root, &admin);

    for common in [Path::new("/"), elsewhere.as_path()] {
        std::fs::write(admin.join("commondir"), format!("{}\n", common.display()))
            .expect("commondir");
        assert_arms_nothing(&root);
    }
}

#[cfg(unix)]
#[test]
fn git_symlink_to_root_is_not_watched() {
    let (_temp, _base, root) = empty_worktree();
    std::os::unix::fs::symlink("/", root.join(".git")).expect("symlink");

    assert_arms_nothing(&root);
}

/// Linked worktrees of a repository elsewhere, or of the bare repository they
/// are nested in, and submodule-style external gitdirs stay watched.
#[test]
fn legitimate_external_git_directories_are_watched() {
    let (_temp, base, submodule) = empty_worktree();
    let module = base.join("main/.git/modules/work");
    init_git_dir(&module);
    point_git_at(&submodule, &module);

    let common = base.join("bare.git");
    init_git_dir(&common);
    let link = |root: &Path, name: &str| {
        let admin = common.join("worktrees").join(name);
        std::fs::create_dir_all(&admin).expect("admin dir");
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
        std::fs::write(admin.join("commondir"), "../..\n").expect("commondir");
        std::fs::create_dir_all(root).expect("worktree root");
        point_git_at(root, &admin);
        admin
    };
    let sibling = base.join("sibling");
    let sibling_admin = link(&sibling, "sibling");
    let nested = common.join("nested");
    let nested_admin = link(&nested, "nested");

    for (root, git_dir) in [
        (submodule, module),
        (sibling, sibling_admin),
        (nested, nested_admin),
    ] {
        let watcher = recording_watcher(test_registry(true), no_fault());
        watcher.attach_client(1, &root).expect("attach");
        assert_eq!(
            armed_paths(&watcher, &root),
            vec![git_dir, root.clone()],
            "{}",
            root.display()
        );
    }
}

#[test]
fn rejected_repository_is_not_watched() {
    let (_temp, root) = repo_dir();
    let registry = test_registry(true);
    registry.set_repo_filter(Arc::new(|_root: &Path| false));
    let watcher = recording_watcher(registry, no_fault());

    watcher.attach_client(1, &root).expect("attach");

    assert_eq!(watcher.watched_repo_count(), 0);
}

#[test]
fn unlisted_git_segment_rejects_every_repo() {
    let (_temp, root) = repo_dir();
    let mut config = crate::config::Config::default();
    config
        .ui
        .enabled_segments
        .retain(|segment| segment != "git");
    let registry = test_registry(true);
    registry.set_repo_filter(crate::agent::events::git_repo_filter(&config));
    let watcher = recording_watcher(registry, no_fault());

    watcher.attach_client(1, &root).expect("attach");

    assert_eq!(watcher.watched_repo_count(), 0);
}

#[test]
fn attaching_into_a_rejected_repository_detaches_the_previous_one() {
    let (_allowed_temp, allowed) = repo_dir();
    let (_rejected_temp, rejected) = repo_dir();
    let registry = test_registry(true);
    let rejected_root = rejected.clone();
    registry.set_repo_filter(Arc::new(move |root: &Path| root != rejected_root));
    let watcher = recording_watcher(registry, no_fault());

    watcher.attach_client(7, &allowed).expect("attach allowed");
    assert_eq!(watcher.watched_roots(), vec![allowed]);

    watcher
        .attach_client(7, &rejected)
        .expect("attach rejected");

    assert_eq!(watcher.watched_repo_count(), 0);
    assert_eq!(watcher.client_pids(), Vec::<u32>::new());
}

#[test]
fn resync_repo_filter_tears_down_rejected_and_arms_allowed() {
    let (_temp, root) = repo_dir();
    let registry: Arc<WatchRegistry> = test_registry(true);
    let skipped = Arc::new(AtomicBool::new(false));
    let skipped_for_filter = Arc::clone(&skipped);
    registry.set_repo_filter(Arc::new(move |_root: &Path| {
        !skipped_for_filter.load(Ordering::Relaxed)
    }));
    let watcher = recording_watcher(registry, no_fault());
    let clients = vec![(3_u32, root.clone())];
    watcher.attach_client(3, &root).expect("attach");
    assert_eq!(watcher.watched_repo_count(), 1);

    skipped.store(true, Ordering::Relaxed);
    watcher.resync_repo_filter(&clients);
    assert_eq!(watcher.watched_repo_count(), 0);
    assert!(!watcher.registry().root_is_registered(&root));

    skipped.store(false, Ordering::Relaxed);
    watcher.resync_repo_filter(&clients);
    assert_eq!(watcher.watched_repo_count(), 1);
    assert_eq!(
        watcher.client_pids().into_iter().collect::<HashSet<_>>(),
        HashSet::from([3])
    );
}
