//! The notify backend behind a [`FileSystemWatcher`].

use super::super::watch_set::{OsOp, WatchMode, WatchSet};
use super::super::{
    WatchRegistry, is_git_noise_path, is_git_noise_relative, is_submodule_git_noise_dir,
    path_after_last_git_component,
};
use super::attribution::{is_directory_create, is_in_git_dir, is_poll_directory_mtime_noise};
use super::ignore::force_added::prime_force_added;
use super::meta_poll::MetadataPoller;
use super::queue::EventSender;
use super::{FileSystemWatcher, holds_force_added, path_is_gitignored};
use crate::sync_ext::MutexExt;
use crate::{Error, Result};
use notify::event::{EventKind, RemoveKind};
use notify::{Event, PathOp, PollWatcher, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Which notify backend is armed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum BackendKind {
    /// `notify::RecommendedWatcher`.
    Native,
    /// `notify::PollWatcher`, used only when native proved silent.
    Poll,
}

impl BackendKind {
    /// Debug-log label.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Poll => "poll",
        }
    }

    /// Whether removing one watch can remove overlapping ones.
    pub(super) const fn removal_cascades(self) -> bool {
        match self {
            Self::Native => NATIVE_REMOVAL_CASCADES,
            Self::Poll => false,
        }
    }
}

/// Whether native removal of one path also drops overlapping watches
/// (inotify/kqueue share descriptors; `FSEvents`/`ReadDirectoryChangesW` don't).
pub(super) const NATIVE_REMOVAL_CASCADES: bool =
    !cfg!(any(target_os = "macos", target_os = "windows"));

/// One logical `(path, mode)` registration.
#[derive(Debug)]
pub(super) struct Registration {
    /// Unmatched `watch` calls.
    pub(super) owners: u32,
    /// OS-level targets held; ordered so a removed subtree is a contiguous range.
    pub(super) targets: BTreeSet<(PathBuf, WatchMode)>,
}

/// The armed notify backend plus the paths it must watch.
///
/// One mutex so a backend swap and a concurrent `watch()` can't interleave.
/// Leaf lock: never held while taking `MultiRepoWatcher` locks or invoking callbacks.
pub(super) struct WatcherBackend {
    /// `None` once stopped.
    pub(super) watcher: Option<Box<dyn Watcher + Send>>,
    /// Logical registrations; single source of truth for what callers asked to watch.
    pub(super) registrations: BTreeMap<(PathBuf, WatchMode), Registration>,
    /// Ref-counted OS watches shared across overlapping registrations.
    pub(super) os: WatchSet,
    pub(super) kind: BackendKind,
    /// Mirrors `kind == Poll` for readers that must not take this mutex (the
    /// event thread's poll-expansion bookkeeping); set by [`Self::set_kind`].
    pub(super) poll_active: Arc<AtomicBool>,
    /// Counts the directories that joined or left a poll expansion because
    /// they were created or removed. A walk of the tree taken under an older
    /// count may lack a directory that exists now, or hold one that is gone.
    expansion_epoch: u64,
}

/// What [`WatcherBackend::rebuild_poll_expansion`] did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PollRebuild {
    /// The root is no longer polled through an expansion; nothing to do.
    Gone,
    /// Directories were created or removed during the walk; walk again.
    Raced,
    /// The expansion now matches the walk; `added` if it gained a directory.
    Applied { added: bool },
}

impl WatcherBackend {
    /// A freshly armed backend with no registrations.
    pub(super) fn armed(watcher: Box<dyn Watcher + Send>, kind: BackendKind) -> Self {
        Self {
            watcher: Some(watcher),
            registrations: BTreeMap::new(),
            os: WatchSet::new(kind.removal_cascades()),
            kind,
            poll_active: Arc::new(AtomicBool::new(kind == BackendKind::Poll)),
            expansion_epoch: 0,
        }
    }

    /// Switch the backend kind, keeping [`Self::poll_active`] in step.
    pub(super) fn set_kind(&mut self, kind: BackendKind) {
        self.kind = kind;
        self.poll_active
            .store(kind == BackendKind::Poll, Ordering::Release);
    }

    /// OS-level targets a `(path, mode)` registration arms on a `kind` backend.
    pub(super) fn targets_for(
        kind: BackendKind,
        path: &Path,
        mode: WatchMode,
        poll_targets: Option<Vec<PathBuf>>,
    ) -> BTreeSet<(PathBuf, WatchMode)> {
        match (kind, mode, poll_targets) {
            // Already expanded, so each directory is armed shallow.
            (BackendKind::Poll, WatchMode::Recursive, Some(targets)) => targets
                .into_iter()
                .map(|target| (target, WatchMode::Shallow))
                .collect(),
            _ => BTreeSet::from([(path.to_path_buf(), mode)]),
        }
    }

    fn release_os_target(os: &mut WatchSet, target: &Path, target_mode: WatchMode) -> Vec<OsOp> {
        os.release(target, target_mode).unwrap_or_else(|| {
            debug_assert!(
                false,
                "WatchSet divergence: release called on unheld ({}, {target_mode:?})",
                target.display()
            );
            crate::debug::write_debug_log(
                "watcher",
                &format!(
                    "WatchSet divergence: release called on unheld ({}, {target_mode:?})",
                    target.display()
                ),
            );
            Vec::new()
        })
    }

    /// Add one owner of `(path, mode)`, arming any newly required OS watches.
    ///
    /// # Errors
    /// Returns an error, with OS changes rolled back, if a target is rejected.
    pub(super) fn acquire(
        &mut self,
        path: &Path,
        mode: WatchMode,
        poll_targets: Option<Vec<PathBuf>>,
    ) -> Result<()> {
        if self.watcher.is_none() {
            return Ok(());
        }
        let key = (path.to_path_buf(), mode);
        if let Some(registration) = self.registrations.get_mut(&key) {
            registration.owners = registration.owners.saturating_add(1);
            return Ok(());
        }

        let targets = Self::targets_for(self.kind, path, mode, poll_targets);
        let mut ops = Vec::new();
        for (target, target_mode) in &targets {
            ops.extend(self.os.acquire(target, *target_mode));
        }
        let failures = self.apply(&ops);
        let own_failure = failures
            .into_iter()
            .find(|(failed, _)| targets.iter().any(|(target, _)| target == failed));
        if let Some((_, error)) = own_failure {
            let mut rollback = Vec::new();
            for (target, target_mode) in &targets {
                rollback.extend(Self::release_os_target(&mut self.os, target, *target_mode));
            }
            self.apply(&rollback);
            return Err(Error::watcher(format!("Failed to watch path: {error}")));
        }

        self.registrations
            .insert(key, Registration { owners: 1, targets });
        Ok(())
    }

    /// Drop one owner of `(path, mode)`; OS watches go once no registration targets them.
    ///
    /// # Errors
    /// Returns an error if no owner holds `(path, mode)`.
    pub(super) fn release(&mut self, path: &Path, mode: WatchMode) -> Result<()> {
        if self.watcher.is_none() {
            return Ok(());
        }
        let key = (path.to_path_buf(), mode);
        let Some(registration) = self.registrations.get_mut(&key) else {
            return Err(Error::watcher(format!(
                "Failed to unwatch path: {} is not watched ({mode:?})",
                path.display()
            )));
        };
        if registration.owners > 1 {
            registration.owners = registration.owners.saturating_sub(1);
            return Ok(());
        }
        let Some(released) = self.registrations.remove(&key) else {
            return Ok(());
        };
        let mut ops = Vec::new();
        for (target, target_mode) in &released.targets {
            ops.extend(Self::release_os_target(&mut self.os, target, *target_mode));
        }
        self.apply(&ops);
        Ok(())
    }

    /// Apply `ops` as one batch (one `FSEventStream` rebuild on macOS), returning
    /// failed adds. Removal failures are only logged.
    pub(super) fn apply(&mut self, ops: &[OsOp]) -> Vec<(PathBuf, notify::Error)> {
        let mut failures = Vec::new();
        if ops.is_empty() {
            return failures;
        }
        let Some(watcher) = self.watcher.as_mut() else {
            return failures;
        };
        let mut pending: Vec<PathOp> = ops
            .iter()
            .map(|op| match op {
                OsOp::Add(path, mode) => match mode.recursive_mode() {
                    RecursiveMode::Recursive => PathOp::watch_recursive(path),
                    RecursiveMode::NonRecursive => PathOp::watch_non_recursive(path),
                },
                OsOp::Remove(path) => PathOp::unwatch(path),
            })
            .collect();
        // `update_paths` applies the batch in order and stops at the first error,
        // returning the operations it did not attempt; log or record that one
        // operation and resubmit the rest, so one bad path cannot drop the batch.
        while !pending.is_empty() {
            let Err(error) = watcher.update_paths(std::mem::take(&mut pending)) else {
                break;
            };
            if error.origin.is_none() {
                crate::debug_log!(
                    "watcher",
                    "failed to commit watch changes: {}",
                    error.source
                );
                break;
            }
            let attempted = ops.len().saturating_sub(error.remaining.len());
            let failed = attempted.checked_sub(1).and_then(|index| ops.get(index));
            match failed {
                Some(OsOp::Add(path, mode)) => {
                    crate::debug_log!(
                        "watcher",
                        "failed to watch {} ({mode:?}): {}",
                        path.display(),
                        error.source
                    );
                    self.os.record_failed_add(path, *mode);
                    failures.push((path.clone(), error.source));
                }
                Some(OsOp::Remove(path)) => {
                    crate::debug_log!(
                        "watcher",
                        "failed to unwatch {}: {}",
                        path.display(),
                        error.source
                    );
                }
                None => {}
            }
            pending = error.remaining;
        }
        failures
    }

    /// Whether a registration delivers events for `target`.
    pub(super) fn covers(&self, target: &Path) -> bool {
        self.registrations.keys().any(|(watched, mode)| match mode {
            WatchMode::Recursive => target.starts_with(watched),
            WatchMode::Shallow => watched == target,
        })
    }

    /// Recursive registrations whose poll expansion holds `dir`'s parent but not
    /// `dir`. Empty off the poll backend.
    pub(super) fn poll_expansion_owners(&self, dir: &Path) -> Vec<PathBuf> {
        if self.kind != BackendKind::Poll || self.watcher.is_none() {
            return Vec::new();
        }
        let Some(parent) = dir.parent() else {
            return Vec::new();
        };
        let parent_target = (parent.to_path_buf(), WatchMode::Shallow);
        let dir_target = (dir.to_path_buf(), WatchMode::Shallow);
        self.registrations
            .iter()
            .filter(|((_, mode), registration)| {
                *mode == WatchMode::Recursive
                    && registration.targets.contains(&parent_target)
                    && !registration.targets.contains(&dir_target)
            })
            .map(|((root, _), _)| root.clone())
            .collect()
    }

    /// Roots of the recursive registrations.
    pub(super) fn recursive_roots(&self) -> Vec<PathBuf> {
        self.registrations
            .keys()
            .filter(|(_, mode)| *mode == WatchMode::Recursive)
            .map(|(root, _)| root.clone())
            .collect()
    }

    /// The count a walk of `root` must be taken under to be applied by
    /// [`Self::rebuild_poll_expansion`]; `None` when `root` has no poll expansion.
    pub(super) fn poll_expansion_epoch(&self, root: &Path) -> Option<u64> {
        if self.kind != BackendKind::Poll || self.watcher.is_none() {
            return None;
        }
        let registration = self
            .registrations
            .get(&(root.to_path_buf(), WatchMode::Recursive))?;
        registration
            .targets
            .contains(&(root.to_path_buf(), WatchMode::Shallow))
            .then_some(self.expansion_epoch)
    }

    /// Make `root`'s poll expansion the directories in `wanted`, a walk of the
    /// tree taken while the count was `epoch`: arm the ones it lacks, release
    /// the ones it no longer lists, as one batch. `root` itself always stays.
    ///
    /// A walk that raced a created or removed directory is refused, unless
    /// `tolerate_race`: then it only arms what is missing, since a directory
    /// it lacks may have been created after it passed.
    pub(super) fn rebuild_poll_expansion(
        &mut self,
        root: &Path,
        wanted: Vec<PathBuf>,
        epoch: u64,
        tolerate_race: bool,
    ) -> PollRebuild {
        let Some(current_epoch) = self.poll_expansion_epoch(root) else {
            return PollRebuild::Gone;
        };
        let raced = current_epoch != epoch;
        if raced && !tolerate_race {
            return PollRebuild::Raced;
        }
        let root_target = (root.to_path_buf(), WatchMode::Shallow);
        let Some(registration) = self
            .registrations
            .get_mut(&(root.to_path_buf(), WatchMode::Recursive))
        else {
            return PollRebuild::Gone;
        };
        let wanted_targets: BTreeSet<(PathBuf, WatchMode)> = wanted
            .into_iter()
            .map(|dir| (dir, WatchMode::Shallow))
            .collect();
        let mut ops = Vec::new();
        if !raced {
            let dropped: Vec<(PathBuf, WatchMode)> = registration
                .targets
                .iter()
                .filter(|target| **target != root_target && !wanted_targets.contains(*target))
                .cloned()
                .collect();
            for target in &dropped {
                registration.targets.remove(target);
                ops.extend(Self::release_os_target(&mut self.os, &target.0, target.1));
            }
        }
        let mut added = false;
        for target in wanted_targets {
            if registration.targets.contains(&target) {
                continue;
            }
            ops.extend(self.os.acquire(&target.0, WatchMode::Shallow));
            registration.targets.insert(target);
            added = true;
        }
        // Kept in the expansion on failure, as a created directory is.
        for (path, error) in self.apply(&ops) {
            crate::debug_log!(
                "watcher",
                "poll backend could not arm {}: {error}",
                path.display()
            );
        }
        PollRebuild::Applied { added }
    }

    /// Add each root's newly found directories to its poll expansion, skipping
    /// released roots and already-held directories.
    pub(super) fn extend_poll_expansion(&mut self, expansions: Vec<(PathBuf, Vec<PathBuf>)>) {
        if self.kind != BackendKind::Poll || self.watcher.is_none() {
            return;
        }
        let mut ops = Vec::new();
        for (root, dirs) in expansions {
            let Some(registration) = self.registrations.get_mut(&(root, WatchMode::Recursive))
            else {
                continue;
            };
            for dir in dirs {
                let target = (dir, WatchMode::Shallow);
                if registration.targets.contains(&target) {
                    continue;
                }
                ops.extend(self.os.acquire(&target.0, WatchMode::Shallow));
                registration.targets.insert(target);
                self.expansion_epoch = self.expansion_epoch.wrapping_add(1);
            }
        }
        // Kept in the expansion on failure; the parent's scan reports removal.
        for (path, error) in self.apply(&ops) {
            crate::debug_log!(
                "watcher",
                "poll backend could not arm new {}: {error}",
                path.display()
            );
        }
    }

    /// Drop `removed` and its subtree from every recursive poll expansion.
    /// Roots stay: `PollWatcher` watches by path and survives recreation.
    pub(super) fn drop_poll_expansion(&mut self, removed: &Path) {
        if self.kind != BackendKind::Poll || self.watcher.is_none() {
            return;
        }
        let mut ops = Vec::new();
        for ((root, mode), registration) in &mut self.registrations {
            if *mode != WatchMode::Recursive {
                continue;
            }
            // Component-wise ordering makes the subtree a contiguous range.
            let gone: Vec<(PathBuf, WatchMode)> = registration
                .targets
                .range((removed.to_path_buf(), WatchMode::Shallow)..)
                .take_while(|(target, _)| target.starts_with(removed))
                .filter(|(target, _)| target != root)
                .cloned()
                .collect();
            for gone_target in &gone {
                self.expansion_epoch = self.expansion_epoch.wrapping_add(1);
                registration.targets.remove(gone_target);
                let (target, target_mode) = gone_target;
                ops.extend(Self::release_os_target(&mut self.os, target, *target_mode));
            }
        }
        self.apply(&ops);
    }
}

/// Build the OS-native backend (`notify::RecommendedWatcher`).
///
/// Directory symlinks are not followed: inotify would otherwise walk the same
/// inode under two paths and report a real file under the symlink's spelling
/// (`node_modules/@scope/pkg/...`), where the ignore filter drops it. The poll
/// backend never follows them either.
///
/// # Errors
/// Returns an error if the platform backend cannot be initialized.
pub(super) fn build_native_watcher(event_tx: &EventSender) -> Result<Box<dyn Watcher + Send>> {
    let tx_clone = event_tx.clone();
    let watcher = RecommendedWatcher::new(
        move |res: notify::Result<Event>| FileSystemWatcher::forward_event(&tx_clone, res),
        notify::Config::default().with_follow_symlinks(false),
    )
    .map_err(|e| Error::watcher(format!("Failed to create file watcher: {e}")))?;
    Ok(Box::new(watcher))
}

/// Poll backend that compares git metadata more closely than the worktree.
///
/// Two pollers share one event channel. notify's `PollWatcher` compares only
/// whole-second mtimes, so a same-second same-size rewrite of a ref, `HEAD`,
/// `index` or `packed-refs` would be missed; `gitdir` is therefore a
/// [`MetadataPoller`] comparing size, mtime, inode and ctime, which sees those
/// rewrites without reading file contents. `worktree` is a `PollWatcher` on
/// mtime alone.
pub(super) struct SplitPollWatcher {
    gitdir: MetadataPoller,
    worktree: PollWatcher,
    registry: Arc<WatchRegistry>,
}

/// Whether the poll backend watches `path` with the [`MetadataPoller`]: git
/// metadata outside the `objects` store. Object files are written once under
/// content-addressed names, so name and mtime already show a change. Only the
/// part below the git directory can name the store, so a repository inside a
/// directory named `objects` keeps the metadata poller.
pub(super) fn routes_to_gitdir(path: &Path, registry: &WatchRegistry) -> bool {
    let outside_objects = |below_gitdir: &Path| {
        !below_gitdir
            .components()
            .any(|component| component.as_os_str() == "objects")
    };
    path_after_last_git_component(path).is_some_and(outside_objects)
        || registry
            .path_below_registered_gitdir(path)
            .is_some_and(outside_objects)
}

impl SplitPollWatcher {
    /// Both inner pollers, forwarding to clones of `event_tx`.
    ///
    /// # Errors
    /// Returns an error if either poller cannot be initialized.
    pub(super) fn new_split(
        event_tx: &EventSender,
        poll_interval: Duration,
        registry: Arc<WatchRegistry>,
    ) -> Result<Self> {
        let gitdir = MetadataPoller::new(event_tx, poll_interval)
            .map_err(|e| Error::watcher(format!("Failed to create poll-fallback watcher: {e}")))?;
        Ok(Self {
            gitdir,
            worktree: Self::worktree_half(event_tx, poll_interval)?,
            registry,
        })
    }

    /// The worktree poller; directory-mtime echoes of child changes are dropped.
    fn worktree_half(event_tx: &EventSender, poll_interval: Duration) -> Result<PollWatcher> {
        let tx_clone = event_tx.clone();
        PollWatcher::new(
            move |res: notify::Result<Event>| match res {
                Ok(event) if is_poll_directory_mtime_noise(&event) => {}
                other => FileSystemWatcher::forward_event(&tx_clone, other),
            },
            notify::Config::default()
                .with_poll_interval(poll_interval)
                .with_follow_symlinks(false),
        )
        .map_err(|e| Error::watcher(format!("Failed to create poll-fallback watcher: {e}")))
    }
}

impl Watcher for SplitPollWatcher {
    fn new<F: notify::EventHandler>(
        _event_handler: F,
        _config: notify::Config,
    ) -> notify::Result<Self> {
        Err(notify::Error::generic(
            "SplitPollWatcher is built with SplitPollWatcher::new_split",
        ))
    }

    /// Git metadata goes to the [`MetadataPoller`], which arms every target
    /// shallow (the poll expansion already lists each directory).
    fn watch(&mut self, path: &Path, recursive_mode: notify::RecursiveMode) -> notify::Result<()> {
        if routes_to_gitdir(path, &self.registry) {
            self.gitdir.watch(path);
            Ok(())
        } else {
            self.worktree.watch(path, recursive_mode)
        }
    }

    /// Asks both pollers: no route table is kept, and the registry predicate may
    /// have changed since `watch`. Succeeds when either held the path.
    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        let from_gitdir = self.gitdir.unwatch(path);
        let from_worktree = self.worktree.unwatch(path);
        from_gitdir.or(from_worktree)
    }

    fn kind() -> notify::WatcherKind {
        notify::WatcherKind::PollWatcher
    }
}

/// Build the polling fallback backend: a [`SplitPollWatcher`].
///
/// # Errors
/// Returns an error if the poll watchers cannot be initialized.
pub(super) fn build_poll_watcher(
    event_tx: &EventSender,
    poll_interval: Duration,
    registry: Arc<WatchRegistry>,
) -> Result<Box<dyn Watcher + Send>> {
    let watcher = SplitPollWatcher::new_split(event_tx, poll_interval, registry)?;
    Ok(Box::new(watcher))
}

/// Directories under `root` the poll backend arms individually, shallow.
///
/// `PollWatcher` has no `.gitignore` awareness and would re-walk ignored
/// subtrees every tick, pinning a core; this prunes them, and the git
/// directory's `objects`, `logs`, `hooks` and `refs/tags`, whose events are
/// discarded anyway. `root` is always first.
///
/// Arming runs off the event thread, so a worktree `root` also gets its
/// force-added set primed here (it may run `git ls-files`).
pub(super) fn poll_watch_targets(root: &Path, registry: &Arc<WatchRegistry>) -> Vec<PathBuf> {
    if !is_in_git_dir(root) && !routes_to_gitdir(root, registry) {
        prime_force_added(root, registry);
    }
    poll_targets_from(root, root, registry)
}

/// What `dir`, created after `root` was armed, adds to `root`'s poll expansion.
/// Empty if pruned, gone, or a symlink.
pub(super) fn poll_watch_targets_within(
    root: &Path,
    dir: &Path,
    registry: &Arc<WatchRegistry>,
) -> Vec<PathBuf> {
    let is_real_dir = std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir());
    if !is_real_dir || poll_prunes(root, dir, registry) {
        return Vec::new();
    }
    poll_targets_from(root, dir, registry)
}

/// `start` plus every directory below it that `root`'s poll expansion keeps.
pub(super) fn poll_targets_from(
    root: &Path,
    start: &Path,
    registry: &Arc<WatchRegistry>,
) -> Vec<PathBuf> {
    let mut targets = vec![start.to_path_buf()];
    let mut stack = vec![start.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let path = entry.path();
            if poll_prunes(root, &path, registry) {
                continue;
            }
            targets.push(path.clone());
            stack.push(path);
        }
    }

    targets
}

/// Whether `root`'s poll expansion skips `path`: git noise ([`is_git_noise_path`],
/// or the same subtrees below a `root` that is itself a git directory or
/// below a submodule's git directory in `.git/modules`), or a
/// gitignored path outside `.git` (ignore rules never apply inside it). A
/// registered reload path is never skipped for being ignored: its changes
/// reload the config or theme whatever git makes of them. Neither is an
/// ignored directory with a force-added file below it, whose edits change
/// `git status`.
pub(super) fn poll_prunes(root: &Path, path: &Path, registry: &Arc<WatchRegistry>) -> bool {
    if is_git_noise_path(path) || is_submodule_git_noise_dir(path) {
        return true;
    }
    if routes_to_gitdir(root, registry) && path.strip_prefix(root).is_ok_and(is_git_noise_relative)
    {
        return true;
    }
    !is_in_git_dir(path)
        && registry.reload_kind(path).is_none()
        && path_is_gitignored(root, path, registry)
        && !holds_force_added(root, path, registry)
}

/// Keep the poll expansion in step with the tree: `PollWatcher` scans one
/// level deep, so created dirs must join and removed ones leave. No-op on native.
pub(super) fn track_poll_expansion(
    event: &Event,
    backend: &Mutex<WatcherBackend>,
    registry: &Arc<WatchRegistry>,
) {
    match event.kind {
        EventKind::Create(_) => {
            for path in &event.paths {
                if is_directory_create(event.kind, path) {
                    expand_poll_into(path, backend, registry);
                }
            }
        }
        // Files are never expansion targets.
        EventKind::Remove(kind) if kind != RemoveKind::File => {
            let mut backend_guard = backend.lock_or_recover();
            for path in &event.paths {
                backend_guard.drop_poll_expansion(path);
            }
        }
        _ => {}
    }
}

/// Add newly created `dir` and its contents to every owning root's poll expansion.
///
/// Walks with the backend lock released: it may run `git ls-files`.
pub(super) fn expand_poll_into(
    dir: &Path,
    backend: &Mutex<WatcherBackend>,
    registry: &Arc<WatchRegistry>,
) {
    let owners = backend.lock_or_recover().poll_expansion_owners(dir);
    if owners.is_empty() {
        return;
    }
    let expansions: Vec<(PathBuf, Vec<PathBuf>)> = owners
        .into_iter()
        .map(|root| {
            let dirs = poll_watch_targets_within(&root, dir, registry);
            (root, dirs)
        })
        .collect();
    backend.lock_or_recover().extend_poll_expansion(expansions);
}
