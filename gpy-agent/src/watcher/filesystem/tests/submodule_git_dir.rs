//! Changes inside the git directory of a repository that keeps its own `.git`,
//! seen by the watched repository holding it as a submodule.

use super::submodule_links::{
    FakeGit, OUTER, SUB, edit, git_roots, linked_registry, rewrite_outer_index, settle,
    settled_pair,
};
use super::*;
use crate::git::native::NativeGitBackend;
use crate::watcher::filesystem::submodule_links;

const SUB_HEAD: &str = "/gpy-links/outer/sub/.git/HEAD";

/// Metadata of [`SUB`] that a commit, checkout or `git reset --soft` writes.
const SUB_METADATA: [&str; 4] = [
    SUB_HEAD,
    "/gpy-links/outer/sub/.git/refs/heads/main",
    "/gpy-links/outer/sub/.git/packed-refs",
    "/gpy-links/outer/sub/.git/index",
];

fn count(roots: &[PathBuf], wanted: &str) -> usize {
    roots
        .iter()
        .filter(|root| *root == Path::new(wanted))
        .count()
}

/// How often a change of each of `changed`, one after the other, refreshes
/// [`OUTER`] at once.
fn refreshes_at_once<const N: usize>(
    registry: &Arc<WatchRegistry>,
    changed: [&str; N],
) -> [usize; N] {
    changed.map(|path| {
        let events = events_for(registry, edit(), vec![PathBuf::from(path)]);
        count(&git_roots(&events), OUTER)
    })
}

/// How often changes of `changed` refresh `root` by the time every lookup they
/// start has landed. `while_running` runs before the lookups are waited for.
pub(super) fn refreshes_once_settled(
    registry: &Arc<WatchRegistry>,
    root: &str,
    changed: impl IntoIterator<Item = PathBuf>,
    while_running: impl FnOnce(),
) -> usize {
    let (callback, captured) = recording_callback();
    let shared_callback = Arc::new(callback);
    for path in changed {
        FileSystemWatcher::process_event(
            &Event::new(edit()).add_path(path),
            &shared_callback,
            registry,
            TEST_FOLLOWUP_DELAY,
            &no_op_scheduler(),
        );
    }
    while_running();
    settle(registry);
    // A lookup thread lets go of the callback once it has delivered.
    assert!(wait_until(Duration::from_secs(10), || {
        Arc::strong_count(&shared_callback) == 1
    }));
    let roots = git_roots(&captured.lock().unwrap());
    count(&roots, root)
}

/// [`refreshes_once_settled`] of [`OUTER`] for one change of [`SUB_HEAD`].
fn refreshes_after_head_change(registry: &Arc<WatchRegistry>) -> usize {
    refreshes_once_settled(registry, OUTER, [PathBuf::from(SUB_HEAD)], || {})
}

#[test]
fn ref_change_in_a_watched_submodule_refreshes_its_superproject() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);

    assert_eq!(refreshes_at_once(&registry, SUB_METADATA), [1, 1, 1, 1]);
    assert_eq!(git.calls(), 1, "git must be asked once, not once per event");
}

#[test]
fn ref_change_in_a_watched_ordinary_nested_repository_is_quiet() {
    let git = FakeGit::answering(Some(false));
    let registry = settled_pair(&git);

    assert_eq!(refreshes_at_once(&registry, SUB_METADATA), [0, 0, 0, 0]);
}

/// No shell in the submodule: the first change asks git about it and
/// refreshes the superproject when the answer lands, later ones at once.
#[test]
fn ref_change_in_an_unwatched_submodule_refreshes_its_superproject() {
    let git = FakeGit::answering(Some(true));
    let registry = linked_registry(&[OUTER], git.query());

    assert_eq!(refreshes_after_head_change(&registry), 1);
    assert_eq!(refreshes_at_once(&registry, SUB_METADATA), [1, 1, 1, 1]);
    assert_eq!(git.calls(), 1, "git must be asked once, not once per event");
}

#[test]
fn ref_change_in_an_unwatched_ordinary_nested_repository_is_quiet() {
    let git = FakeGit::answering(Some(false));
    let registry = linked_registry(&[OUTER], git.query());

    assert_eq!(refreshes_after_head_change(&registry), 0);
    assert_eq!(refreshes_at_once(&registry, SUB_METADATA), [0, 0, 0, 0]);
    assert_eq!(git.calls(), 1, "git must be asked once, not once per event");
}

/// As for a submodule under `.git/modules`: refs are reported wherever git
/// directories are watched, working-tree edits only with a worktree watch.
#[test]
fn ref_change_reaches_a_superproject_without_a_worktree_watch() {
    let git = FakeGit::answering(Some(true));
    let registry = settled_pair(&git);
    registry.set_root_worktree_watched(Path::new(OUTER), false);

    assert_eq!(
        refreshes_at_once(&registry, [SUB_HEAD, "/gpy-links/outer/sub/a.txt"]),
        [1, 0]
    );
}

/// The same for changes seen before the first lookup lands, in either order.
#[test]
fn ref_change_during_the_first_lookup_reaches_a_superproject_without_a_worktree_watch() {
    let file = PathBuf::from(SUB).join("a.txt");
    let head = PathBuf::from(SUB_HEAD);
    let refreshes_for = |changed: Vec<PathBuf>| {
        let git = FakeGit::answering(Some(true));
        let gate = git.hold();
        let registry = linked_registry(&[OUTER, SUB], git.query());
        registry.set_root_worktree_watched(Path::new(OUTER), false);
        refreshes_once_settled(&registry, OUTER, changed, || drop(gate))
    };

    assert_eq!(refreshes_for(vec![file.clone(), head.clone()]), 1);
    assert_eq!(refreshes_for(vec![head, file.clone()]), 1);
    assert_eq!(refreshes_for(vec![file]), 0);
}

/// A superproject may hold many repositories nobody watches: a change of its
/// index asks git about none of them until one changes again.
#[test]
fn parent_index_change_asks_about_an_unwatched_child_only_at_its_next_change() {
    let git = FakeGit::answering(Some(false));
    let registry = linked_registry(&[OUTER], git.query());
    assert_eq!(refreshes_after_head_change(&registry), 0);

    // `git add sub` in the parent.
    git.set(Some(true));
    let index = PathBuf::from(OUTER).join(".git/index");
    drop(events_for(&registry, edit(), vec![index]));
    assert_eq!(registry.submodule_links().len(), 0);
    assert_eq!(git.calls(), 1);

    assert_eq!(refreshes_after_head_change(&registry), 1);
    assert_eq!(git.calls(), 2);
}

/// A relation made for an unwatched child is kept up to date like any other
/// once the child is watched.
#[test]
fn unwatched_child_that_becomes_watched_follows_the_parent_index() {
    let git = FakeGit::answering(Some(false));
    let registry = linked_registry(&[OUTER], git.query());
    assert_eq!(refreshes_after_head_change(&registry), 0);

    submodule_links::repo_armed(Path::new(SUB), &registry);
    registry.insert_root(PathBuf::from(SUB));
    settle(&registry);
    git.set(Some(true));
    rewrite_outer_index(&registry, &git);

    assert_eq!(refreshes_at_once(&registry, [SUB_HEAD]), [1]);
}

/// Neither objects, lock files and tags in the submodule nor the git
/// directories inside the superproject's own (#249) are asked about.
#[test]
fn metadata_that_moves_no_own_git_dir_starts_no_lookup() {
    let git = FakeGit::answering(Some(true));
    let registry = linked_registry(&[OUTER], git.query());

    assert_eq!(
        refreshes_at_once(
            &registry,
            [
                "/gpy-links/outer/sub/.git/objects/ab/cdef",
                "/gpy-links/outer/sub/.git/HEAD.lock",
                "/gpy-links/outer/sub/.git/refs/tags/v1",
                "/gpy-links/outer/.git/worktrees/linked/HEAD",
                "/gpy-links/outer/.git/modules/sub/HEAD",
            ]
        ),
        [0, 0, 0, 0, 1],
        "only `.git/modules` names its superproject"
    );
    assert_eq!(registry.submodule_links().len(), 0);
    assert_eq!(git.calls(), 0);
}

#[test]
fn ref_change_below_no_watched_repository_starts_no_lookup() {
    let git = FakeGit::answering(Some(true));
    let registry = linked_registry(&[SUB], git.query());

    assert_eq!(refreshes_at_once(&registry, SUB_METADATA), [0, 0, 0, 0]);
    assert_eq!(registry.submodule_links().len(), 0);
    assert_eq!(git.calls(), 0);
}

/// Every file below `dir` with its content.
fn contents(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(next).expect("read dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let content = std::fs::read(&path).expect("read file");
                files.insert(path, content);
            }
        }
    }
    files
}

/// The files below `dir` that `action` creates or changes.
pub(super) fn written_by(dir: &Path, action: impl FnOnce()) -> Vec<PathBuf> {
    let before = contents(dir);
    action();
    contents(dir)
        .into_iter()
        .filter(|(path, content)| before.get(path) != Some(content))
        .map(|(path, _)| path)
        .collect()
}

/// Against real git: what `git reset --soft` writes in a repository with its
/// own `.git` directory refreshes the one around it only if that one's index
/// holds it as a submodule.
#[test]
fn soft_reset_refreshes_only_a_repository_holding_it_as_a_submodule() {
    for is_submodule in [true, false] {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let outer = std::fs::canonicalize(dir.path()).expect("canonical temp dir");
        let sub = outer.join("sub");
        std::fs::create_dir_all(&sub).expect("sub dir");
        for repo in [&outer, &sub] {
            git_init(repo);
            // The daemon a global setting starts would add files of its own.
            git_in(repo, &["config", "core.fsmonitor", "false"]);
            git_in(repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        }
        git_in(&sub, &["commit", "-q", "--allow-empty", "-m", "second"]);
        if is_submodule {
            git_in(&outer, &["add", "sub"]);
        }
        let sub_git_dir = sub.join(".git");
        assert!(sub_git_dir.is_dir());
        let root = outer.to_str().expect("utf-8 path");
        let registry = linked_registry(&[root], Arc::new(NativeGitBackend::holds_gitlink));

        let written = written_by(&sub_git_dir, || {
            git_in(&sub, &["reset", "-q", "--soft", "HEAD~1"]);
        });

        let refreshes = refreshes_once_settled(&registry, root, written, || {});
        assert_eq!(refreshes > 0, is_submodule, "refreshes: {refreshes}");
    }
}
