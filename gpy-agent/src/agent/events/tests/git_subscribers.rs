//! Which registered clients make the watcher callback refresh a repository.

use super::*;

/// Whether the watcher callback skips a git event for `repo`.
fn git_event_skipped(ctx: &AgentContext, repo: &Path) -> bool {
    git_event_lacks_subscriber(ctx, &whole_repo_event(repo))
}

#[test]
fn unregistered_repo_git_event_is_skipped() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();

    assert!(
        git_event_skipped(&ctx, &repo),
        "a repository with no registered client must not be refreshed"
    );
}

#[test]
fn client_registered_at_repo_root_keeps_its_git_events() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    ctx.registry.register(4242, Some(repo.clone()));

    assert!(
        !git_event_skipped(&ctx, &repo),
        "a repository with a registered client must still refresh"
    );
}

#[test]
fn client_registered_inside_repo_subdirectory_keeps_its_git_events() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    ctx.registry.register(4242, Some(repo.join("src")));

    assert!(
        !git_event_skipped(&ctx, &repo),
        "a client cwd'd inside the repo must still be a subscriber"
    );
}

#[test]
fn client_registered_in_ancestor_directory_keeps_its_git_events() {
    let parent = tempdir().expect("create parent temp dir");
    let repo_dir = parent.path().join("proj");
    fs::create_dir_all(&repo_dir).expect("create repo dir");
    std::process::Command::new("git")
        .arg("init")
        .current_dir(&repo_dir)
        .output()
        .expect("git init");
    let repo = fs::canonicalize(&repo_dir).expect("canonical repo");
    let ancestor = fs::canonicalize(parent.path()).expect("canonical ancestor");

    let ctx = make_agent_context();
    ctx.registry.register(4242, Some(ancestor));

    assert!(
        !git_event_skipped(&ctx, &repo),
        "a client registered in an ancestor directory must still be a subscriber"
    );
}

#[test]
/// `cwd: None` subscribes to every repo, matching `notify_with_signal`.
fn client_with_no_workspace_keeps_every_git_event() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    ctx.registry.register(4242, None);

    assert!(
        !git_event_skipped(&ctx, &repo),
        "a client with no workspace must be treated as a subscriber for every repo"
    );
}

#[test]
fn client_registered_for_a_different_repo_does_not_count_as_a_subscriber() {
    let (_tmp_a, repo_a) = create_temp_repo();
    let (_tmp_b, repo_b) = create_temp_repo();
    let ctx = make_agent_context();
    ctx.registry.register(4242, Some(repo_a));

    assert!(
        git_event_skipped(&ctx, &repo_b),
        "a client registered for a different, unrelated repo must not count"
    );
}

#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
/// Drives the real `create_watcher` gate, observed via `ctx.cache`.
/// `file_serial`: concurrent `FSEvents` bootstraps are flaky.
fn create_watcher_skips_refresh_for_unregistered_repo_and_refreshes_registered_one() {
    /// Absence window: long enough for a gated refresh that was coming to land.
    const REFRESH_ABSENCE_WINDOW: Duration = Duration::from_secs(3);

    let (_tmp, repo) = create_temp_repo();
    // A repo with a shell registered, whose refresh proves the watch live.
    let (_sentinel_tmp, sentinel) = create_temp_repo();
    for dir in [&repo, &sentinel] {
        std::process::Command::new("git")
            .args(["config", "core.fsmonitor", "false"])
            .current_dir(dir)
            .output()
            .expect("disable fsmonitor");
    }

    let ctx = make_agent_context();
    let watcher = create_watcher(WatcherConfig::default(), &ctx).expect("create real watcher");
    // The watch registry is independent of `ctx.registry`, as in production.
    watcher
        .attach_client(std::process::id(), &repo)
        .expect("register with watcher");
    watcher
        .attach_client(std::process::id() + 1, &sentinel)
        .expect("register sentinel with watcher");
    // Nonexistent PID: `notify_repaint` prunes it via ESRCH, so the
    // sentinel is rewritten until its first refresh lands.
    let sentinel_pid = 999_998_u32;
    let sentinel_deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut probed_at: Option<std::time::Instant> = None;
    while ctx.cache.get(&sentinel).is_none() && std::time::Instant::now() < sentinel_deadline {
        if probed_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            ctx.registry.register(sentinel_pid, Some(sentinel.clone()));
            fs::write(sentinel.join("probe.txt"), "probe\n").expect("write sentinel probe");
            probed_at = Some(std::time::Instant::now());
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        ctx.cache.get(&sentinel).is_some(),
        "the watch never delivered the sentinel repo's write"
    );

    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");

    let settle_deadline = std::time::Instant::now() + REFRESH_ABSENCE_WINDOW;
    while std::time::Instant::now() < settle_deadline {
        assert!(
            ctx.cache.get(&repo).is_none(),
            "an unregistered repo must not gain a cache entry from a real watcher event"
        );
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        ctx.cache.get(&repo).is_none(),
        "an unregistered repo must not gain a cache entry from a real watcher event"
    );

    // Nonexistent PID: `notify_repaint` prunes it via ESRCH.
    let fake_pid = 999_999_u32;
    ctx.registry.register(fake_pid, Some(repo.clone()));
    fs::write(repo.join("b.txt"), "two\n").expect("write b.txt");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut populated = false;
    while std::time::Instant::now() < deadline {
        if ctx.cache.get(&repo).is_some() {
            populated = true;
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        populated,
        "a registered repo must gain a cache entry through the real watcher within the budget"
    );

    watcher.stop();
}
