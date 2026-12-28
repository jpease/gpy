use super::*;
use std::assert_matches;

/// Reading a watched file must not look like writing it: inotify's `OPEN` mask
/// would otherwise make every reload retrigger itself.
#[test]
fn pure_access_events_are_not_changes() {
    let registry = test_registry(true, HashSet::new());
    for kind in [
        EventKind::Access(AccessKind::Open(AccessMode::Any)),
        EventKind::Access(AccessKind::Close(AccessMode::Read)),
        EventKind::Access(AccessKind::Close(AccessMode::Write)),
        EventKind::Access(AccessKind::Read),
    ] {
        let events = events_for(&registry, kind, vec![PathBuf::from("/repo/.git/HEAD")]);

        assert!(
            events.is_empty(),
            "{kind:?} is a read, not a change, and must not trigger an update"
        );
    }
}

/// inotify raises one event per mask bit, so the `Modify(Data)` beside a
/// `Close(Write)` must still classify.
#[test]
fn write_alongside_a_close_still_triggers() {
    let registry = test_registry(true, HashSet::new());
    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Any)),
        vec![PathBuf::from("/repo/.git/HEAD")],
    );

    assert_eq!(events.len(), 1, "the write half must still be delivered");
}

#[test]
fn gitdir_changes_trigger_without_aggressive_mode() {
    let registry = test_registry(true, HashSet::new());
    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
        vec![PathBuf::from("/repo/.git/HEAD")],
    );

    assert_eq!(events.len(), 1, "Expected gitdir event to trigger");
    assert_matches!(
        events.first().map(|e| &e.event),
        Some(FileEvent::Git { .. })
    );
}

#[test]
fn worktree_events_skipped_when_disabled() {
    let registry = test_registry(false, HashSet::new());
    let events = events_for(
        &registry,
        EventKind::Create(CreateKind::File),
        vec![PathBuf::from("/repo/new_file.txt")],
    );

    assert!(
        events.is_empty(),
        "Worktree events should be skipped when watching is disabled"
    );
}

#[test]
fn worktree_content_edit_triggers_when_enabled() {
    let registry = test_registry(true, HashSet::new());
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let repo = tmp.path();
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let file = repo.join("tracked.txt");
    std::fs::write(&file, "data").expect("write file");

    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        vec![file.clone()],
    );

    assert_eq!(
        events.len(),
        1,
        "a tracked-file content edit should emit one git event"
    );
    assert_matches!(
        events.first().map(|e| &e.event),
        Some(FileEvent::Git { .. })
    );
}

/// A file with both language/config and git-status significance emits a Git
/// refresh in addition to the specialized event.
fn assert_worktree_edit_emits_both_specialized_and_git(
    filename: &str,
    is_expected_specialized: impl Fn(&FileEvent) -> bool,
) {
    let registry = test_registry(true, HashSet::new());
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let repo = tmp.path();
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let file = repo.join(filename);
    std::fs::create_dir_all(file.parent().expect("file parent")).expect("parent dirs");
    std::fs::write(&file, "data").expect("write file");

    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        vec![file.clone()],
    );

    assert_eq!(
        events.len(),
        2,
        "editing {filename} should emit both the specialized event and a \
         Git refresh, got: {events:?}"
    );
    assert!(
        events.iter().any(|e| is_expected_specialized(&e.event)),
        "expected the specialized event for {filename}, got: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, FileEvent::Git { .. })),
        "expected an additional Git refresh event for {filename} so the \
         git instant cache doesn't go stale, got: {events:?}"
    );
}

#[test]
fn worktree_language_manifest_edit_also_emits_git_refresh() {
    assert_worktree_edit_emits_both_specialized_and_git("Cargo.toml", |event| {
        matches!(event, FileEvent::Language { .. })
    });
}

#[test]
fn worktree_lockfile_edit_also_emits_git_refresh() {
    assert_worktree_edit_emits_both_specialized_and_git("Cargo.lock", |event| {
        matches!(event, FileEvent::Language { .. })
    });
}

#[test]
fn worktree_config_like_filename_edit_also_emits_git_refresh() {
    assert_worktree_edit_emits_both_specialized_and_git("config.toml", |event| {
        matches!(event, FileEvent::Config { .. })
    });
}

/// A language marker below a registered config directory still refreshes the
/// language of a shell working there, besides reloading the config; other
/// files there, themes and ignored markers are no language change.
#[test]
fn language_markers_in_a_config_directory_also_refresh_the_language() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let repo = std::fs::canonicalize(tmp.path()).expect("canonical repo");
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    std::fs::write(repo.join(".gitignore"), "ignored/\n").expect("write .gitignore");
    let config = repo.join("gpy");
    let registry = test_registry(true, HashSet::from([repo]));
    let _ = registry.register_reload_path(&config, crate::watcher::ReloadKind::Config);
    let kinds = |relative: &str| {
        let file = config.join(relative);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("parent dirs");
        std::fs::write(&file, "data").expect("write file");
        let mut kinds: Vec<&str> = events_for(
            &registry,
            EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            vec![file],
        )
        .iter()
        .map(|pending| match pending.event {
            FileEvent::Git { .. } => "git",
            FileEvent::Language { .. } => "language",
            FileEvent::Config { .. } => "config",
            FileEvent::Theme { .. } => "theme",
        })
        .collect();
        kinds.sort_unstable();
        kinds
    };

    assert_eq!(
        kinds("plugins/demo/package.json"),
        ["config", "git", "language"]
    );
    assert_eq!(kinds("palettes/p.toml"), ["config", "git"]);
    assert_eq!(kinds("ignored/package.json"), ["config"]);
    assert_eq!(kinds("themes/package.json"), ["git", "theme"]);
}

/// A tracked gpy theme in a dotfiles repo emits a Git refresh and a `Theme` signal.
#[test]
fn tracked_theme_file_in_repo_also_emits_git() {
    assert_worktree_edit_emits_both_specialized_and_git(".config/gpy/themes/a.toml", |event| {
        matches!(event, FileEvent::Theme { .. })
    });
}

/// A nested event attributes to its watched root by longest prefix; no `.git`
/// exists, so only the prefix match can succeed.
#[test]
fn nested_event_attributes_to_watched_root_via_prefix_match() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let watched_root = tmp.path().to_path_buf();
    let nested_dir = watched_root.join("nested").join("deep");
    std::fs::create_dir_all(&nested_dir).expect("nested dirs");
    let file = nested_dir.join("tracked.txt");
    std::fs::write(&file, "data").expect("write file");

    let registry = test_registry(true, HashSet::from([watched_root.clone()]));
    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        vec![file.clone()],
    );

    assert_eq!(
        events.len(),
        1,
        "a nested tracked-file edit should emit one git event"
    );
    assert_eq!(
        events.first().map(|e| &e.repo),
        Some(&watched_root),
        "event should attribute to the watched root via longest-prefix match"
    );
    assert_matches!(
        events.first().map(|e| &e.event),
        Some(FileEvent::Git { .. })
    );
}

/// An event outside every watched root falls back to `find_worktree_root`, then the parent.
#[test]
fn event_outside_watched_roots_falls_back_to_ancestor_walk() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let outside_dir = tmp.path().to_path_buf();
    let file = outside_dir.join("tracked.txt");
    std::fs::write(&file, "data").expect("write file");

    // An unrelated watched root that is NOT a prefix of `file`.
    let other_tmp = tempfile::TempDir::new().expect("other temp dir");
    let registry = test_registry(true, HashSet::from([other_tmp.path().to_path_buf()]));
    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        vec![file.clone()],
    );

    let expected_repo = crate::git::find_worktree_root(&file)
        .or_else(|| file.parent().map(Path::to_path_buf))
        .expect("fallback always yields a parent for an absolute path");

    assert_eq!(
        events.len(),
        1,
        "a tracked-file edit outside any watched root should still emit one git event"
    );
    assert_eq!(
        events.first().map(|e| &e.repo),
        Some(&expected_repo),
        "no watched root matches, so attribution must match today's ancestor-walk fallback"
    );
}

/// A directory create emits its own git event and schedules exactly one
/// follow-up, rescanning files whose creates raced the not-yet-armed watch.
#[test]
fn directory_create_schedules_one_followup_git_event() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let new_dir = tmp.path().join("newmod");
    std::fs::create_dir_all(&new_dir).expect("create new dir");

    let registry = test_registry(true, HashSet::from([tmp.path().to_path_buf()]));
    let (callback, events) = recording_callback();
    let callback_arc = Arc::new(callback);
    let (scheduler, captured_schedules) = recording_scheduler();

    let evt = Event {
        kind: EventKind::Create(CreateKind::Folder),
        paths: vec![new_dir.clone()],
        attrs: EventAttributes::default(),
    };
    let called_at = Instant::now();
    FileSystemWatcher::process_event(
        &evt,
        &callback_arc,
        &registry,
        TEST_FOLLOWUP_DELAY,
        &scheduler,
    );

    let recorded = events.lock().unwrap();
    assert_eq!(
        recorded.len(),
        1,
        "directory-create should emit its own git event immediately"
    );
    let immediate = recorded.first().expect("the immediate event");
    assert_matches!(
        immediate.event,
        FileEvent::Git { .. },
        "the immediate event must be a git event"
    );
    assert_eq!(immediate.repo, tmp.path().to_path_buf());
    drop(recorded);

    // ...and exactly one follow-up, same repo, no earlier than the delay.
    let scheduled_guard = captured_schedules.lock().unwrap();
    assert_eq!(
        scheduled_guard.len(),
        1,
        "exactly one follow-up git event should be scheduled for a directory create"
    );
    let (pending, due) = scheduled_guard
        .first()
        .expect("the scheduled follow-up")
        .clone();
    drop(scheduled_guard);
    assert_eq!(
        pending.repo,
        tmp.path().to_path_buf(),
        "follow-up must target the same repo the mkdir attributed to"
    );
    let FileEvent::Git { paths } = &pending.event else {
        panic!("the follow-up must be a git event");
    };
    assert_eq!(
        paths.as_slice(),
        Some([new_dir].as_slice()),
        "the follow-up must name the created directory"
    );
    assert!(
        due >= called_at + TEST_FOLLOWUP_DELAY,
        "the follow-up must not come due before the follow-up delay has passed"
    );
}

/// A plain file-`Create` schedules no follow-up.
#[test]
fn plain_file_create_schedules_no_followup() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let file = tmp.path().join("new_file.txt");
    std::fs::write(&file, "data").expect("write file");

    let registry = test_registry(true, HashSet::from([tmp.path().to_path_buf()]));
    let (callback, events) = recording_callback();
    let callback_arc = Arc::new(callback);
    let (scheduler, captured_schedules) = recording_scheduler();

    let evt = Event {
        kind: EventKind::Create(CreateKind::File),
        paths: vec![file],
        attrs: EventAttributes::default(),
    };
    FileSystemWatcher::process_event(
        &evt,
        &callback_arc,
        &registry,
        TEST_FOLLOWUP_DELAY,
        &scheduler,
    );

    assert_eq!(
        events.lock().unwrap().len(),
        1,
        "a file create should emit exactly one git event"
    );
    assert!(
        captured_schedules.lock().unwrap().is_empty(),
        "a plain file create must not schedule a follow-up rescan"
    );
}

/// A `CreateKind::Any` (e.g. `FSEvents`) on a real directory still schedules a
/// follow-up via the `is_dir()` fallback.
#[test]
fn ambiguous_create_of_directory_schedules_followup_via_is_dir() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let new_dir = tmp.path().join("ambiguous_dir");
    std::fs::create_dir_all(&new_dir).expect("create new dir");

    let registry = test_registry(true, HashSet::from([tmp.path().to_path_buf()]));
    let (callback, events) = recording_callback();
    let callback_arc = Arc::new(callback);
    let (scheduler, captured_schedules) = recording_scheduler();

    let evt = Event {
        kind: EventKind::Create(CreateKind::Any),
        paths: vec![new_dir],
        attrs: EventAttributes::default(),
    };
    FileSystemWatcher::process_event(
        &evt,
        &callback_arc,
        &registry,
        TEST_FOLLOWUP_DELAY,
        &scheduler,
    );

    assert_eq!(
        events.lock().unwrap().len(),
        1,
        "the ambiguous create should still emit its own git event immediately"
    );
    assert_eq!(
        captured_schedules.lock().unwrap().len(),
        1,
        "an ambiguous create resolving to a real directory should schedule a follow-up"
    );
}

/// A `CreateKind::Any` on a plain file schedules no follow-up.
#[test]
fn ambiguous_create_of_file_schedules_no_followup() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let file = tmp.path().join("ambiguous.txt");
    std::fs::write(&file, "data").expect("write file");

    let registry = test_registry(true, HashSet::from([tmp.path().to_path_buf()]));
    let (callback, events) = recording_callback();
    let callback_arc = Arc::new(callback);
    let (scheduler, captured_schedules) = recording_scheduler();

    let evt = Event {
        kind: EventKind::Create(CreateKind::Any),
        paths: vec![file],
        attrs: EventAttributes::default(),
    };
    FileSystemWatcher::process_event(
        &evt,
        &callback_arc,
        &registry,
        TEST_FOLLOWUP_DELAY,
        &scheduler,
    );

    assert_eq!(
        events.lock().unwrap().len(),
        1,
        "the ambiguous create should still emit its own git event immediately"
    );
    assert!(
        captured_schedules.lock().unwrap().is_empty(),
        "an ambiguous create of a plain file must not schedule a follow-up"
    );
}

/// A Language/Config path with no `.git` above it (e.g. `~/.config/gpy/config.toml`)
/// emits its specialized event but no Git refresh against a non-repo.
fn assert_path_outside_any_repo_emits_no_git_refresh(
    filename: &str,
    is_expected_specialized: impl Fn(&FileEvent) -> bool,
) {
    let registry = test_registry(true, HashSet::new());
    let tmp = tempfile::TempDir::new().expect("temp dir");
    // Canonicalize for the macOS `/var` symlink.
    let dir = std::fs::canonicalize(tmp.path()).expect("canonicalize dir");
    // No `.git` anywhere in this tree.
    let file = dir.join(filename);
    std::fs::create_dir_all(file.parent().expect("file parent")).expect("parent dirs");
    std::fs::write(&file, "data").expect("write file");

    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        vec![file.clone()],
    );

    assert_eq!(
        events.len(),
        1,
        "{filename} outside any repo should still emit the specialized \
         event but no Git refresh, got: {events:?}"
    );
    assert!(
        events.iter().any(|e| is_expected_specialized(&e.event)),
        "expected the specialized event for {filename}, got: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.event, FileEvent::Git { .. })),
        "{filename} outside any repo must not emit a Git event, got: {events:?}"
    );
}

#[test]
fn config_file_outside_any_repo_does_not_emit_git_refresh() {
    assert_path_outside_any_repo_emits_no_git_refresh("config.toml", |event| {
        matches!(event, FileEvent::Config { .. })
    });
}

/// A theme path with no enclosing repository emits no Git refresh.
#[test]
fn theme_file_outside_any_repo_does_not_emit_git_refresh() {
    assert_path_outside_any_repo_emits_no_git_refresh("gpy/themes/x.toml", |event| {
        matches!(event, FileEvent::Theme { .. })
    });
}

#[test]
fn language_manifest_outside_any_repo_does_not_emit_git_refresh() {
    assert_path_outside_any_repo_emits_no_git_refresh("package.json", |event| {
        matches!(event, FileEvent::Language { .. })
    });
}

/// A metadata-only worktree event reaches the Git path.
#[test]
fn worktree_metadata_write_time_event_triggers_git_refresh() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let repo = std::fs::canonicalize(tmp.path()).expect("canonicalize repo");
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let file = repo.join("tracked.txt");
    std::fs::write(&file, b"hello").expect("write file");

    let registry = test_registry(true, HashSet::from([repo]));
    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::WriteTime)),
        vec![file.clone()],
    );

    assert_eq!(
        events.len(),
        1,
        "an mtime-only change to a worktree file must trigger a git refresh \
         (this is all PollWatcher can report), got: {events:?}"
    );
}

/// A pure access-time event must not trigger a scan.
#[test]
fn worktree_access_time_event_does_not_trigger_git_refresh() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let repo = std::fs::canonicalize(tmp.path()).expect("canonicalize repo");
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let file = repo.join("tracked.txt");
    std::fs::write(&file, b"hello").expect("write file");

    let registry = test_registry(true, HashSet::from([repo]));
    let events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)),
        vec![file.clone()],
    );

    assert!(
        events.is_empty(),
        "a read-only access-time touch must not wake the git refresh \
         pipeline, got: {events:?}"
    );
}

/// Git events for a data edit of `path` with `roots` watched.
fn git_events_for_edit(roots: &[&str], path: &str) -> Vec<PendingEvent> {
    let registry = test_registry(true, roots.iter().map(PathBuf::from).collect());
    let mut events = events_for(
        &registry,
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        vec![PathBuf::from(path)],
    );
    events.retain(|pending| matches!(pending.event, FileEvent::Git { .. }));
    events
}

/// A linked worktree checked out inside the main repository's `.git` is a
/// working tree like any other once it is watched.
#[test]
fn edit_in_a_watched_worktree_inside_git_dir_refreshes_that_worktree() {
    let events = git_events_for_edit(
        &[
            "/gpy-inner-worktree/main",
            "/gpy-inner-worktree/main/.git/inner",
        ],
        "/gpy-inner-worktree/main/.git/inner/a.txt",
    );

    assert_matches!(
        events.as_slice(),
        [pending] if pending.repo == Path::new("/gpy-inner-worktree/main/.git/inner")
    );
}

/// With only the main checkout watched, everything under its `.git` stays
/// metadata: git never reports those files in the main checkout's status.
#[test]
fn edit_in_an_unwatched_worktree_inside_git_dir_emits_nothing() {
    let events = git_events_for_edit(
        &["/gpy-inner-worktree/main"],
        "/gpy-inner-worktree/main/.git/inner/a.txt",
    );

    assert!(events.is_empty(), "no event expected, got {events:?}");
}

/// A watched inner worktree does not turn the rest of the main `.git` into
/// working-tree files.
#[test]
fn git_objects_beside_a_watched_inner_worktree_emit_nothing() {
    let events = git_events_for_edit(
        &[
            "/gpy-inner-worktree/main",
            "/gpy-inner-worktree/main/.git/inner",
        ],
        "/gpy-inner-worktree/main/.git/objects/ab/cd",
    );

    assert!(events.is_empty(), "no event expected, got {events:?}");
}

/// The inner worktree's own `.git` pointer is metadata, not a tracked file.
#[test]
fn git_pointer_of_a_watched_inner_worktree_emits_nothing() {
    let events = git_events_for_edit(
        &["/gpy-inner-worktree/main/.git/inner"],
        "/gpy-inner-worktree/main/.git/inner/.git",
    );

    assert!(events.is_empty(), "no event expected, got {events:?}");
}

/// A `--separate-git-dir` store or a bare common directory has no `.git`
/// component: its lock files and loose objects are no working tree, so they
/// raise no event and look up no ignore settings for a made-up repository.
#[test]
fn insignificant_files_of_a_named_git_dir_are_no_repository() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let base = std::fs::canonicalize(tmp.path()).expect("canonical temp dir");
    let (root, store) = (base.join("repo"), base.join("store/proj.git"));
    std::fs::create_dir_all(&root).expect("repo dir");
    std::fs::create_dir_all(store.join("objects/ab")).expect("git dir");
    let looked_up = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let seen = Arc::clone(&looked_up);
    let registry = configure_registry(
        WatchRegistry::with_ignore(IgnoreCaches::with_sources(
            Arc::new(|_: &Path| Some(Vec::new())),
            Arc::new(move |repo: &Path| {
                seen.lock().unwrap().push(repo.to_path_buf());
                Some(super::super::ignore::settings::RepoIgnoreSettings::default())
            }),
        )),
        true,
        HashSet::from([root.clone()]),
    );
    registry.register_external_gitdir(&store, &root);

    for name in ["index.lock", "COMMIT_EDITMSG", "objects/ab/cdef"] {
        let events = events_for(
            &registry,
            EventKind::Create(CreateKind::File),
            vec![store.join(name)],
        );
        assert_eq!(events.len(), 0, "{name}: {events:?}");
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(*looked_up.lock().unwrap(), Vec::<PathBuf>::new());

    let head = events_for(
        &registry,
        EventKind::Create(CreateKind::File),
        vec![store.join("HEAD")],
    );
    assert_eq!(
        head.len(),
        1,
        "HEAD still refreshes the repository: {head:?}"
    );
}
