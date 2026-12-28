//! The force-added file set (`git add -f`): tracked files that match an
//! ignore rule, so their edits still change `git status`.

use super::super::WatchRegistry;
use super::super::submodule_links::refresh_with_owners;
use super::{FileFingerprint, Lookup};
use crate::cache::bounded::{IGNORE_CACHE_CAPACITY, evict_to_capacity};
use crate::sync_ext::MutexExt;
use crate::watcher::{GitPaths, PendingCallback, PendingEvent};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long the result of a failed `git ls-files` (the previous set, or empty)
/// is served before it is retried; an index change retries it sooner.
const FORCE_ADDED_RETRY: Duration = Duration::from_secs(30);

/// Listings one refresh runs before it uses a listing that raced an index
/// write or a rule change as it is.
pub(in crate::watcher::filesystem) const LISTING_ATTEMPTS: usize = 3;

/// An event path judged ignored on the event thread, and the callback of the
/// watcher that saw it.
#[derive(Clone, Copy)]
struct Waiter<'a> {
    path: &'a Path,
    callback: &'a Arc<PendingCallback>,
}

/// Event paths suppressed while a listing ran: the set they were judged
/// against may have been missing them.
#[derive(Default)]
struct Waiting {
    /// At most [`GitPaths::MAX_PATHS`], each with its own watcher's callback,
    /// so a watcher sharing the registry never receives another's paths.
    paths: Vec<(PathBuf, Arc<PendingCallback>)>,
    /// The watcher whose path found `paths` full.
    overflowed: Option<Arc<PendingCallback>>,
}

impl Waiting {
    /// Record `waiter`, once per path and watcher.
    fn push(&mut self, waiter: Waiter<'_>) {
        let known = self
            .paths
            .iter()
            .any(|(path, callback)| path == waiter.path && Arc::ptr_eq(callback, waiter.callback));
        if known {
            return;
        }
        if self.paths.len() < GitPaths::MAX_PATHS {
            self.paths
                .push((waiter.path.to_path_buf(), Arc::clone(waiter.callback)));
        } else if self.overflowed.is_none() {
            self.overflowed = Some(Arc::clone(waiter.callback));
        }
    }

    /// Report the paths the listing shows to be tracked: in `current` and not
    /// in `previous`, whose members were delivered when their event was judged.
    /// `raced` means the index or the rules changed during every one of the
    /// [`LISTING_ATTEMPTS`] listings, so the last proves nothing about a path
    /// it lacks and every such path is reported.
    /// Each report also goes to the watched superprojects of `repo_root`.
    /// Runs with no lock held.
    fn deliver(
        self,
        repo_root: &Path,
        registry: &WatchRegistry,
        previous: &HashSet<PathBuf>,
        current: &HashSet<PathBuf>,
        raced: bool,
    ) {
        let nothing_listed = previous.is_empty() && current.is_empty();
        for (path, callback) in self.paths {
            let tracked = if nothing_listed {
                raced
            } else {
                // Match the canonical form stored by `tracked_ignored_files`.
                let candidate = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                !previous.contains(&candidate) && (raced || current.contains(&candidate))
            };
            if tracked {
                refresh_with_owners(repo_root, registry, &callback, |root| {
                    PendingEvent::git(root, path.clone())
                });
            }
        }
        if let Some(callback) = self.overflowed
            && (raced || !current.is_empty())
        {
            refresh_with_owners(repo_root, registry, &callback, PendingEvent::git_whole_repo);
        }
    }
}

/// A cached force-added set and the index fingerprint it came from.
pub(in crate::watcher::filesystem) struct CachedForceAdded {
    files: Arc<HashSet<PathBuf>>,
    index_signature: FileFingerprint,
    /// [`super::IgnoreCaches::rules_generation`] when the listing started: an ignore
    /// rule can change the answer without touching the index.
    rules_generation: u64,
    /// A lookup has landed; until then `files` is the empty placeholder.
    populated: bool,
    /// When the last `git ls-files` failed; it is retried after
    /// [`FORCE_ADDED_RETRY`] even if the index is unchanged.
    failed_at: Option<Instant>,
    /// A run is in flight; prevents one `git ls-files` per event.
    refreshing: bool,
    /// Event paths to judge again when the running listing lands.
    waiting: Waiting,
    /// Recency tick for eviction.
    last_used: u64,
}

impl CachedForceAdded {
    /// Unpopulated entry; `None` signature never matches a real fingerprint.
    fn placeholder() -> Self {
        Self {
            files: Arc::new(HashSet::new()),
            index_signature: None,
            rules_generation: 0,
            populated: false,
            failed_at: None,
            refreshing: false,
            waiting: Waiting::default(),
            last_used: 0,
        }
    }

    /// Whether the entry needs a new `git ls-files` run.
    fn is_stale(&self, index_signature: FileFingerprint, rules_generation: u64) -> bool {
        !self.populated
            || self.index_signature != index_signature
            || self.rules_generation != rules_generation
            || self
                .failed_at
                .is_some_and(|failed| failed.elapsed() >= FORCE_ADDED_RETRY)
    }

    /// Whether a `git ls-files` run is in flight.
    #[cfg(test)]
    pub(in crate::watcher::filesystem) const fn refreshing(&self) -> bool {
        self.refreshing
    }
}

/// What [`force_added_set`] must do about the entry it just inspected.
enum ForceAddedRefresh {
    /// Entry is current, or a run is already in flight: serve what we have.
    None,
    /// Nothing computed yet and the caller may wait: run now, no lock held.
    Inline,
    /// Refresh off-thread, serving the current set (empty if none yet) meanwhile.
    Background,
}

/// Cache of force-added sets, keyed by repo root.
pub(in crate::watcher::filesystem) type ForceAddedCache = Mutex<HashMap<PathBuf, CachedForceAdded>>;

/// Force-added files (`git add -f`) for `repo_root`, cached by index
/// fingerprint and ignore-rule generation. The event thread reads that
/// fingerprint as [`super::IgnoreCaches::index_fingerprint`] keeps it, not from the
/// file for every ignored path.
///
/// The shared mutex is never held across `git ls-files`. A stale set is served
/// while one background thread refreshes. Only a [`Lookup::Wait`] caller runs
/// the first lookup inline; the event thread never runs git and is served the
/// empty set until the first listing lands.
pub(in crate::watcher::filesystem) fn force_added_set(
    repo_root: &Path,
    registry: &Arc<WatchRegistry>,
    lookup: Lookup,
) -> Arc<HashSet<PathBuf>> {
    force_added_set_or_wait(repo_root, registry, lookup, None)
}

/// [`force_added_set`] that also records `waiter` when the served set may be
/// replaced by a running listing. A path suppressed against that set is
/// reported once the listing shows it to be tracked ([`Waiting::deliver`]).
fn force_added_set_or_wait(
    repo_root: &Path,
    registry: &Arc<WatchRegistry>,
    lookup: Lookup,
    waiter: Option<Waiter<'_>>,
) -> Arc<HashSet<PathBuf>> {
    let index_signature = registry.ignore().index_fingerprint(repo_root, lookup);
    let rules_generation = registry.ignore().rules_generation();
    let tick = registry.ignore().next_tick();

    let (files, refresh) = {
        let mut cache = registry.ignore().force_added.lock_or_recover();
        let cached = cache
            .entry(repo_root.to_path_buf())
            .or_insert_with(CachedForceAdded::placeholder);
        cached.last_used = tick;
        let refresh = if cached.refreshing || !cached.is_stale(index_signature, rules_generation) {
            ForceAddedRefresh::None
        } else {
            cached.refreshing = true;
            if !cached.populated && lookup == Lookup::Wait {
                ForceAddedRefresh::Inline
            } else {
                ForceAddedRefresh::Background
            }
        };
        if cached.refreshing
            && let Some(suppressed) = waiter
        {
            cached.waiting.push(suppressed);
        }
        let files = Arc::clone(&cached.files);
        evict_to_capacity(&mut cache, IGNORE_CACHE_CAPACITY, |entry| entry.last_used);
        drop(cache);
        (files, refresh)
    };

    match refresh {
        ForceAddedRefresh::None => files,
        ForceAddedRefresh::Inline => refresh_force_added(repo_root, registry),
        ForceAddedRefresh::Background => {
            let repo_root_owned = repo_root.to_path_buf();
            // Owned handle: the thread outlives this call.
            let registry_for_refresh = Arc::clone(registry);
            thread::spawn(move || {
                drop(refresh_force_added(&repo_root_owned, &registry_for_refresh));
            });
            files
        }
    }
}

/// Run `git ls-files` with no lock held, store the result, clear `refreshing`
/// and report the waiting paths the new set holds. Fingerprinting before the
/// run means a racing index write or rule change leaves it stale.
///
/// A listing that raced one is run again, up to [`LISTING_ATTEMPTS`] in all:
/// the rules counter is shared, so the change may be another repository's,
/// and reporting every waiting path for it would scan this one for ignored
/// churn. Paths held during the reruns wait for the last listing too.
///
/// A failed run keeps the previous set and is retried after
/// [`FORCE_ADDED_RETRY`], so a timeout is never cached as an answer; its
/// waiting paths are dropped.
fn refresh_force_added(repo_root: &Path, registry: &WatchRegistry) -> Arc<HashSet<PathBuf>> {
    let ignore = registry.ignore();
    let mut attempts_left = LISTING_ATTEMPTS;
    let (index_signature, rules_generation, listed, raced) = loop {
        let index_signature = ignore.index_fingerprint(repo_root, Lookup::Wait);
        let rules_generation = ignore.rules_generation();
        let listed = (ignore.ls_files)(repo_root);
        let raced = ignore.index_fingerprint(repo_root, Lookup::Wait) != index_signature
            || ignore.rules_generation() != rules_generation;
        attempts_left = attempts_left.saturating_sub(1);
        if !raced || listed.is_none() || attempts_left == 0 {
            break (index_signature, rules_generation, listed, raced);
        }
    };
    let tick = ignore.next_tick();

    let mut cache = ignore.force_added.lock_or_recover();
    let cached = cache
        .entry(repo_root.to_path_buf())
        .or_insert_with(CachedForceAdded::placeholder);
    // A failure answers for this index too, or every lookup would rerun it.
    cached.index_signature = index_signature;
    cached.rules_generation = rules_generation;
    let waiting = std::mem::take(&mut cached.waiting);
    let previous = Arc::clone(&cached.files);
    let relisted = cached.populated;
    let landed = listed.is_some();
    if let Some(files) = listed {
        cached.files = Arc::new(files.into_iter().collect());
        cached.failed_at = None;
    } else {
        crate::debug_log!(
            "watcher",
            "git ls-files failed for {}; retrying in {}s",
            repo_root.display(),
            FORCE_ADDED_RETRY.as_secs()
        );
        cached.failed_at = Some(Instant::now());
    }
    cached.populated = true;
    cached.refreshing = false;
    cached.last_used = tick;
    let files = Arc::clone(&cached.files);
    evict_to_capacity(&mut cache, IGNORE_CACHE_CAPACITY, |entry| entry.last_used);
    drop(cache);
    if landed {
        waiting.deliver(repo_root, registry, &previous, &files, raced);
        // Not for a first listing: an arming walk runs it before it looks.
        if relisted && *previous != *files {
            for listener in ignore.listeners() {
                listener.force_added_changed(repo_root);
            }
        }
    }
    files
}

/// Run the first force-added lookup for `repo_root` now, unless one has landed
/// or is running. Arming walks run off the event thread, so they prime the set
/// the event thread would otherwise only start in the background.
pub(in crate::watcher::filesystem) fn prime_force_added(
    repo_root: &Path,
    registry: &Arc<WatchRegistry>,
) {
    drop(force_added_set(repo_root, registry, Lookup::Wait));
}

/// Whether `path` is a force-added tracked file despite matching an ignore
/// rule. With `callback`, a `false` given while a listing runs is provisional:
/// the path is reported to it if the listing shows the file to be tracked.
pub(in crate::watcher::filesystem) fn is_force_added(
    repo_root: &Path,
    path: &Path,
    registry: &Arc<WatchRegistry>,
    lookup: Lookup,
    callback: Option<&Arc<PendingCallback>>,
) -> bool {
    let waiter = callback.map(|deliver_to| Waiter {
        path,
        callback: deliver_to,
    });
    let set = force_added_set_or_wait(repo_root, registry, lookup, waiter);
    if set.is_empty() {
        return false;
    }
    // Match the canonical form stored by `tracked_ignored_files`.
    let candidate = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    set.contains(&candidate)
}
