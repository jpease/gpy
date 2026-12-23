use super::*;

#[test]
fn test_multi_repo_concurrent_registration() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "repo1");
    let repo2 = create_git_repo(temp_path, "repo2");
    let repo3 = create_git_repo(temp_path, "repo3");

    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);

    let callback = Box::new(move |event: DebouncedEvent| {
        events_clone.lock().unwrap().push(event.event);
    });

    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(callback)
        .build()
        .expect("create watcher");

    watcher.attach_client(1001, &repo1).expect("register repo1");
    watcher.attach_client(1002, &repo2).expect("register repo2");
    watcher.attach_client(1003, &repo3).expect("register repo3");

    assert_eq!(watcher.watched_repo_count(), 3);
}

#[test]
fn test_multi_repo_same_relative_path() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "project_a");
    let repo2 = create_git_repo(temp_path, "project_b");

    let src1 = repo1.join("src");
    let src2 = repo2.join("src");
    fs::create_dir_all(&src1).expect("create src1");
    fs::create_dir_all(&src2).expect("create src2");
    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(Box::new(|_event: DebouncedEvent| {}))
        .build()
        .expect("create watcher");

    watcher.attach_client(3001, &src1).expect("register src1");
    watcher.attach_client(3002, &src2).expect("register src2");

    assert_eq!(watcher.watched_repo_count(), 2);
}

#[test]
fn test_multi_repo_unregistration() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "temp_repo1");
    let repo2 = create_git_repo(temp_path, "temp_repo2");
    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(Box::new(|_event: DebouncedEvent| {}))
        .build()
        .expect("create watcher");

    watcher.attach_client(4001, &repo1).expect("register repo1");
    watcher.attach_client(4002, &repo2).expect("register repo2");

    assert_eq!(watcher.watched_repo_count(), 2);

    watcher.unregister_client(4001);
    assert_eq!(watcher.watched_repo_count(), 1);
}

#[test]
fn test_client_directory_multi_repo_tracking() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "tracking_repo1");
    let repo2 = create_git_repo(temp_path, "tracking_repo2");
    let repo3 = create_git_repo(temp_path, "tracking_repo3");

    let client_dir = ClientDirectory::new();

    client_dir.register(5001, Some(repo1.clone()));
    client_dir.register(5002, Some(repo1)); // Two clients in repo1
    client_dir.register(5003, Some(repo2));
    client_dir.register(5004, Some(repo3));

    assert_eq!(client_dir.len(), 4);

    assert!(!client_dir.is_empty());
}

#[test]
fn test_client_directory_repo_boundary() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo1 = create_git_repo(temp_path, "boundary_repo1");
    let repo2 = create_git_repo(temp_path, "boundary_repo2");

    let client_dir = ClientDirectory::new();

    client_dir.register(6001, Some(repo1.clone()));
    client_dir.register(6002, Some(repo2.clone()));

    assert_eq!(client_dir.len(), 2);

    client_dir.notify_repaint(Some(&repo1));
    client_dir.notify_repaint(Some(&repo2));
}

#[test]
fn test_multi_repo_scalability() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(Box::new(|_event: DebouncedEvent| {}))
        .build()
        .expect("create watcher");

    #[allow(clippy::used_underscore_binding)]
    let mut _repos = Vec::new();
    for i in 0..10 {
        let repo = create_git_repo(temp_path, &format!("scalability_repo{i}"));
        watcher
            .attach_client(7000 + i, &repo)
            .expect("register repo");
        _repos.push(repo);
    }

    assert_eq!(watcher.watched_repo_count(), 10);
}

#[test]
fn test_multi_repo_rapid_registration() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let repo = create_git_repo(temp_path, "rapid_reg_repo");

    let watcher = Arc::new(
        MultiRepoWatcher::builder()
            .config(WatcherConfig::default())
            .callback(Box::new(|_event: DebouncedEvent| {}))
            .build()
            .expect("create watcher"),
    );

    let handles: Vec<_> = (0..20)
        .map(|i| {
            let watcher_clone = Arc::clone(&watcher);
            let repo_clone = repo.clone();
            thread::spawn(move || {
                watcher_clone
                    .attach_client(8000 + i, &repo_clone)
                    .expect("register client");
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("thread should complete");
    }

    assert_eq!(watcher.watched_repo_count(), 1);
}

/// inotify watches an inode: a repository deleted and recreated at the same
/// path is watched again once any client enters it, even when Linux gives the
/// new `.git` the freed inode number.
#[cfg(target_os = "linux")]
#[test]
fn a_repo_recreated_at_the_same_path_is_watched_again() {
    use std::os::unix::fs::MetadataExt as _;

    let temp = tempdir().expect("create temp dir");
    let base = fs::canonicalize(temp.path()).expect("canonical base");
    let repo = create_git_repo(&base, "recreated");
    let git_dir = repo.join(".git");
    let inode = || fs::metadata(&git_dir).expect("stat .git").ino();
    let (watcher, events) = recording_watcher();
    watcher.attach_client(1, &repo).expect("first client");
    arm_watch(&events, &[&repo]);

    let before = inode();
    fs::remove_dir_all(&repo).expect("delete the repository");
    create_git_repo(&base, "recreated");
    if inode() != before {
        eprintln!("note: this filesystem did not reuse the inode of .git");
    }
    watcher.attach_client(2, &repo).expect("second client");

    // Panics unless a write in the new tree is delivered.
    arm_watch(&events, &[&repo]);
}

#[test]
fn test_multi_repo_nested_repos() {
    let temp = tempdir().expect("create temp dir");
    let temp_path = temp.path();

    let outer_repo = create_git_repo(temp_path, "outer_repo");

    let nested_repo = outer_repo.join("nested");
    fs::create_dir_all(&nested_repo).expect("create nested dir");

    git_init(&nested_repo);

    let watcher = MultiRepoWatcher::builder()
        .config(WatcherConfig::default())
        .callback(Box::new(|_event: DebouncedEvent| {}))
        .build()
        .expect("create watcher");

    watcher
        .attach_client(9001, &outer_repo)
        .expect("register outer");
    watcher
        .attach_client(9002, &nested_repo)
        .expect("register nested");

    assert_eq!(watcher.watched_repo_count(), 2);
}
