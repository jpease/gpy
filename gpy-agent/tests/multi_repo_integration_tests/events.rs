use super::*;

#[test]
fn test_multi_repo_event_isolation() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "isolated_repo1");
    let repo2 = create_git_repo(temp_path, "isolated_repo2");

    // Canonicalize: macOS resolves /var -> /private/var.
    let canonical_repo1 = fs::canonicalize(&repo1).expect("canonicalize repo1");
    let canonical_repo2 = fs::canonicalize(&repo2).expect("canonicalize repo2");

    let events: Arc<Mutex<Vec<DebouncedEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);

    let callback = Box::new(move |event: DebouncedEvent| {
        events_clone.lock().unwrap().push(event);
    });

    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(callback)
        .build()
        .expect("create watcher");

    watcher.attach_client(2001, &repo1).expect("register repo1");
    watcher.attach_client(2002, &repo2).expect("register repo2");

    // Arming produces legitimate events for both repos (Linux delivers `git init`
    // directory events late). They flush ahead of a probe write in each repo, so
    // drop everything once both probes land. Only repo1 writes may not leak
    // into repo2.
    let roots = [canonical_repo1.as_path(), canonical_repo2.as_path()];
    prime_watch(
        || {
            for root in roots {
                fs::write(root.join(ARM_PROBE), b"probe").expect("write arm probe");
            }
        },
        || {
            let seen = events.lock().unwrap();
            roots.iter().all(|root| {
                seen.iter()
                    .any(|event| is_probe(event) && event.repo == *root)
            })
        },
    );
    events.lock().unwrap().clear();

    create_and_stage_file(&repo1, "file_in_repo1.txt", "content");
    assert!(
        wait_until(Duration::from_secs(10), Duration::from_millis(50), || {
            events.lock().unwrap().iter().any(|event| !is_probe(event))
        }),
        "staging a file in repo1 should produce an event"
    );

    let captured_events = events.lock().unwrap();

    for event in captured_events.iter().filter(|event| !is_probe(event)) {
        let FileEvent::Git { paths } = &event.event else {
            continue;
        };
        for path in paths.as_slice().into_iter().flatten() {
            let canonical_event_path = fs::canonicalize(path)
                .or_else(|_| fs::canonicalize(path.parent().unwrap_or(path)))
                .unwrap_or_else(|_| path.clone());

            assert!(
                canonical_event_path.starts_with(&canonical_repo1),
                "Event path should be in repo1: {path:?} (canonical: {canonical_event_path:?}, repo1: {canonical_repo1:?})"
            );
            assert!(
                !canonical_event_path.starts_with(&canonical_repo2),
                "Event should not be in repo2: {path:?}"
            );
        }
    }
}

#[test]
fn test_multi_repo_symlink_handling() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let temp = tempdir().expect("create temp dir");
        let temp_path = temp.path();

        let real_repo = create_git_repo(temp_path, "real_repo");
        let symlink_path = temp_path.join("symlink_to_repo");

        symlink(&real_repo, &symlink_path).expect("create symlink");

        let watcher = MultiRepoWatcher::builder()
            .config(WatcherConfig::default())
            .callback(Box::new(|_event: DebouncedEvent| {}))
            .build()
            .expect("create watcher");

        watcher
            .attach_client(10001, &real_repo)
            .expect("register real");
        watcher
            .attach_client(10002, &symlink_path)
            .expect("register symlink");

        // Symlink and real path resolve to one watch.
        assert_eq!(watcher.watched_repo_count(), 1);
    }
}

// One shared notify watcher serves all repos; on macOS adding repo2 restarts
// the FSEventStream armed for repo1, and a fresh stream can miss its first
// event under load. The file_serial group keeps bootstraps from overlapping.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn test_multi_repo_concurrent_events() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "concurrent_repo1");
    let repo2 = create_git_repo(temp_path, "concurrent_repo2");

    // `DebouncedEvent::repo` is canonical; compare like with like.
    let repo1_canonical = fs::canonicalize(&repo1).expect("canonicalize repo1");
    let repo2_canonical = fs::canonicalize(&repo2).expect("canonicalize repo2");

    let events: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);

    let callback = Box::new(move |event: DebouncedEvent| {
        events_clone.lock().unwrap().push(event.repo);
    });

    let watcher = Arc::new(
        MultiRepoWatcher::builder()
            .config(WatcherConfig::default())
            .callback(callback)
            .build()
            .expect("create watcher"),
    );

    watcher
        .attach_client(11001, &repo1)
        .expect("register repo1");
    watcher
        .attach_client(11002, &repo2)
        .expect("register repo2");

    let handle1 = thread::spawn(move || {
        create_and_stage_file(&repo1, "file1.txt", "data1");
    });

    let handle2 = thread::spawn(move || {
        create_and_stage_file(&repo2, "file2.txt", "data2");
    });

    handle1.join().expect("thread1 complete");
    handle2.join().expect("thread2 complete");

    let saw_both = wait_until(Duration::from_secs(10), Duration::from_millis(100), || {
        let seen = events.lock().unwrap();
        seen.contains(&repo1_canonical) && seen.contains(&repo2_canonical)
    });

    assert!(
        saw_both,
        "Should receive events from both repos, got: {:?}",
        events.lock().unwrap()
    );
}

// Submodule / linked-worktree gitdirs live outside the working tree
// (`.git/modules/<name>`, `.git/worktrees/<name>`), so `classify_event` must
// attribute them itself or the prompt stays stale until reconcile.

/// A submodule branch switch must surface a git event attributed to the
/// submodule's *working root* (not the superproject).
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_branch_change_attributes_to_submodule_working_root() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let sub_source = create_git_repo(temp_path, "sub_source");
    let super_repo = create_git_repo(temp_path, "super_repo");

    // Local file protocol: no network.
    let sub_source_url = sub_source.to_str().expect("utf-8 path");
    git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            sub_source_url,
            "sub",
        ],
    );
    let sub_wd = super_repo.join("sub");
    git(&sub_wd, &["config", "core.fsmonitor", "false"]);
    assert_external_gitdir(&sub_wd);

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &sub_wd)
        .expect("register submodule client");

    let canonical_sub = fs::canonicalize(&sub_wd).expect("canonicalize submodule root");

    arm_watch(&events, &[&canonical_sub]);

    git(&sub_wd, &["checkout", "-b", "other"]);

    assert!(
        wait_for_repo(&events, &canonical_sub, Duration::from_secs(10)),
        "submodule branch switch must trigger a refresh attributed to the submodule working root"
    );
}

/// A linked-worktree branch switch must surface a git event attributed to the
/// worktree's *working root* (not the main working tree).
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn linked_worktree_branch_change_attributes_to_worktree_working_root() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let super_repo = create_git_repo(temp_path, "wt_super");
    let wt_wd = temp_path.join("wt_linked");

    git(
        &super_repo,
        &[
            "worktree",
            "add",
            "-b",
            "wtbranch",
            wt_wd.to_str().expect("utf-8 path"),
        ],
    );
    git(&wt_wd, &["config", "core.fsmonitor", "false"]);
    assert_external_gitdir(&wt_wd);

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &wt_wd)
        .expect("register worktree client");

    let canonical_wt = fs::canonicalize(&wt_wd).expect("canonicalize worktree root");

    arm_watch(&events, &[&canonical_wt]);

    git(&wt_wd, &["checkout", "-b", "other2"]);

    assert!(
        wait_for_repo(&events, &canonical_wt, Duration::from_secs(10)),
        "worktree branch switch must trigger a refresh attributed to the worktree working root"
    );
}

/// An ordinary repo's `.git` change is attributed to its own root.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn ordinary_repo_head_change_still_triggers() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo = create_git_repo(temp_path, "ordinary_repo");
    assert!(repo.join(".git").is_dir(), "ordinary repo has a .git dir");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &repo)
        .expect("register ordinary client");

    let canonical_repo = fs::canonicalize(&repo).expect("canonicalize repo root");

    arm_watch(&events, &[&canonical_repo]);

    git(&repo, &["checkout", "-b", "feature"]);

    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(10)),
        "an ordinary repo's HEAD change must still trigger a refresh for its own root"
    );
}
