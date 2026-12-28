//! The poll expansion follows the ignore rules after arming.

use super::super::ignore::settings::{RepoIgnoreSettings, git_config_changed};
use super::*;

/// Poll interval of these tests.
const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// Long enough for several polls and a rebuild; only a failure reaches it.
const REBUILD_BUDGET: Duration = Duration::from_secs(10);

/// Write `contents` to `file` every 500 ms until `done` holds or the budget
/// runs out. The poller sees a rewrite only once its whole-second mtime moves.
fn rewrite_until(file: &Path, contents: &str, mut done: impl FnMut() -> bool) -> bool {
    wait_until(REBUILD_BUDGET, || {
        std::fs::write(file, contents).expect("rewrite ignore file");
        wait_until(Duration::from_millis(500), &mut done)
    })
}

/// Whether `events` holds a whole-repository Git event for `repo`.
fn has_whole_repo_event(events: &CapturedEvents, repo: &Path) -> bool {
    events.lock().unwrap().iter().any(|pending| {
        pending.repo == repo
            && matches!(
                pending.event,
                FileEvent::Git {
                    paths: GitPaths::WholeRepo
                }
            )
    })
}

/// A directory removed from `.gitignore` after arming is polled from then on,
/// and the repository is refreshed for what changed in it unseen.
#[test]
fn poll_backend_arms_a_directory_that_stops_being_ignored() {
    let poll = PollRepo::forced_poll(POLL_INTERVAL);
    let out = poll.root.join("out");
    let sub = out.join("sub");
    let file = sub.join("f");
    std::fs::create_dir_all(&sub).expect("create out/sub");
    std::fs::write(&file, b"a\n").expect("write out/sub/f");
    let gitignore = poll.root.join(".gitignore");
    std::fs::write(&gitignore, "out/\n").expect("write .gitignore");
    poll.watcher.watch(&poll.root).expect("watch repo");
    let pruned = !armed_dirs(&poll.watcher).contains(&out);

    let armed = rewrite_until(&gitignore, "other/\n", || {
        let dirs = armed_dirs(&poll.watcher);
        dirs.contains(&out) && dirs.contains(&sub)
    });
    let refreshed = wait_until(REBUILD_BUDGET, || {
        has_whole_repo_event(&poll.events, &poll.root)
    });
    let delivered = wait_until(REBUILD_BUDGET, || {
        let mut handle = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .expect("open out/sub/f");
        std::io::Write::write_all(&mut handle, b"b\n").expect("append");
        drop(handle);
        wait_for_git_event_for(&poll.events, &file, Duration::from_millis(500))
    });

    assert!(pruned, "an ignored directory is not armed");
    assert!(armed, "a directory that stops being ignored must be armed");
    assert!(
        refreshed,
        "arming a directory must refresh the whole repository"
    );
    assert!(
        delivered,
        "an edit in the newly armed directory must arrive"
    );
}

/// A file force-added after arming gets its ignored directory polled: it is
/// tracked from then on, so its edits change `git status`.
#[test]
fn poll_backend_arms_an_ignored_directory_once_a_file_in_it_is_force_added() {
    let poll = PollRepo::forced_poll(POLL_INTERVAL);
    git_init(&poll.root);
    let out = poll.root.join("out");
    let file = out.join("f");
    std::fs::create_dir_all(&out).expect("create out");
    std::fs::write(&file, b"0\n").expect("write out/f");
    std::fs::write(poll.root.join(".gitignore"), "out/\n").expect("write .gitignore");
    git_in(&poll.root, &["add", ".gitignore"]);
    git_in(&poll.root, &["commit", "-q", "-m", "ignore out"]);
    poll.watcher.watch(&poll.root).expect("watch repo");
    let pruned = !armed_dirs(&poll.watcher).contains(&out);

    // Staged again with new content each round: the poller sees an index
    // write only once it differs from the one it last saw.
    let mut round = 0_u32;
    let armed = wait_until(REBUILD_BUDGET, || {
        round = round.saturating_add(1);
        std::fs::write(&file, format!("{round}\n")).expect("rewrite out/f");
        git_in(&poll.root, &["add", "-f", "out/f"]);
        wait_until(Duration::from_millis(500), || {
            armed_dirs(&poll.watcher).contains(&out)
        })
    });
    let delivered = wait_until(REBUILD_BUDGET, || {
        let mut handle = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .expect("open out/f");
        std::io::Write::write_all(&mut handle, b"edit\n").expect("append");
        drop(handle);
        wait_for_git_event_for(&poll.events, &file, Duration::from_millis(500))
    });

    assert!(pruned, "an ignored directory is not armed");
    assert!(armed, "the directory of a force-added file must be armed");
    assert!(delivered, "an edit to the force-added file must arrive");
}

/// A directory added to `.gitignore` after arming is no longer polled.
#[test]
fn poll_backend_releases_a_directory_that_becomes_ignored() {
    let poll = PollRepo::forced_poll(POLL_INTERVAL);
    let out = poll.root.join("out");
    let sub = out.join("sub");
    std::fs::create_dir_all(&sub).expect("create out/sub");
    let gitignore = poll.root.join(".gitignore");
    std::fs::write(&gitignore, "other/\n").expect("write .gitignore");
    poll.watcher.watch(&poll.root).expect("watch repo");
    let armed_at_first = armed_dirs(&poll.watcher).contains(&sub);

    let released = rewrite_until(&gitignore, "out/\n", || {
        !armed_dirs(&poll.watcher)
            .iter()
            .any(|dir| dir.starts_with(&out))
    });
    let dirs = armed_dirs(&poll.watcher);

    assert!(armed_at_first, "a directory nothing ignores is armed");
    assert!(
        released,
        "a directory that becomes ignored must be released"
    );
    assert!(dirs.contains(&poll.root), "the root itself must stay armed");
    assert_eq!(
        dirs,
        all_targets(&poll.watcher),
        "the armed set must equal the registrations' targets"
    );
}

/// A directory that stops being ignored joins the expansion of every root
/// above it, and stays armed until both release it.
#[test]
fn poll_rebuild_is_held_by_every_covering_root() {
    let poll = PollRepo::forced_poll(POLL_INTERVAL);
    let inner = poll.root.join("inner");
    let out = inner.join("out");
    std::fs::create_dir_all(&out).expect("create inner/out");
    let gitignore = inner.join(".gitignore");
    std::fs::write(&gitignore, "out/\n").expect("write inner/.gitignore");
    poll.watcher.watch(&poll.root).expect("watch outer");
    poll.watcher.watch(&inner).expect("watch inner");

    let held_by_both = rewrite_until(&gitignore, "other/\n", || {
        poll_targets_of(&poll.watcher, &poll.root).contains(&out)
            && poll_targets_of(&poll.watcher, &inner).contains(&out)
    });
    let consistent = armed_dirs(&poll.watcher) == all_targets(&poll.watcher);

    poll.watcher.unwatch(&poll.root).expect("unwatch outer");
    let kept = armed_dirs(&poll.watcher).contains(&out);
    poll.watcher.unwatch(&inner).expect("unwatch inner");
    let left = armed_dirs(&poll.watcher);

    assert!(
        held_by_both,
        "the directory must join both the outer and the inner expansion"
    );
    assert!(
        consistent,
        "the armed set must equal the registrations' targets"
    );
    assert!(
        kept,
        "unwatching the outer root must keep the inner root's directory armed"
    );
    assert!(
        left.is_empty(),
        "releasing both roots must unarm it, got: {left:?}"
    );
}

/// A directory the global excludes file ignored is polled once the
/// repository's config names another file.
#[test]
fn poll_backend_arms_a_directory_after_the_excludes_file_changes() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let root = std::fs::canonicalize(dir.path())
        .expect("canonicalize")
        .join("repo");
    let out = root.join("out");
    std::fs::create_dir_all(root.join(".git")).expect("git dir");
    std::fs::create_dir_all(&out).expect("create out");
    let excludes = root.with_file_name("excludes");
    std::fs::write(&excludes, "out/\n").expect("write excludes file");
    let switched = Arc::new(AtomicBool::new(false));
    let switched_for_source = Arc::clone(&switched);
    let ignore = IgnoreCaches::with_sources(
        Arc::new(|_: &Path| Some(Vec::new())),
        Arc::new(move |_: &Path| {
            Some(RepoIgnoreSettings {
                excludes_file: (!switched_for_source.load(Ordering::SeqCst))
                    .then(|| excludes.clone()),
                ignore_case: false,
            })
        }),
    );
    let registry = configure_registry(
        WatchRegistry::with_ignore(ignore),
        true,
        HashSet::from([root.clone()]),
    );
    let (callback, _events) = recording_callback();
    let watcher = FileSystemWatcher::with_fallback_policy(
        callback,
        Some(Arc::clone(&registry)),
        TEST_FOLLOWUP_DELAY,
        no_op_scheduler(),
        FallbackPolicy::ForcePoll {
            poll_interval: POLL_INTERVAL,
        },
    )
    .expect("create watcher");
    watcher.watch(&root).expect("watch repo");
    let pruned = !armed_dirs(&watcher).contains(&out);

    switched.store(true, Ordering::SeqCst);
    git_config_changed(&root.join(".git").join("config"), &registry);
    let armed = wait_until(REBUILD_BUDGET, || armed_dirs(&watcher).contains(&out));

    assert!(pruned, "a globally ignored directory is not armed");
    assert!(armed, "it must be armed once no excludes file names it");
}

/// The edit of an ignore file may be among dropped events. Here it is one no
/// watch reports, so nothing else rebuilds the expansion.
#[test]
fn poll_backend_rebuilds_its_expansion_after_dropped_events() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let root = std::fs::canonicalize(dir.path())
        .expect("canonicalize")
        .join("repo");
    let out = root.join("out");
    std::fs::create_dir_all(root.join(".git")).expect("git dir");
    std::fs::create_dir_all(&out).expect("create out");
    let excludes = root.with_file_name("excludes");
    std::fs::write(&excludes, "out/\n").expect("write excludes file");
    let excludes_for_source = excludes.clone();
    let ignore = IgnoreCaches::with_sources(
        Arc::new(|_: &Path| Some(Vec::new())),
        Arc::new(move |_: &Path| {
            Some(RepoIgnoreSettings {
                excludes_file: Some(excludes_for_source.clone()),
                ignore_case: false,
            })
        }),
    );
    let registry = configure_registry(
        WatchRegistry::with_ignore(ignore),
        true,
        HashSet::from([root.clone()]),
    );
    let (callback, _events) = recording_callback();
    let watcher = FileSystemWatcher::with_fallback_policy(
        callback,
        Some(registry),
        TEST_FOLLOWUP_DELAY,
        no_op_scheduler(),
        FallbackPolicy::ForcePoll {
            poll_interval: POLL_INTERVAL,
        },
    )
    .expect("create watcher");
    watcher.watch(&root).expect("watch repo");
    let pruned = !armed_dirs(&watcher).contains(&out);

    std::fs::write(&excludes, "another-directory/\n").expect("rewrite excludes file");
    watcher.report_dropped_events();
    let armed = wait_until(REBUILD_BUDGET, || armed_dirs(&watcher).contains(&out));

    assert!(pruned, "a globally ignored directory is not armed");
    assert!(armed, "dropped events must rebuild the expansion");
}

/// A registered reload path is polled whatever the ignore rules say, when it
/// is armed and when a rule change rebuilds the expansion.
#[test]
fn poll_backend_never_prunes_a_reload_path_for_ignore_rules() {
    let poll = PollRepo::forced_poll(POLL_INTERVAL);
    let palettes = poll.root.join("gpy").join("palettes");
    let out = poll.root.join("out");
    std::fs::create_dir_all(&palettes).expect("create gpy/palettes");
    std::fs::create_dir_all(&out).expect("create out");
    let gitignore = poll.root.join(".gitignore");
    std::fs::write(&gitignore, "gpy/\n").expect("write .gitignore");
    let _spellings = poll
        .watcher
        .registry
        .register_reload_path(&poll.root.join("gpy"), crate::watcher::ReloadKind::Config);
    poll.watcher.watch(&poll.root).expect("watch repo");
    let armed_at_first = armed_dirs(&poll.watcher).contains(&palettes);

    // `out` leaving shows that the rebuild for the new rules has run.
    let rebuilt = rewrite_until(&gitignore, "*\n", || {
        !armed_dirs(&poll.watcher).contains(&out)
    });
    let kept = armed_dirs(&poll.watcher).contains(&palettes);

    assert!(armed_at_first, "an ignored reload path must be armed");
    assert!(rebuilt, "the rule change must rebuild the expansion");
    assert!(kept, "the rebuild must keep the reload path");
}

/// What joins a submodule's expansion changed unseen for its superproject's
/// gitlink too.
#[test]
fn poll_rebuild_of_a_submodule_refreshes_its_superproject() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let outer = std::fs::canonicalize(dir.path()).expect("canonicalize");
    let sub = outer.join("sub");
    let out = sub.join("out");
    std::fs::create_dir_all(sub.join(".git")).expect("git dir");
    std::fs::create_dir_all(&out).expect("create out");
    let gitignore = sub.join(".gitignore");
    std::fs::write(&gitignore, "out/\n").expect("write .gitignore");
    let registry = Arc::new(WatchRegistry::with_sources(
        IgnoreCaches::new(Arc::new(|_: &Path| Some(Vec::new()))),
        SubmoduleLinks::new(Arc::new(|_: &Path, _: &Path| Some(true))),
    ));
    registry.set_worktree_enabled(true);
    for root in [&outer, &sub] {
        registry.insert_root(root.clone());
        registry.set_root_worktree_watched(root, true);
    }
    let (callback, events) = recording_callback();
    let watcher = FileSystemWatcher::with_fallback_policy(
        callback,
        Some(Arc::clone(&registry)),
        TEST_FOLLOWUP_DELAY,
        no_op_scheduler(),
        FallbackPolicy::ForcePoll {
            poll_interval: POLL_INTERVAL,
        },
    )
    .expect("create watcher");
    watcher.watch(&sub).expect("watch submodule");
    watcher.repo_armed(&sub, &sub.join(".git"));
    assert!(wait_until(REBUILD_BUDGET, || registry
        .submodule_links()
        .settled()));

    let armed = rewrite_until(&gitignore, "other/\n", || {
        armed_dirs(&watcher).contains(&out)
    });
    let refreshed = wait_until(REBUILD_BUDGET, || {
        has_whole_repo_event(&events, &sub) && has_whole_repo_event(&events, &outer)
    });

    assert!(armed, "a directory that stops being ignored must be armed");
    assert!(
        refreshed,
        "both the submodule and its superproject must be refreshed as a whole"
    );
}
