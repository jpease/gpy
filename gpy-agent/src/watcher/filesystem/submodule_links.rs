//! Which watched repositories hold another repository as a submodule.
//!
//! An edit in a watched submodule is attributed to the submodule alone, yet it
//! also changes how its superproject reports the gitlink. The event thread
//! cannot ask git on every event, so the relation of each watched repository to
//! each watched repository above it is looked up once on a background thread
//! and cached here.
//!
//! A submodule that keeps its own `.git` directory moves its commit there, and
//! nothing in the path of that change names the superproject, unlike one below
//! the superproject's `.git/modules`
//! ([`WatchRegistry::attribute_submodule_parents`]). The same relation answers
//! for it, watched or not: a repository nobody watches is linked to the watched
//! ones above it when its git directory first changes. It also answers for the
//! superproject a `.git/modules` path names, whose own superproject shows the
//! change in turn.
//!
//! A submodule whose git directory is elsewhere (`--separate-git-dir`, a linked
//! worktree) is known by the registration of that directory, so only while it
//! is watched. Unwatched, its git directory has no watch either, and only its
//! `.git` file says where that is.
//!
//! A link is looked up when either repository is armed and again when the
//! parent's index changes, the only file that can turn a path into a gitlink or
//! back, or when events were dropped for either repository, since that change
//! may be among them. It is dropped when either repository stops being
//! watched. A lookup that fails is not an answer: the link stays unknown until
//! the next of those triggers, and meanwhile the parent is refreshed as it
//! would be were the child not watched separately. The link of an unwatched
//! child is dropped instead of looked up again, and made anew when the child
//! changes next: a repository may hold any number of them.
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

/// What changed in a repository, which decides who else reports it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ChildChange {
    /// Files in its working tree. A parent that reports no working-tree
    /// changes of its own reports none of its submodules' either.
    WorkingTree,
    /// Its git directory, or something unknown that may include it.
    GitDir,
}

impl ChildChange {
    /// Whether `parent`, known to hold the repository, is to be refreshed.
    fn shows_in(self, parent: &Path, registry: &WatchRegistry) -> bool {
        match self {
            Self::WorkingTree => registry.root_worktree_watched(parent),
            Self::GitDir => registry.root_is_registered(parent),
        }
    }
}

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

/// What an eligible change in the child means for the parent of one link.
enum Verdict {
    /// Refresh the parent now.
    Refresh,
    /// A lookup that may show a gitlink is running: decide when it lands.
    Wait,
    /// The parent's status cannot have changed.
    Quiet,
}

/// One watched repository above a child.
struct Link {
    parent: PathBuf,
    /// The parent's `<gitdir>/index`, as resolved by the last lookup; empty
    /// before the first. A change there starts a new lookup.
    parent_index: PathBuf,
    /// The child is not watched: the link was made for a change in its git
    /// directory and lasts until something may have changed the answer.
    on_demand: bool,
    answer: Answer,
    /// A lookup thread owns this link.
    running: bool,
    /// The parent's index changed after the running lookup started, so its
    /// result may describe the previous index and it runs again.
    stale: bool,
    /// Tells this link from one created anew for the same pair while a lookup
    /// of the previous one ran.
    epoch: u64,
    /// Watchers that saw a change in the child while a lookup that may show a
    /// gitlink ran. One entry per watcher however many changes it saw, with
    /// the one that reaches the most parents.
    waiting: Vec<(Arc<PendingCallback>, ChildChange)>,
}

impl Link {
    const fn new(parent: PathBuf, epoch: u64) -> Self {
        Self {
            parent,
            parent_index: PathBuf::new(),
            on_demand: false,
            answer: Answer::Unknown,
            running: false,
            stale: false,
            epoch,
            waiting: Vec::new(),
        }
    }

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

    fn wait(&mut self, callback: &Arc<PendingCallback>, change: ChildChange) {
        let known = self
            .waiting
            .iter_mut()
            .find(|(watcher, _)| Arc::ptr_eq(watcher, callback));
        match known {
            Some((_, widest)) => *widest = change.max(*widest),
            None => self.waiting.push((Arc::clone(callback), change)),
        }
    }
}

/// A lookup to start: `(parent, child, epoch)`.
pub(crate) type Lookup = (PathBuf, PathBuf, u64);

/// The submodule relations among the roots of one [`WatchRegistry`], keyed by
/// child root. Empty unless a repository lies inside a watched one.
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

    /// Link `child` to each of `parents` it is not linked to yet, and return
    /// the lookups to start for the new links.
    pub(crate) fn link_to<'parents>(
        &self,
        child: &Path,
        parents: impl Iterator<Item = &'parents Path>,
        child_watched: bool,
    ) -> Vec<Lookup> {
        let mut due = Vec::new();
        let mut links = self.links.lock_or_recover();
        for parent in parents {
            let known = links.entry(child.to_path_buf()).or_default();
            if known.iter().any(|link| link.parent == parent) {
                continue;
            }
            let mut link = Link::new(parent.to_path_buf(), self.new_epoch());
            link.on_demand = !child_watched;
            link.request_lookup();
            due.push((link.parent.clone(), child.to_path_buf(), link.epoch));
            known.push(link);
        }
        due
    }

    fn new_epoch(&self) -> u64 {
        self.next_epoch.fetch_add(1, Ordering::Relaxed)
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
/// watched root above and below it.
pub(super) fn repo_armed(root: &Path, registry: &Arc<WatchRegistry>) {
    let pairs: Vec<(PathBuf, PathBuf)> = registry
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
        .collect();
    if pairs.is_empty() {
        return;
    }

    let links = registry.submodule_links();
    let mut due = Vec::new();
    {
        let mut guard = links.links.lock_or_recover();
        for (parent, child) in pairs {
            let parents = guard.entry(child.clone()).or_default();
            let position = parents
                .iter()
                .position(|link| link.parent == parent)
                .unwrap_or_else(|| {
                    parents.push(Link::new(parent.clone(), links.new_epoch()));
                    parents.len().saturating_sub(1)
                });
            if let Some(link) = parents.get_mut(position) {
                link.on_demand = false;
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
    renew_links(registry, |_, link| link.parent_index == path);
}

/// Look every link with one of `roots` as its parent or child up again, in the
/// background: events were dropped there, and the parent index write
/// [`parent_index_changed`] acts on may be one of them.
pub(super) fn events_dropped(roots: &[PathBuf], registry: &Arc<WatchRegistry>) {
    renew_links(registry, |child, link| {
        roots.contains(&link.parent) || roots.iter().any(|root| root == child)
    });
}

/// Look every link whose answer may be `outdated` up again, in the background,
/// or drop it if its child is not watched and no lookup is running for it.
fn renew_links(registry: &Arc<WatchRegistry>, outdated: impl Fn(&Path, &Link) -> bool) {
    let mut due = Vec::new();
    registry
        .submodule_links()
        .links
        .lock_or_recover()
        .retain(|child, parents| {
            parents.retain_mut(|link| {
                if !outdated(child, link) {
                    return true;
                }
                if link.on_demand && !link.running {
                    return false;
                }
                if link.request_lookup() {
                    due.push((link.parent.clone(), child.clone(), link.epoch));
                }
                true
            });
            !parents.is_empty()
        });
    start_lookups(due, registry);
}

/// The watched repositories to refresh now because the git directory of
/// `child`, watched or not, changed: [`owners_to_refresh`], after
/// linking `child` to the watched repositories above it. No git and no
/// filesystem access; a new link is looked up in the background.
pub(super) fn owners_of_moved_repo(
    child: &Path,
    registry: &Arc<WatchRegistry>,
    callback: &Arc<PendingCallback>,
) -> Vec<PathBuf> {
    start_lookups(registry.link_to_roots_above(child), registry);
    owners_to_refresh(child, registry, callback, ChildChange::GitDir)
}

/// The watched repositories to refresh now because of `change` in `child`:
/// those holding it as a submodule, and in turn those holding them. A parent
/// whose lookup is still running is refreshed through `callback` when it shows
/// a gitlink. Parents the change does not show in are left out.
///
/// One lock and one hash lookup for a repository nothing watched lies above;
/// no git, no filesystem access and, there, no allocation.
pub(super) fn owners_to_refresh(
    child: &Path,
    registry: &WatchRegistry,
    callback: &Arc<PendingCallback>,
    change: ChildChange,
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
                    Verdict::Wait => link.wait(callback, change),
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
    owners.retain(|owner| change.shows_in(owner, registry));
    owners
}

/// Deliver `event_for(root)` for `repo` and for every watched superproject
/// [`owners_to_refresh`] names: a working-tree change in `repo` reported off
/// the event thread changes each owner's gitlink as one reported at once does.
pub(super) fn refresh_with_owners(
    repo: &Path,
    registry: &WatchRegistry,
    callback: &Arc<PendingCallback>,
    event_for: impl Fn(PathBuf) -> PendingEvent,
) {
    for owner in owners_to_refresh(repo, registry, callback, ChildChange::WorkingTree) {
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
/// changes that waited on it: the parent is refreshed for a gitlink and for a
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
        // Known before the query, so an index written after it is noticed.
        let parent_index = index_path(parent);
        {
            let mut guard = links.links.lock_or_recover();
            let Some(link) = find(&mut guard, parent, child, epoch) else {
                return;
            };
            link.parent_index = parent_index;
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

    for (callback, change) in waiting {
        // The changed paths were not kept; the child's root names its gitlink.
        let mut owners = owners_to_refresh(parent, registry, &callback, change);
        if change.shows_in(parent, registry) {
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
