//! Which watched repositories hold another watched repository as a submodule.
//!
//! An edit in a watched submodule is attributed to the submodule alone, yet it
//! also changes how its superproject reports the gitlink. The event thread
//! cannot ask git on every event, so the relation of each watched repository to
//! each watched repository above it is looked up once on a background thread
//! and cached here.
//!
//! A link is looked up when either repository is armed and again when the
//! parent's index changes, the only file that can turn a path into a gitlink or
//! back, or when events were dropped for either repository, since that change
//! may be among them. It is dropped when either repository stops being
//! watched. A lookup that fails is not an answer: the link stays unknown until
//! the next of those triggers, and meanwhile the parent is refreshed as it
//! would be were the child not watched separately.
//!
//! Only a gitlink at the child's own path counts. A submodule nested in a
//! submodule reaches the outermost repository through the watched one between
//! them; with that one unwatched, git names no gitlink for the path.

use super::WatchRegistry;
use crate::git::native::NativeGitBackend;
use crate::sync_ext::MutexExt;
use crate::watcher::{PendingCallback, PendingEvent};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

/// Whether the index of the repository at the first path records the second
/// (relative to it) as a submodule; `None` when git cannot say.
pub(crate) type GitlinkQuery = Arc<dyn Fn(&Path, &Path) -> Option<bool> + Send + Sync>;

/// What the last finished lookup said about one parent and child.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// No lookup has finished, or the last one failed.
    Unknown,
    /// The parent's index holds the child as a submodule.
    Gitlink,
    /// The child is a repository that merely lies inside the parent.
    NotGitlink,
}

/// What an eligible edit in the child means for the parent of one link.
enum Verdict {
    /// Refresh the parent now.
    Refresh,
    /// A lookup that may show a gitlink is running: decide when it lands.
    Wait,
    /// The parent's status cannot have changed.
    Quiet,
}

/// One watched repository above a watched child.
struct Link {
    parent: PathBuf,
    /// The parent's `<gitdir>/index`, as resolved when a repository of the
    /// link was last armed; a change there starts a new lookup.
    parent_index: PathBuf,
    answer: Answer,
    /// A lookup thread owns this link.
    running: bool,
    /// The parent's index changed after the running lookup started, so its
    /// result may describe the previous index and it runs again.
    stale: bool,
    /// Tells this link from one created anew for the same pair while a lookup
    /// of the previous one ran.
    epoch: u64,
    /// Watchers that saw an edit in the child while a lookup that may show a
    /// gitlink ran. One entry per watcher however many edits it saw.
    waiting: Vec<Arc<PendingCallback>>,
}

impl Link {
    const fn verdict(&self) -> Verdict {
        match (self.answer, self.running) {
            // A running lookup refreshes this answer; until it lands the
            // previous one stands.
            (Answer::Gitlink, _) | (Answer::Unknown, false) => Verdict::Refresh,
            (Answer::Unknown | Answer::NotGitlink, true) => Verdict::Wait,
            (Answer::NotGitlink, false) => Verdict::Quiet,
        }
    }

    /// Mark the link for a lookup. `true` when the caller must start the
    /// thread; `false` when the running one picks the request up.
    const fn request_lookup(&mut self) -> bool {
        self.stale = true;
        if self.running {
            return false;
        }
        self.running = true;
        true
    }

    fn wait(&mut self, callback: &Arc<PendingCallback>) {
        if !self
            .waiting
            .iter()
            .any(|known| Arc::ptr_eq(known, callback))
        {
            self.waiting.push(Arc::clone(callback));
        }
    }
}

/// A lookup to start: `(parent, child, epoch)`.
type Lookup = (PathBuf, PathBuf, u64);

/// The submodule relations among the roots of one [`WatchRegistry`], keyed by
/// child root. Empty unless a watched repository lies inside another.
pub(crate) struct SubmoduleLinks {
    links: Mutex<HashMap<PathBuf, Vec<Link>>>,
    next_epoch: AtomicU64,
    query: GitlinkQuery,
}

impl SubmoduleLinks {
    /// No links; relations come from `query`.
    pub(crate) fn new(query: GitlinkQuery) -> Self {
        Self {
            links: Mutex::new(HashMap::new()),
            next_epoch: AtomicU64::new(0),
            query,
        }
    }

    /// Drop every link `root` is the parent or the child of. A lookup still
    /// running for one finds it gone and discards its result.
    pub(crate) fn forget_root(&self, root: &Path) {
        let mut links = self.links.lock_or_recover();
        links.remove(root);
        links.retain(|_, parents| {
            parents.retain(|link| link.parent != root);
            !parents.is_empty()
        });
    }

    /// Drop every link.
    pub(crate) fn clear(&self) {
        self.links.lock_or_recover().clear();
    }

    /// Whether no lookup is running.
    #[cfg(test)]
    pub(crate) fn settled(&self) -> bool {
        self.links
            .lock_or_recover()
            .values()
            .flatten()
            .all(|link| !link.running)
    }

    /// How many links are cached.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.links.lock_or_recover().values().map(Vec::len).sum()
    }
}

impl Default for SubmoduleLinks {
    /// Relations from the parent repository's own git.
    fn default() -> Self {
        Self::new(Arc::new(NativeGitBackend::holds_gitlink))
    }
}

/// Where git keeps the index of the repository at `root`, in the canonical
/// spelling event paths use.
fn index_path(root: &Path) -> PathBuf {
    let git_dir = crate::git::resolve_gitdir(root).unwrap_or_else(|| root.join(".git"));
    std::fs::canonicalize(&git_dir)
        .unwrap_or(git_dir)
        .join("index")
}

/// Look up, in the background, how the freshly armed `root` relates to every
/// watched root above and below it. Runs off the event thread: it reads the
/// parents' `.git` pointers.
pub(super) fn repo_armed(root: &Path, registry: &Arc<WatchRegistry>) {
    let pairs: Vec<(PathBuf, PathBuf, PathBuf)> = registry
        .root_snapshot()
        .into_iter()
        .filter_map(|other| {
            if other == root {
                None
            } else if other.starts_with(root) {
                Some((root.to_path_buf(), other))
            } else if root.starts_with(&other) {
                Some((other, root.to_path_buf()))
            } else {
                None
            }
        })
        .map(|(parent, child)| {
            let index = index_path(&parent);
            (parent, child, index)
        })
        .collect();
    if pairs.is_empty() {
        return;
    }

    let links = registry.submodule_links();
    let mut due = Vec::new();
    {
        let mut guard = links.links.lock_or_recover();
        for (parent, child, parent_index) in pairs {
            let parents = guard.entry(child.clone()).or_default();
            let position = parents
                .iter()
                .position(|link| link.parent == parent)
                .unwrap_or_else(|| {
                    parents.push(Link {
                        parent: parent.clone(),
                        parent_index: PathBuf::new(),
                        answer: Answer::Unknown,
                        running: false,
                        stale: false,
                        epoch: links.next_epoch.fetch_add(1, Ordering::Relaxed),
                        waiting: Vec::new(),
                    });
                    parents.len().saturating_sub(1)
                });
            if let Some(link) = parents.get_mut(position) {
                link.parent_index = parent_index;
                if link.request_lookup() {
                    due.push((parent, child, link.epoch));
                }
            }
        }
    }
    start_lookups(due, registry);
}

/// Look every link whose parent keeps its index at `path` up again, in the
/// background. Called for every event path, so anything not named `index`
/// returns before the lock.
pub(super) fn parent_index_changed(path: &Path, registry: &Arc<WatchRegistry>) {
    if path.file_name() != Some(OsStr::new("index")) {
        return;
    }
    let mut due = Vec::new();
    {
        let mut guard = registry.submodule_links().links.lock_or_recover();
        for (child, parents) in guard.iter_mut() {
            for link in parents.iter_mut() {
                if link.parent_index == path && link.request_lookup() {
                    due.push((link.parent.clone(), child.clone(), link.epoch));
                }
            }
        }
    }
    start_lookups(due, registry);
}

/// Look every link with one of `roots` as its parent or child up again, in the
/// background: events were dropped there, and the parent index write
/// [`parent_index_changed`] acts on may be one of them.
pub(super) fn events_dropped(roots: &[PathBuf], registry: &Arc<WatchRegistry>) {
    let mut due = Vec::new();
    {
        let mut guard = registry.submodule_links().links.lock_or_recover();
        if guard.is_empty() {
            return;
        }
        for (child, parents) in guard.iter_mut() {
            let child_affected = roots.contains(child);
            for link in parents.iter_mut() {
                if (child_affected || roots.contains(&link.parent)) && link.request_lookup() {
                    due.push((link.parent.clone(), child.clone(), link.epoch));
                }
            }
        }
    }
    start_lookups(due, registry);
}

/// The watched repositories to refresh now because an eligible working-tree
/// edit landed in `child`: those holding it as a submodule, and in turn those
/// holding them. A parent whose lookup is still running is refreshed through
/// `callback` when it shows a gitlink. Parents that report no working-tree
/// changes are left out.
///
/// One lock and one hash lookup for a repository nothing watched lies above;
/// no git, no filesystem access and, there, no allocation.
pub(super) fn owners_to_refresh(
    child: &Path,
    registry: &WatchRegistry,
    callback: &Arc<PendingCallback>,
) -> Vec<PathBuf> {
    let mut owners: Vec<PathBuf> = Vec::new();
    {
        let mut guard = registry.submodule_links().links.lock_or_recover();
        if !guard.contains_key(child) {
            return owners;
        }
        let mut current = child.to_path_buf();
        let mut visited = 0_usize;
        loop {
            for link in guard.get_mut(&current).into_iter().flatten() {
                match link.verdict() {
                    Verdict::Refresh if !owners.contains(&link.parent) => {
                        owners.push(link.parent.clone());
                    }
                    Verdict::Wait => link.wait(callback),
                    Verdict::Refresh | Verdict::Quiet => {}
                }
            }
            let Some(next) = owners.get(visited) else {
                break;
            };
            current.clone_from(next);
            visited = visited.saturating_add(1);
        }
    }
    owners.retain(|owner| registry.root_worktree_watched(owner));
    owners
}

/// Deliver `event_for(root)` for `repo` and for every watched superproject
/// [`owners_to_refresh`] names: a change in `repo` reported off the event
/// thread changes each owner's gitlink as one reported at once does.
pub(super) fn refresh_with_owners(
    repo: &Path,
    registry: &WatchRegistry,
    callback: &Arc<PendingCallback>,
    event_for: impl Fn(PathBuf) -> PendingEvent,
) {
    for owner in owners_to_refresh(repo, registry, callback) {
        callback(event_for(owner));
    }
    callback(event_for(repo.to_path_buf()));
}

fn start_lookups(due: Vec<Lookup>, registry: &Arc<WatchRegistry>) {
    for (parent, child, epoch) in due {
        // Owned handle: the thread outlives this call.
        let registry_for_lookup = Arc::clone(registry);
        thread::spawn(move || run_lookup(&registry_for_lookup, &parent, &child, epoch));
    }
}

/// Ask git about one link with no lock held, store the answer, and settle the
/// edits that waited on it: the parent is refreshed for a gitlink and for a
/// failed lookup, which proves nothing, and left alone otherwise.
fn run_lookup(registry: &WatchRegistry, parent: &Path, child: &Path, epoch: u64) {
    let links = registry.submodule_links();
    let Ok(relative) = child.strip_prefix(parent) else {
        return;
    };
    let waiting = loop {
        {
            let mut guard = links.links.lock_or_recover();
            let Some(link) = find(&mut guard, parent, child, epoch) else {
                return;
            };
            link.stale = false;
        }
        let held = (links.query)(parent, relative);
        let mut guard = links.links.lock_or_recover();
        let Some(link) = find(&mut guard, parent, child, epoch) else {
            return;
        };
        if link.stale {
            continue;
        }
        link.running = false;
        link.answer = match held {
            Some(true) => Answer::Gitlink,
            Some(false) => Answer::NotGitlink,
            None => {
                crate::debug_log!(
                    "watcher",
                    "could not tell whether {} is a submodule of {}; refreshing both until the \
                     next lookup",
                    child.display(),
                    parent.display()
                );
                Answer::Unknown
            }
        };
        let waiting = std::mem::take(&mut link.waiting);
        if link.answer == Answer::NotGitlink {
            return;
        }
        break waiting;
    };

    for callback in waiting {
        // The edited paths were not kept; the child's root names its gitlink.
        let mut owners = owners_to_refresh(parent, registry, &callback);
        if registry.root_worktree_watched(parent) {
            owners.push(parent.to_path_buf());
        }
        for owner in owners {
            callback(PendingEvent::git(owner, child.to_path_buf()));
        }
    }
}

fn find<'links>(
    links: &'links mut HashMap<PathBuf, Vec<Link>>,
    parent: &Path,
    child: &Path,
    epoch: u64,
) -> Option<&'links mut Link> {
    links
        .get_mut(child)?
        .iter_mut()
        .find(|link| link.parent == parent && link.epoch == epoch)
}
