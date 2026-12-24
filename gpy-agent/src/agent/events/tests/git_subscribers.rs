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

/// A repository nested in another, each at its canonical root.
fn nested_repos() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (tmp, outer) = create_temp_repo();
    let nested = outer.join("nested");
    fs::create_dir_all(&nested).expect("create nested dir");
    assert!(git_in(&nested, &["init", "-q"]), "git init failed");
    assert!(git_in(&nested, &["config", "core.fsmonitor", "false"]));
    (tmp, outer, nested)
}

#[test]
fn a_shell_in_a_nested_repository_does_not_subscribe_to_the_outer_one() {
    let (_tmp, outer, nested) = nested_repos();
    let ctx = make_agent_context();
    ctx.registry.register(4242, Some(nested.clone()));

    assert!(!git_event_skipped(&ctx, &nested), "control: its own");
    assert!(git_event_skipped(&ctx, &outer));
}

#[test]
fn a_shell_in_the_outer_repository_does_not_subscribe_to_a_nested_one() {
    let (_tmp, outer, nested) = nested_repos();
    let ctx = make_agent_context();
    ctx.registry.register(4242, Some(outer.clone()));

    assert!(!git_event_skipped(&ctx, &outer), "control: its own");
    assert!(git_event_skipped(&ctx, &nested));
}

/// A context whose registry records rings, with a shell in each of `dirs`:
/// 1 in the first, 2 in the second. Renders git only, so no language job rings.
#[cfg(unix)]
fn recording_context(
    dirs: [&Path; 2],
) -> (AgentContext, Arc<Mutex<std::collections::BTreeSet<u32>>>) {
    let mut config = Config::default();
    config.ui.enabled_segments = vec!["git".to_owned()];
    let manager = crate::config::manager::ConfigManager::from_config(config).expect("config");
    let (registry, rung) = ClientDirectory::recording_rings();
    for (pid, dir) in (1_u32..).zip(dirs) {
        registry.register_with_started_at_for_test(pid, Some(dir.to_path_buf()), None);
    }
    let ctx = AgentContext {
        registry: registry.shared(),
        ..AgentContext::for_test(Arc::new(manager))
    };
    (ctx, rung)
}

/// The report behind #341: the status of a nested repository changes, and the
/// shell in the repository around it is left alone, and the other way round.
#[cfg(unix)]
#[test]
fn a_status_change_rings_only_the_shells_of_its_repository() {
    let (_tmp, outer, nested) = nested_repos();
    let (ctx, rung) = recording_context([&outer, &nested]);
    let rung_by = |repo: &Path| {
        fs::write(repo.join("new.txt"), "x\n").expect("write file");
        rung_by_event(&ctx, &rung, &whole_repo_event(repo))
    };

    assert_eq!(rung_by(&nested), [2]);
    assert_eq!(rung_by(&outer), [1]);
}

/// A submodule edit changes the superproject's status too: the watcher sends
/// the superproject an event of its own, which rings its shell.
#[cfg(unix)]
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn a_submodule_edit_still_rings_the_superproject_shell() {
    let (_source, _tmp, superproject) = super::incremental_oracle::repo_with_submodule();
    let submodule = superproject.join("sub");
    let (ctx, rung) = recording_context([&superproject, &submodule]);
    let watcher = create_watcher(WatcherConfig::default(), &ctx).expect("create watcher");
    for (pid, dir) in (1_u32..).zip([&superproject, &submodule]) {
        watcher.attach_client(pid, dir).expect("attach");
    }

    // Each edit differs from the last scan's, and is repeated until the
    // watch is live and git has said that `sub` is a submodule.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut edits = 0_u32;
    while rung.lock().expect("rings").len() < 2 && Instant::now() < deadline {
        edits = edits.saturating_add(1);
        if edits.is_multiple_of(2) {
            assert!(git_in(&submodule, &["checkout", "-q", "--", "s.txt"]));
        } else {
            fs::write(submodule.join("s.txt"), format!("{edits}\n")).expect("edit");
        }
        thread::sleep(Duration::from_secs(1));
    }
    watcher.stop();
    let pids: Vec<u32> = rung.lock().expect("rings").iter().copied().collect();
    assert_eq!(pids, [1, 2]);
}

#[test]
/// `cwd: None` subscribes to every repo, as it is rung for every repo.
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

/// Handle `event`, then return the shells it rang.
#[cfg(unix)]
fn rung_by_event(
    ctx: &AgentContext,
    rung: &Mutex<std::collections::BTreeSet<u32>>,
    event: &DebouncedEvent,
) -> Vec<u32> {
    rung.lock().expect("rings").clear();
    handle_file_event(ctx, event, &ctx.config_manager.get());
    rung.lock().expect("rings").iter().copied().collect()
}

/// An ignored nested repository, clean and on the same branch as the outer
/// one, is deleted: git answers there with the outer status, which equals the
/// old one. Its shell must still be rung, once, or it would keep missing the
/// changes of the outer repository it is in now.
#[cfg(unix)]
#[test]
fn deleting_a_repository_rings_its_shell_even_if_the_outer_one_looks_the_same() {
    for by_path in [false, true] {
        let (_tmp, outer, nested) = nested_repos();
        fs::write(outer.join(".gitignore"), "nested/\n").expect("write .gitignore");
        commit_all(&outer);
        fs::write(nested.join("f"), "f\n").expect("write f");
        commit_all(&nested);
        let (ctx, rung) = recording_context([&outer, &nested]);
        let whole = |repo: &Path| rung_by_event(&ctx, &rung, &whole_repo_event(repo));
        assert_eq!(whole(&outer), [1]);
        assert_eq!(whole(&nested), [2]);
        assert_eq!(whole(&nested), Vec::<u32>::new(), "control: unchanged");

        fs::remove_dir_all(nested.join(".git")).expect("delete the repository");
        // The deletion may also reach the agent as an event naming files only.
        let deletion = if by_path {
            DebouncedEvent {
                event: FileEvent::Git {
                    paths: GitPaths::single(nested.join("f")),
                },
                repo: nested.clone(),
            }
        } else {
            whole_repo_event(&nested)
        };
        assert_eq!(
            rung_by_event(&ctx, &rung, &deletion),
            [2],
            "by path: {by_path}"
        );
        assert_eq!(ctx.cache.get_any(&nested), None, "not the outer status");
        assert_eq!(whole(&nested), Vec::<u32>::new(), "rung once");

        // The prompt drawn for that ring reports the directory again.
        assert!(ctx.registry.update_workspace(2, &nested));
        fs::write(outer.join("new.txt"), "x\n").expect("write new.txt");
        assert_eq!(whole(&outer), [1, 2]);

        assert!(git_in(&nested, &["init", "-q"]), "git init failed");
        assert_eq!(whole(&nested), [2], "a repository again");
        assert!(ctx.cache.get_any(&nested).is_some());
    }
}

/// A bare repository has no `.git` and is a repository all the same: the
/// status held for it stays, and refreshing it again rings nobody.
#[cfg(unix)]
#[test]
fn a_bare_repository_is_not_taken_for_a_deleted_one() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("f"), "f\n").expect("write f");
    commit_all(&repo);
    let parent = tempdir().expect("temp dir");
    let bare = fs::canonicalize(parent.path())
        .expect("canonical temp dir")
        .join("bare.git");
    assert!(git_in(parent.path(), &["init", "-q", "--bare", "bare.git"]));
    let (ctx, rung) = recording_context([&repo, &bare]);
    let _warm = rung_by_event(&ctx, &rung, &whole_repo_event(&repo));
    let status = ctx.cache.get_any(&repo).expect("a status");
    ctx.cache.set_canonical(&bare, status, HashMap::new());

    // git refuses a status without a worktree, which marks the held one stale.
    let _marked = rung_by_event(&ctx, &rung, &whole_repo_event(&bare));
    assert!(
        ctx.cache
            .get_any(&bare)
            .is_some_and(|held| held.stale_error)
    );
    assert_eq!(
        rung_by_event(&ctx, &rung, &whole_repo_event(&bare)),
        Vec::<u32>::new()
    );
    assert!(ctx.cache.get_any(&bare).is_some());
}
