use super::super::*;
use super::{Arc, DebouncedEvent, Duration, TempDir, test_registry};
#[cfg(unix)]
use super::{silent_watcher, temp_repo};

/// Real notify watcher: a nested `.git` must get one recursive watch, since a
/// second macOS `watch_directory` rebuilds the `FSEventStream` and can drop events.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn worktree_level_file_creation_is_delivered() {
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();
    let status = std::process::Command::new("git")
        .arg("init")
        .current_dir(repo_root)
        .status()
        .expect("git init");
    assert!(status.success(), "git init should succeed");
    std::process::Command::new("git")
        .args(["config", "core.fsmonitor", "false"])
        .current_dir(repo_root)
        .status()
        .expect("disable fsmonitor");

    let events: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);

    let watcher = MultiRepoWatcher::builder()
        .registry(test_registry(true))
        .callback(Box::new(move |event: DebouncedEvent| {
            events_clone.lock().unwrap().push(event.repo);
        }))
        .build()
        .expect("create watcher");

    watcher
        .attach_client(std::process::id(), repo_root)
        .expect("register client");

    let canonical_root = std::fs::canonicalize(repo_root).expect("canonicalize repo root");

    std::thread::sleep(Duration::from_millis(100));
    std::fs::write(repo_root.join("untracked.txt"), b"content").expect("write worktree-level file");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut delivered = false;
    while std::time::Instant::now() < deadline {
        if events.lock().unwrap().contains(&canonical_root) {
            delivered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    assert!(
        delivered,
        "worktree-level file creation should be delivered through the real watcher"
    );
}

/// `mkdir` + immediate write must surface an event without the reconcile.
/// Best-effort; the deterministic proof is in `filesystem.rs`.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn mkdir_then_immediate_write_is_delivered() {
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();
    let status = std::process::Command::new("git")
        .arg("init")
        .current_dir(repo_root)
        .status()
        .expect("git init");
    assert!(status.success(), "git init should succeed");
    std::process::Command::new("git")
        .args(["config", "core.fsmonitor", "false"])
        .current_dir(repo_root)
        .status()
        .expect("disable fsmonitor");

    let events: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);

    let watcher = MultiRepoWatcher::builder()
        .registry(test_registry(true))
        .callback(Box::new(move |event: DebouncedEvent| {
            events_clone.lock().unwrap().push(event.repo);
        }))
        .build()
        .expect("create watcher");

    watcher
        .attach_client(std::process::id(), repo_root)
        .expect("register client");

    let canonical_root = std::fs::canonicalize(repo_root).expect("canonicalize repo root");

    std::thread::sleep(Duration::from_millis(100));

    // Write before the OS has necessarily armed the new subdirectory.
    let new_dir = repo_root.join("newmod");
    std::fs::create_dir_all(&new_dir).expect("create subdir");
    std::fs::write(new_dir.join("mod.rs"), b"pub fn f() {}\n").expect("write file in subdir");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut delivered = false;
    while std::time::Instant::now() < deadline {
        if events.lock().unwrap().contains(&canonical_root) {
            delivered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    assert!(
        delivered,
        "mkdir + immediate file write should surface a git event for the repo"
    );
}

/// Re-register after `.git` recreation (new inode) must re-arm. Swapped via
/// `rename` because Linux often reuses a just-freed inode number.
#[cfg(unix)]
#[test]
fn recreated_gitdir_rearms_watch_on_reregister() {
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
        .expect("repo tracked after first registration")
        .git_dir_id;
    assert!(first_id.is_some(), "unix identity should be captured");

    // Coexisting dirs guarantee distinct inodes (see doc comment).
    let replacement = repo_root.join(".git-replacement");
    std::fs::create_dir_all(&replacement).unwrap();
    std::fs::remove_dir_all(repo_root.join(".git")).unwrap();
    std::fs::rename(&replacement, repo_root.join(".git")).unwrap();

    watcher.attach_client(1, repo_root).unwrap();

    let second_id = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&canonical_root)
        .expect("repo still tracked after re-register")
        .git_dir_id;

    assert_ne!(
        first_id, second_id,
        "recreated gitdir must update the tracked identity (watch re-armed)"
    );
    assert_eq!(
        watcher.watched_repo_count(),
        1,
        "repo should remain tracked exactly once after re-arm"
    );
}
