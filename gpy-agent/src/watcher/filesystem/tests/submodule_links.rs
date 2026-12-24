use super::*;
use crate::git::native::NativeGitBackend;
use crate::watcher::filesystem::submodule_links::{self, GitlinkQuery};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) const OUTER: &str = "/gpy-links/outer";
pub(super) const SUB: &str = "/gpy-links/outer/sub";

/// Stands in for git: answers every lookup with `answer`, counts the lookups,
/// and blocks each one for as long as the test holds `gate`.
#[derive(Clone)]
pub(super) struct FakeGit {
    answer: Arc<Mutex<Option<bool>>>,
    calls: Arc<AtomicUsize>,
    gate: Arc<Mutex<()>>,
}

impl FakeGit {
    pub(super) fn answering(answer: Option<bool>) -> Self {
        Self {
            answer: Arc::new(Mutex::new(answer)),
            calls: Arc::new(AtomicUsize::new(0)),
            gate: Arc::new(Mutex::new(())),
        }
    }

    pub(super) fn set(&self, answer: Option<bool>) {
        *self.answer.lock().unwrap() = answer;
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Block every lookup until the guard is dropped.
    pub(super) fn hold(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate.lock().unwrap()
    }

    pub(super) fn query(&self) -> GitlinkQuery {
        let git = self.clone();
        Arc::new(move |_: &Path, _: &Path| {
            git.calls.fetch_add(1, Ordering::SeqCst);
            drop(git.gate.lock().unwrap());
            *git.answer.lock().unwrap()
        })
    }
}

/// A registry watching the working trees of `roots`, armed in order, whose
/// submodule relations come from `query`.
pub(super) fn linked_registry(roots: &[&str], query: GitlinkQuery) -> Arc<WatchRegistry> {
    let registry = Arc::new(WatchRegistry::with_sources(
        IgnoreCaches::new(Arc::new(|_: &Path| Some(Vec::new()))),
        SubmoduleLinks::new(query),
    ));
    registry.set_worktree_enabled(true);
    for root in roots {
        submodule_links::repo_armed(Path::new(root), &registry);
        registry.insert_root(PathBuf::from(root));
        registry.set_root_worktree_watched(Path::new(root), true);
    }
    registry
}

pub(super) fn settle(registry: &WatchRegistry) {
    assert!(
        wait_until(Duration::from_secs(10), || registry
            .submodule_links()
            .settled()),
        "a submodule lookup never finished"
    );
}

/// A registry over [`OUTER`] and [`SUB`] whose one lookup has landed.
pub(super) fn settled_pair(git: &FakeGit) -> Arc<WatchRegistry> {
    let registry = linked_registry(&[OUTER, SUB], git.query());
    settle(&registry);
    registry
}

pub(super) fn edit() -> EventKind {
    EventKind::Modify(ModifyKind::Data(DataChange::Content))
}

/// The roots of the Git events in `events`, sorted.
pub(super) fn git_roots(events: &[PendingEvent]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = events
        .iter()
        .filter(|pending| matches!(pending.event, FileEvent::Git { .. }))
        .map(|pending| pending.repo.clone())
        .collect();
    roots.sort();
    roots
}

/// The roots refreshed for an edit of `path`, sorted.
fn roots_refreshed_by_edit(registry: &Arc<WatchRegistry>, path: &str) -> Vec<PathBuf> {
    git_roots(&events_for(registry, edit(), vec![PathBuf::from(path)]))
}

fn paths(roots: &[&str]) -> Vec<PathBuf> {
    roots.iter().map(PathBuf::from).collect()
}

/// Tell the watcher the index of [`OUTER`] was rewritten and wait for the
/// lookup that starts.
pub(super) fn rewrite_outer_index(registry: &Arc<WatchRegistry>, git: &FakeGit) {
    let before = git.calls();
    drop(events_for(
        registry,
        edit(),
        vec![PathBuf::from(format!("{OUTER}/.git/index"))],
    ));
    assert!(
        wait_until(Duration::from_secs(10), || git.calls() > before),
        "an index change must start a lookup"
    );
    settle(registry);
}

#[test]
fn edit_in_a_submodule_refreshes_its_watched_superproject() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);

    for file in ["a.txt", "src/b.txt", "c.txt"] {
        assert_eq!(
            roots_refreshed_by_edit(&registry, &format!("{SUB}/{file}")),
            paths(&[OUTER, SUB])
        );
    }
    assert_eq!(git.calls(), 1, "git must be asked once, not once per event");
}

#[test]
fn edit_in_an_ordinary_nested_repository_leaves_the_outer_one_quiet() {
    let git = FakeGit::answering(Some(false));
    let registry = settled_pair(&git);

    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
        paths(&[SUB])
    );
}

/// A tracked language marker is classified before the working-tree arm.
#[test]
fn language_marker_in_a_submodule_also_refreshes_its_superproject() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);

    let events = events_for(
        &registry,
        edit(),
        vec![PathBuf::from(format!("{SUB}/Cargo.toml"))],
    );

    assert_eq!(git_roots(&events), paths(&[OUTER, SUB]));
    assert!(
        events
            .iter()
            .any(|pending| matches!(pending.event, FileEvent::Language { .. })),
        "the marker must still refresh the language, got: {events:?}"
    );
}

#[test]
fn edit_outside_the_submodule_refreshes_the_superproject_alone() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);

    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{OUTER}/a.txt")),
        paths(&[OUTER])
    );
}

/// An edit seen before the first lookup lands is held, then settled by the
/// answer: `Some(true)` and a failure refresh the parent, `Some(false)` does not.
fn roots_refreshed_after_first_lookup(answer: Option<bool>) -> Vec<PendingEvent> {
    let git = FakeGit::answering(answer);
    let gate = git.gate.lock().unwrap();
    let registry = linked_registry(&[OUTER, SUB], git.query());
    assert!(wait_until(Duration::from_secs(10), || git.calls() == 1));

    let (callback, captured) = recording_callback();
    let callback_arc = Arc::new(callback);
    for file in ["a.txt", "b.txt"] {
        FileSystemWatcher::process_event(
            &Event::new(edit()).add_path(PathBuf::from(format!("{SUB}/{file}"))),
            &callback_arc,
            &registry,
            TEST_FOLLOWUP_DELAY,
            &no_op_scheduler(),
        );
    }
    assert_eq!(
        git_roots(&captured.lock().unwrap()),
        paths(&[SUB, SUB]),
        "while the lookup runs only the child is refreshed"
    );
    captured.lock().unwrap().clear();

    drop(gate);
    settle(&registry);
    // The lookup thread delivers after it clears `running`.
    wait_until(Duration::from_millis(300), || {
        !captured.lock().unwrap().is_empty()
    });
    std::mem::take(&mut *captured.lock().unwrap())
}

#[test]
fn edit_during_the_first_lookup_refreshes_the_superproject_once_it_shows_a_gitlink() {
    let events = roots_refreshed_after_first_lookup(Some(true));

    assert_eq!(
        git_roots(&events),
        paths(&[OUTER]),
        "one refresh per watcher"
    );
    assert!(
        matches!(
            events.first().map(|pending| &pending.event),
            Some(FileEvent::Git { paths }) if paths.as_slice() == Some(&[PathBuf::from(SUB)][..])
        ),
        "the held refresh names the gitlink, got: {events:?}"
    );
}

#[test]
fn edit_during_the_first_lookup_is_dropped_for_an_ordinary_nested_repository() {
    let events = roots_refreshed_after_first_lookup(Some(false));

    assert!(events.is_empty(), "no refresh expected, got: {events:?}");
}

#[test]
fn edit_during_a_failed_first_lookup_refreshes_the_superproject() {
    let events = roots_refreshed_after_first_lookup(None);

    assert_eq!(git_roots(&events), paths(&[OUTER]));
}

/// A failure is not "no submodule": the parent keeps being refreshed, no
/// lookup runs per event, and the next index change asks again.
#[test]
fn failed_lookup_is_not_cached_as_an_answer() {
    let git = FakeGit::answering(None);
    let registry = settled_pair(&git);

    for _ in 0_u8..2 {
        assert_eq!(
            roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
            paths(&[OUTER, SUB])
        );
    }
    assert_eq!(git.calls(), 1, "an event must not retry the lookup");

    git.set(Some(false));
    rewrite_outer_index(&registry, &git);

    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
        paths(&[SUB])
    );
}

#[test]
fn parent_index_change_looks_the_relation_up_again() {
    let git = FakeGit::answering(Some(false));
    let registry = settled_pair(&git);

    // `git add sub` in the parent.
    git.set(Some(true));
    rewrite_outer_index(&registry, &git);
    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
        paths(&[OUTER, SUB])
    );

    // `git rm --cached sub`.
    git.set(Some(false));
    rewrite_outer_index(&registry, &git);
    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
        paths(&[SUB])
    );
}

/// The child's own index says nothing about the parent's gitlink.
#[test]
fn child_index_change_starts_no_lookup() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);

    drop(events_for(
        &registry,
        edit(),
        vec![PathBuf::from(format!("{SUB}/.git/index"))],
    ));
    settle(&registry);

    assert_eq!(git.calls(), 1);
}

#[test]
fn unwatching_either_repository_drops_the_relation() {
    for leaving in [OUTER, SUB] {
        let git = FakeGit::answering(Some(true));
        let registry = settled_pair(&git);
        assert_eq!(registry.submodule_links().len(), 1);

        registry.remove_roots([Path::new(leaving)]);

        assert_eq!(registry.submodule_links().len(), 0);
        let remaining = if leaving == OUTER { SUB } else { OUTER };
        assert_eq!(
            roots_refreshed_by_edit(&registry, &format!("{remaining}/a.txt")),
            paths(&[remaining])
        );
    }
}

#[test]
fn lookup_landing_after_teardown_restores_nothing() {
    let git = FakeGit::answering(Some(true));
    let gate = git.gate.lock().unwrap();
    let registry = linked_registry(&[OUTER, SUB], git.query());
    assert!(wait_until(Duration::from_secs(10), || git.calls() == 1));

    registry.clear_roots();
    drop(gate);
    // The lookup thread holds the only other handle.
    assert!(wait_until(Duration::from_secs(10), || {
        Arc::strong_count(&registry) == 1
    }));

    assert_eq!(registry.submodule_links().len(), 0);
}

#[test]
fn nested_submodule_edit_refreshes_every_watched_owner() {
    const MID: &str = "/gpy-links/outer/sub";
    const LEAF: &str = "/gpy-links/outer/sub/leaf";
    // As git answers: a gitlink only at the child's own path.
    let direct: GitlinkQuery =
        Arc::new(|_: &Path, relative: &Path| Some(relative.components().count() == 1));
    let registry = linked_registry(&[OUTER, MID, LEAF], direct);
    settle(&registry);

    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{LEAF}/a.txt")),
        paths(&[OUTER, MID, LEAF])
    );
    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{MID}/a.txt")),
        paths(&[OUTER, MID])
    );
}

/// A root watched `.git`-only reports no working-tree edits, its submodules'
/// included.
#[test]
fn superproject_without_a_worktree_watch_stays_quiet() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);
    registry.set_root_worktree_watched(Path::new(OUTER), false);

    assert_eq!(
        roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
        paths(&[SUB])
    );
}

#[test]
fn events_dropped_in_a_submodule_rescan_its_superproject_too() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);
    let (callback, captured) = recording_callback();

    FileSystemWatcher::process_event(
        &Event::new(EventKind::Other)
            .set_flag(Flag::Rescan)
            .add_path(PathBuf::from(format!("{SUB}/src"))),
        &Arc::new(callback),
        &registry,
        TEST_FOLLOWUP_DELAY,
        &no_op_scheduler(),
    );

    assert_eq!(git_roots(&captured.lock().unwrap()), paths(&[OUTER, SUB]));
}

/// Send the watcher a notice of dropped events below `scope`, or anywhere.
fn drop_events(registry: &Arc<WatchRegistry>, scope: Option<&str>) {
    let mut event = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    if let Some(path) = scope {
        event = event.add_path(PathBuf::from(path));
    }
    let (callback, _captured) = recording_callback();
    FileSystemWatcher::process_event(
        &event,
        &Arc::new(callback),
        registry,
        TEST_FOLLOWUP_DELAY,
        &no_op_scheduler(),
    );
}

/// The parent index write that makes the path a gitlink again may be among
/// the dropped events, whichever of the two repositories they are named for.
#[test]
fn dropped_events_look_the_affected_relations_up_again() {
    for scope in [None, Some(OUTER), Some("/gpy-links/outer/sub/src")] {
        let git = FakeGit::answering(Some(false));
        let registry = settled_pair(&git);
        git.set(Some(true));

        drop_events(&registry, scope);
        assert!(
            wait_until(Duration::from_secs(10), || git.calls() == 2),
            "dropped events in {scope:?} must start a lookup"
        );
        settle(&registry);

        assert_eq!(
            roots_refreshed_by_edit(&registry, &format!("{SUB}/a.txt")),
            paths(&[OUTER, SUB]),
            "after dropped events in {scope:?}"
        );
    }
}

#[test]
fn events_dropped_in_an_unrelated_repository_start_no_lookup() {
    const OTHER: &str = "/gpy-links/other";
    let git = FakeGit::answering(Some(true));
    let registry = linked_registry(&[OUTER, SUB, OTHER], git.query());
    settle(&registry);

    drop_events(&registry, Some(OTHER));
    settle(&registry);

    assert_eq!(git.calls(), 1);
}

/// The query against a real index: only mode `160000` at exactly the path
/// counts, the path is taken literally, and a failure is not an answer.
#[test]
fn holds_gitlink_reads_the_mode_of_the_exact_path() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let repo = dir.path();
    git_init(repo);
    std::fs::create_dir_all(repo.join("plain")).expect("plain dir");
    std::fs::write(repo.join("plain/file.txt"), "x").expect("write file");
    git_in(repo, &["add", "plain/file.txt"]);
    let object = "1234567890123456789012345678901234567890";
    for path in ["sub", "deps/s[u]b"] {
        git_in(
            repo,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{object},{path}"),
            ],
        );
    }

    let holds = |path: &str| NativeGitBackend::holds_gitlink(repo, Path::new(path));
    assert_eq!(holds("sub"), Some(true));
    assert_eq!(holds("deps/s[u]b"), Some(true));
    assert_eq!(holds("deps/sub"), Some(false), "the path is not a pattern");
    assert_eq!(
        holds("deps"),
        Some(false),
        "a gitlink below is not one here"
    );
    assert_eq!(holds("plain"), Some(false));
    assert_eq!(holds("plain/file.txt"), Some(false));
    assert_eq!(holds("absent"), Some(false));

    let not_a_repo = tempfile::TempDir::new().expect("temp dir");
    assert_eq!(
        NativeGitBackend::holds_gitlink(not_a_repo.path(), Path::new("sub")),
        None
    );
}
