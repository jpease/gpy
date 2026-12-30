use super::*;
use crate::{Error, watcher::DebouncedEvent};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

impl WorktreeWatch {
    /// Whether the recursive worktree watch actually took effect.
    const fn effective(self) -> bool {
        matches!(self, Self::Armed)
    }
}

/// Fails a watch of every path for which it returns `Some(err)`.
pub(super) type WatchFault = Arc<dyn Fn(&Path) -> Option<Error> + Send + Sync>;

/// Registrations with owner counts, and the armed OS watches.
type HeldWatches = (
    BTreeMap<(PathBuf, WatchMode), u32>,
    BTreeMap<PathBuf, WatchMode>,
);

/// A real coordinator that logs every unwatch and fails the watches `fault` rejects.
pub(super) struct RecordingTarget {
    inner: WatchCoordinator,
    fault: WatchFault,
    pub(super) unwatched: Vec<PathBuf>,
}

impl WatchTarget for RecordingTarget {
    fn watch(&mut self, path: &Path) -> Result<()> {
        if let Some(err) = (self.fault)(path) {
            return Err(err);
        }
        self.inner.watch_directory(path)
    }

    fn watch_shallow(&mut self, path: &Path) -> Result<()> {
        self.inner.watch_directory_shallow(path)
    }

    fn covers(&self, path: &Path) -> bool {
        self.inner.covers_directory(path)
    }

    fn unwatch(&mut self, path: &Path) -> Result<()> {
        self.unwatched.push(path.to_path_buf());
        self.inner.unwatch_directory(path)
    }

    fn unwatch_shallow(&mut self, path: &Path) -> Result<()> {
        self.unwatched.push(path.to_path_buf());
        self.inner.unwatch_directory_shallow(path)
    }

    fn stop_watching(&mut self) {
        self.inner.stop();
    }
}

/// A watcher over `registry` whose coordinator is wrapped in a [`RecordingTarget`].
pub(super) fn recording_watcher(
    watch_registry: Arc<WatchRegistry>,
    fault: WatchFault,
) -> MultiRepoWatcher<RecordingTarget> {
    let MultiRepoWatcher {
        watcher,
        watched_repos,
        registry,
        common_watches,
        ops_lock,
        teardown_grace,
    } = MultiRepoWatcher::builder()
        .registry(watch_registry)
        .callback(Box::new(|_event: DebouncedEvent| {}))
        .build()
        .unwrap();
    let inner = Arc::try_unwrap(watcher)
        .ok()
        .expect("a fresh watcher's coordinator is unshared")
        .into_inner()
        .unwrap()
        .expect("a fresh watcher has a coordinator");
    MultiRepoWatcher {
        watcher: Arc::new(Mutex::new(Some(RecordingTarget {
            inner,
            fault,
            unwatched: Vec::new(),
        }))),
        watched_repos,
        registry,
        common_watches,
        ops_lock,
        teardown_grace,
    }
}

/// Make `dir` pass as a git directory kept outside its worktree.
pub(super) fn init_git_dir(dir: &Path) {
    for name in ["objects", "refs"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
}

/// A temp dir holding a bare `.git` directory.
fn temp_repo() -> TempDir {
    let temp_dir = TempDir::new().unwrap();
    std::fs::create_dir_all(temp_dir.path().join(".git")).unwrap();
    temp_dir
}

/// A real notify-backed watcher over `registry` (a private one when `None`) that drops every event.
fn silent_watcher(registry: Option<Arc<WatchRegistry>>) -> MultiRepoWatcher {
    let mut builder = MultiRepoWatcher::builder();
    if let Some(custom) = registry {
        builder = builder.registry(custom);
    }
    builder
        .callback(Box::new(|_event: DebouncedEvent| {}))
        .build()
        .unwrap()
}

pub(super) fn no_fault() -> WatchFault {
    Arc::new(|_path: &Path| None)
}

/// Effective worktree flag for `root`; one statement so the guard drops at once.
pub(super) fn tracked_worktree<T>(watcher: &MultiRepoWatcher<T>, root: &Path) -> bool {
    watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(root)
        .expect("repo tracked")
        .worktree
        .effective()
}

pub(super) fn tracked_clients<T>(watcher: &MultiRepoWatcher<T>, root: &Path) -> HashSet<u32> {
    watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(root)
        .expect("repo tracked")
        .clients
        .clone()
}

/// A private registry with `worktree_enabled` applied.
pub(super) fn test_registry(worktree_enabled: bool) -> Arc<WatchRegistry> {
    let registry = Arc::new(WatchRegistry::new());
    registry.set_worktree_enabled(worktree_enabled);
    registry
}

/// Build a watcher over a fresh temp repo with a bare `.git` directory.
pub(super) fn watcher_over_temp_repo(
    worktree_enabled: bool,
) -> (TempDir, MultiRepoWatcher<RecordingTarget>) {
    watcher_over_temp_repo_with_fault(worktree_enabled, |_canonical_root| no_fault())
}

/// Like [`watcher_over_temp_repo`], with a fault built from the canonical root.
pub(super) fn watcher_over_temp_repo_with_fault(
    worktree_enabled: bool,
    fault_for_root: impl FnOnce(&Path) -> WatchFault,
) -> (TempDir, MultiRepoWatcher<RecordingTarget>) {
    let temp_dir = TempDir::new().unwrap();
    std::fs::create_dir_all(temp_dir.path().join(".git")).unwrap();
    let canonical_root = std::fs::canonicalize(temp_dir.path()).unwrap();
    let watcher = recording_watcher(
        test_registry(worktree_enabled),
        fault_for_root(&canonical_root),
    );
    (temp_dir, watcher)
}

/// Every path `watcher` unwatched, in call order.
fn unwatch_log(watcher: &MultiRepoWatcher<RecordingTarget>) -> Vec<PathBuf> {
    watcher
        .watcher
        .lock()
        .unwrap()
        .as_ref()
        .expect("coordinator present")
        .unwatched
        .clone()
}

/// Two plain repos (bare `.git` dirs), the first with a `sub` directory.
fn two_plain_repos() -> (TempDir, PathBuf, PathBuf) {
    let temp_dir = TempDir::new().unwrap();
    let base = std::fs::canonicalize(temp_dir.path()).unwrap();
    for name in ["a", "b"] {
        std::fs::create_dir_all(base.join(name).join(".git")).unwrap();
    }
    std::fs::create_dir_all(base.join("a").join("sub")).unwrap();
    let (a, b) = (base.join("a"), base.join("b"));
    (temp_dir, a, b)
}

fn plain_watcher() -> MultiRepoWatcher<RecordingTarget> {
    recording_watcher(test_registry(true), no_fault())
}

mod clients;
mod events;
mod model;
mod registration;
mod reregistration;
