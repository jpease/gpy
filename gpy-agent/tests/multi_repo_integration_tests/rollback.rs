use super::*;

/// An unreadable directory, made readable again on drop so `TempDir` cleanup
/// works. inotify needs read permission to watch it.
#[cfg(target_os = "linux")]
struct UnreadableDir(PathBuf);

#[cfg(target_os = "linux")]
impl UnreadableDir {
    fn create(dir: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;

        fs::create_dir_all(dir.join("sub")).expect("create locked dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).expect("lock dir");
        Self(dir)
    }
}

#[cfg(target_os = "linux")]
impl Drop for UnreadableDir {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;

        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// inotify stops a recursive watch at the first unreadable directory without
/// undoing earlier ones; that partial tree must not keep delivering events.
#[cfg(target_os = "linux")]
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn failed_recursive_watch_leaves_no_live_watches_after_unregister() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("skipped: root bypasses the EACCES that fails the recursive watch");
        return;
    }
    let temp = tempdir().expect("create temp dir");
    let repo = fs::canonicalize(create_git_repo(temp.path(), "partial")).expect("canonical repo");
    for index in 0_u8..5_u8 {
        fs::create_dir_all(repo.join(format!("dir{index}"))).expect("create subdirectory");
    }
    let _locked = UnreadableDir::create(repo.join("locked"));

    // Stays registered throughout: once its probe lands after the unregister,
    // every event queued for `repo` before it has flushed.
    let sentinel =
        fs::canonicalize(create_git_repo(temp.path(), "sentinel")).expect("canonical sentinel");

    let (watcher, events) = recording_watcher();
    let pid = std::process::id();
    watcher
        .attach_client(pid, &repo)
        .expect("register degraded repo");
    watcher
        .attach_client(pid + 1, &sentinel)
        .expect("register sentinel repo");
    arm_watch(&events, &[&sentinel]);

    git(&repo, &["checkout", "-q", "-b", "feature"]);
    assert!(
        wait_for_repo(&events, &repo, Duration::from_secs(10)),
        "the degraded repository must still hear its .git while registered"
    );

    watcher.unregister_client(pid);
    arm_watch(&events, &[&sentinel]);

    fs::write(repo.join("README.md"), b"after unregister\n").expect("edit root file");
    fs::write(repo.join("dir0").join("x.txt"), b"x\n").expect("create nested file");
    thread::sleep(ABSENCE_WINDOW);

    assert_eq!(
        wake_count(&events, &repo),
        0,
        "no watch may outlive the repository's last client, got: {:?}",
        events.lock().unwrap()
    );
}

/// Rolling back a partial recursive watch drops a nested repo's descriptors
/// too; they must be re-armed, and the outer partial tree stay gone.
#[cfg(target_os = "linux")]
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn failed_recursive_watch_rollback_keeps_nested_repo_events() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("skipped: root bypasses the EACCES that fails the recursive watch");
        return;
    }
    let temp = tempdir().expect("create temp dir");
    let (outer, inner) = nested_repos(temp.path());
    let _locked = UnreadableDir::create(outer.join("locked"));

    let (watcher, events) = recording_watcher();
    let inner_pid = std::process::id();
    let outer_pid = inner_pid + 1;
    watcher
        .attach_client(inner_pid, &inner)
        .expect("register inner");
    watcher
        .attach_client(outer_pid, &outer)
        .expect("register degraded outer");
    arm_watch(&events, &[&inner]);
    watcher.unregister_client(outer_pid);
    arm_watch(&events, &[&inner]);

    fs::write(outer.join("README.md"), b"after unregister\n").expect("edit outer file");
    fs::write(inner.join("README.md"), b"changed content here\n").expect("edit inner file");
    let inner_heard = wait_for_repo(&events, &inner, Duration::from_secs(20));
    thread::sleep(ABSENCE_WINDOW);

    let delivered = events.lock().unwrap().clone();
    assert!(
        inner_heard,
        "the nested repository registered earlier must keep its events after the outer \
         repository's failed watch is rolled back, got: {delivered:?}"
    );
    assert!(
        !delivered.contains(&outer),
        "the outer repository's partial watch must not outlive its last client, \
         got: {delivered:?}"
    );
}
