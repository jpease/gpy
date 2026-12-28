//! File system watching built on the notify crate.

mod attribution;
mod backend;
mod ignore;
mod meta_poll;
mod poll_rebuild;
mod probe;
mod queue;
mod submodule_links;

use super::registry::own_git_dir_root;
use super::watch_set::WatchMode;
use super::{
    DelayedEventScheduler, PendingCallback, PendingEvent, WatchRegistry,
    language_event_below_reload_path, should_trigger_update,
};
use crate::Result;
use crate::sync_ext::MutexExt;
use attribution::{
    RepoEvidence, attribute_repo, is_directory_create, is_ignore_file, worktree_git_repo,
};
use backend::{
    BackendKind, WatcherBackend, build_native_watcher, build_poll_watcher, poll_watch_targets,
    track_poll_expansion,
};
pub(crate) use ignore::IgnoreCaches;
use ignore::settings::SettingsListener;
use ignore::{EventPathVerdict, holds_force_added, path_is_gitignored};
use notify::Event;
use notify::event::{EventKind, Flag};
use poll_rebuild::PollRebuilder;
use probe::{FallbackPolicy, FilesystemProbes, ProbeContext, ProbeTiming, spawn_health_probe};
use queue::{EVENT_QUEUE_CAPACITY, EventReceiver, EventSender, event_queue};
use submodule_links::ChildChange;
pub(crate) use submodule_links::{Lookup, SubmoduleLinks};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Shared read-only context for one `process_event` call.
struct WorktreeEventContext<'a> {
    event: &'a Event,
    registry: &'a Arc<WatchRegistry>,
    worktree_enabled: bool,
}

/// One raw event path already attributed to a repository root.
struct AttributedWorktreeEvent<'a> {
    event: &'a Event,
    path: &'a Path,
    repo: PathBuf,
    registry: &'a Arc<WatchRegistry>,
}

/// Where the directory-create follow-up refresh goes, and its delay.
struct FollowupHandoff {
    delay: Duration,
    schedule: DelayedEventScheduler,
}

/// Watcher state the event thread shares beyond its channel and stop flag.
struct EventThreadState {
    registry: Arc<WatchRegistry>,
    backend: Arc<Mutex<WatcherBackend>>,
    /// [`WatcherBackend::poll_active`], read without the backend mutex.
    poll_active: Arc<AtomicBool>,
    /// Re-walks a polled root whose ignore rules changed. The thread keeps
    /// it alive, so a stopped watcher stops hearing about settings changes.
    poll_rebuilder: Arc<PollRebuilder>,
}

impl EventThreadState {
    /// The state for a watcher over `backend` that delivers to `callback`,
    /// with its poll rebuilder subscribed to the registry's settings changes.
    fn new(
        registry: &Arc<WatchRegistry>,
        backend: &Arc<Mutex<WatcherBackend>>,
        callback: &Arc<PendingCallback>,
    ) -> Self {
        let poll_active = Arc::clone(&backend.lock_or_recover().poll_active);
        let poll_rebuilder = PollRebuilder::new(
            Arc::clone(backend),
            Arc::clone(&poll_active),
            Arc::clone(registry),
            Arc::clone(callback),
        );
        let listener: Arc<dyn SettingsListener> = Arc::<PollRebuilder>::clone(&poll_rebuilder);
        ignore::settings::subscribe(registry, Arc::downgrade(&listener));
        Self {
            registry: Arc::clone(registry),
            backend: Arc::clone(backend),
            poll_active,
            poll_rebuilder,
        }
    }
}

/// File system watcher using notify crate.
pub struct FileSystemWatcher {
    backend: Arc<Mutex<WatcherBackend>>,
    event_tx: Option<EventSender>,
    handle: Option<thread::JoinHandle<()>>,
    probe_handle: Option<thread::JoinHandle<()>>,
    /// Probes of repositories' own filesystems; `None` unless the policy probes.
    repo_probes: Option<FilesystemProbes>,
    stop_flag: Arc<AtomicBool>,
    /// Shared with the owning coordinator and the event thread.
    registry: Arc<WatchRegistry>,
}

impl FileSystemWatcher {
    /// Create a watcher. `registry: None` allocates a private registry (standalone watchers).
    ///
    /// # Errors
    /// Returns an error if the file watcher cannot be created.
    pub fn new(
        callback: PendingCallback,
        registry: Option<Arc<WatchRegistry>>,
        followup_delay: Duration,
        schedule_delayed: DelayedEventScheduler,
    ) -> Result<Self> {
        let policy = FallbackPolicy::from_env();
        Self::with_fallback_policy(callback, registry, followup_delay, schedule_delayed, policy)
    }

    /// Construction with an explicit [`FallbackPolicy`], so tests avoid env mutation.
    ///
    /// # Errors
    /// Returns an error if the selected notify backend cannot be created.
    fn with_fallback_policy(
        callback: PendingCallback,
        registry: Option<Arc<WatchRegistry>>,
        followup_delay: Duration,
        schedule_delayed: DelayedEventScheduler,
        policy: FallbackPolicy,
    ) -> Result<Self> {
        let shared_registry = registry.unwrap_or_else(|| Arc::new(WatchRegistry::new()));
        let (event_tx, event_rx) = event_queue(EVENT_QUEUE_CAPACITY);

        let (watcher, kind) = match policy {
            FallbackPolicy::ForcePoll { poll_interval } => (
                build_poll_watcher(&event_tx, poll_interval, Arc::clone(&shared_registry))?,
                BackendKind::Poll,
            ),
            FallbackPolicy::NativeOnly | FallbackPolicy::ProbeThenFallback { .. } => {
                (build_native_watcher(&event_tx)?, BackendKind::Native)
            }
        };
        crate::debug_log!(
            "watcher",
            "backend armed: {} (policy: {policy:?})",
            kind.label()
        );

        let backend = Arc::new(Mutex::new(WatcherBackend::armed(watcher, kind)));
        let callback_arc = Arc::new(callback);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let state = EventThreadState::new(&shared_registry, &backend, &callback_arc);
        let handle = Self::spawn_event_thread(
            event_rx,
            callback_arc,
            &stop_flag,
            state,
            FollowupHandoff {
                delay: followup_delay,
                schedule: schedule_delayed,
            },
        );

        let (probe_handle, repo_probes) = match policy {
            FallbackPolicy::ProbeThenFallback {
                probe_timeout,
                poll_interval,
            } => {
                let timing = ProbeTiming {
                    probe_timeout,
                    poll_interval,
                };
                let probe_thread =
                    spawn_health_probe(&backend, &event_tx, &stop_flag, timing, &shared_registry);
                (Some(probe_thread), Some(FilesystemProbes::new(timing)))
            }
            FallbackPolicy::NativeOnly | FallbackPolicy::ForcePoll { .. } => (None, None),
        };

        Ok(Self {
            backend,
            event_tx: Some(event_tx),
            handle: Some(handle),
            probe_handle,
            repo_probes,
            stop_flag,
            registry: shared_registry,
        })
    }

    /// Spawn the thread that drains the event queue into `process_event`.
    ///
    /// A queue overflow dropped events nobody can name, so it becomes a
    /// pathless rescan: a whole-repo refresh of every watched root.
    fn spawn_event_thread(
        events: EventReceiver,
        callback_arc: Arc<PendingCallback>,
        stop_flag: &Arc<AtomicBool>,
        state: EventThreadState,
        followup: FollowupHandoff,
    ) -> thread::JoinHandle<()> {
        let stop_flag_thread = Arc::clone(stop_flag);
        thread::spawn(move || {
            let handle = |event: &Event| {
                // Arm new directories before any refresh scans them; the
                // native backend has no expansion, so skip its mutex there.
                if state.poll_active.load(Ordering::Acquire) {
                    track_poll_expansion(event, &state.backend, &state.registry);
                    state.poll_rebuilder.ignore_files_changed(event);
                    state.poll_rebuilder.index_changed(event);
                    if event.need_rescan() {
                        state.poll_rebuilder.events_dropped(event);
                    }
                }
                Self::process_event(
                    event,
                    &callback_arc,
                    &state.registry,
                    followup.delay,
                    &followup.schedule,
                );
            };
            while let Some(event) = events.recv() {
                if stop_flag_thread.load(Ordering::Relaxed) {
                    break;
                }
                handle(&event);
                if events.take_overflow() {
                    // Debug only: a sustained storm overflows again after every drain.
                    crate::debug_log!(
                        "watcher",
                        "file event queue overflowed; refreshing every watched repository"
                    );
                    handle(&Event::new(EventKind::Other).set_flag(Flag::Rescan));
                }
            }
        })
    }

    /// Forward one raw notify result into the shared event queue.
    ///
    /// `Access` events (inotify arms `OPEN`) are never a change and are dropped
    /// here rather than queued. A watch-limit error means some directories go
    /// unwatched, so it is reported in the warning log, not only the debug log.
    fn forward_event(event_tx: &EventSender, res: notify::Result<Event>) {
        match res {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => {}
            Ok(event) => event_tx.send(event),
            Err(error) if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) => {
                crate::warn_log!(
                    "watcher",
                    "the OS file watch limit is reached; new directories are not \
                     watched and their changes show only after the periodic \
                     reconcile (raise fs.inotify.max_user_watches, or set \
                     GPY_WATCH_FORCE_POLL=1)"
                );
            }
            Err(error) => {
                crate::debug_log!("watcher", "notify backend error: {error}");
            }
        }
    }

    /// Prepare for events from a repository whose watches were just armed.
    ///
    /// Starts its ignore-settings lookup and force-added listing on background
    /// threads, so the event thread (which never runs git) has them before the
    /// first ignored-path event. Likewise asks git whether `git_root` is a
    /// submodule of a watched repository above it, or holds one below it.
    /// Probes the filesystem `git_dir` lives on, once per device, swapping to
    /// polling if the native backend is silent there (only when the fallback
    /// policy probes, and not once stopped).
    pub fn repo_armed(&self, git_root: &Path, git_dir: &Path) {
        ignore::prime_in_background(git_root, &self.registry);
        submodule_links::repo_armed(git_root, &self.registry);
        let (Some(probes), Some(event_tx)) = (&self.repo_probes, &self.event_tx) else {
            return;
        };
        probes.probe(
            git_dir,
            &ProbeContext {
                backend: &self.backend,
                event_tx,
                stop_flag: &self.stop_flag,
                registry: &self.registry,
            },
        );
    }

    /// Start watching a directory recursively.
    ///
    /// # Errors
    /// Returns an error if the path cannot be watched.
    pub fn watch<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        let path_buf = path.as_ref().to_path_buf();
        let is_dir = path_buf.is_dir();

        loop {
            // Release the lock before `poll_watch_targets`: it can walk the tree and
            // run `git ls-files`, and this mutex is shared by every repo.
            let kind = self.backend.lock_or_recover().kind;

            let poll_targets = (kind == BackendKind::Poll && is_dir)
                .then(|| poll_watch_targets(&path_buf, &self.registry));

            let mut backend_guard = self.backend.lock_or_recover();
            // The probe may have swapped native -> poll meanwhile (at most once); retry.
            if backend_guard.kind != kind {
                drop(backend_guard);
                continue;
            }
            return backend_guard.acquire(&path_buf, WatchMode::Recursive, poll_targets);
        }
    }

    /// Watch a directory non-recursively, e.g. a common git dir without `objects/**`.
    /// Watching the directory (not files) survives git's lock-then-rename.
    ///
    /// # Errors
    /// Returns an error if the path cannot be watched.
    pub fn watch_shallow<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        let mut backend_guard = self.backend.lock_or_recover();
        backend_guard.acquire(path.as_ref(), WatchMode::Shallow, None)
    }

    /// Whether an already-armed watch delivers events for `path`.
    /// Lets callers skip redundant watches: on macOS adding a path rebuilds the
    /// `FSEventStream`, which can drop its first event.
    #[must_use]
    pub fn covers<P: AsRef<Path>>(&self, path: P) -> bool {
        self.backend.lock_or_recover().covers(path.as_ref())
    }

    /// Release one recursive watch of `path`; watches others still need stay armed.
    ///
    /// # Errors
    /// Returns an error if `path` is not watched recursively.
    pub fn unwatch<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        self.backend
            .lock_or_recover()
            .release(path.as_ref(), WatchMode::Recursive)
    }

    /// Release one shallow watch of `path`.
    ///
    /// # Errors
    /// Returns an error if `path` is not watched shallowly.
    pub fn unwatch_shallow<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        self.backend
            .lock_or_recover()
            .release(path.as_ref(), WatchMode::Shallow)
    }

    /// Process a notify event and trigger callback if relevant.
    fn process_event(
        event: &Event,
        callback_arc: &Arc<PendingCallback>,
        registry: &Arc<WatchRegistry>,
        followup_delay: Duration,
        schedule_delayed: &DelayedEventScheduler,
    ) {
        if event.need_rescan() {
            // Backend dropped events (queue overflow / MustScanSubDirs): rescan
            // affected roots through the normal debounced path.
            Self::handle_rescan(event, callback_arc, registry);
            return;
        }

        let worktree_enabled = registry.worktree_enabled();
        let worktree_ctx = WorktreeEventContext {
            event,
            registry,
            worktree_enabled,
        };

        // `Access` (inotify only) is never a change; inotify arms OPEN, so our own
        // reads (watch-arming walks, reloads) would otherwise loop as fake changes.
        // Real writes arrive as separate `Modify`/`Create`/`Remove` events.
        // `forward_event` already drops them; this guards rescans and tests.
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }

        // An ignore-file edit must apply to the events queued behind it, not
        // only after the cache's revalidation interval.
        for path in &event.paths {
            if is_ignore_file(path) {
                ignore::ignore_file_changed(path, registry);
            }
            ignore::settings::git_config_changed(path, registry);
            registry.ignore().index_changed(path);
            submodule_links::parent_index_changed(path, registry);
        }

        for path in &event.paths {
            // Submodule/linked-worktree metadata lives in an external gitdir that
            // `should_trigger_update` cannot attribute; use the registration map.
            let external = registry.attribute_external_gitdir(path);
            // Linked-worktree roots reading the shared metadata at `path`.
            let dependents = registry.attribute_common_gitdir(path);

            // Both additive, not fallbacks: the in-tree common dir path classifies
            // (and breaks) below, so a fallback arm would be unreachable.
            Self::emit_submodule_parent_fanout(
                path,
                external.as_deref(),
                &dependents,
                registry,
                callback_arc,
            );
            for repo in dependents {
                callback_arc(PendingEvent::git(repo, path.clone()));
            }

            if let Some(pending) = should_trigger_update(path, registry) {
                // An external gitdir itself named `.git` classifies as the
                // directory around it, which is a repository of its own to git
                // but only wants the event while it is watched.
                if matches!(pending.event, super::FileEvent::Git { .. })
                    && let Some(owner) = external.filter(|owner| *owner != pending.repo)
                {
                    callback_arc(PendingEvent::git(owner, path.clone()));
                    if !registry.root_is_registered(&pending.repo) {
                        break;
                    }
                }
                if Self::is_unregistered_common_gitdir_wake(&pending.repo, path, registry) {
                    // Drop the delivery but keep the once-per-event break.
                    break;
                }
                Self::emit_classified_event(&worktree_ctx, path, pending, callback_arc);
                // Once per event: no backend's multi-path event carries unique paths.
                break;
            }

            if let Some(repo) = external {
                callback_arc(PendingEvent::git(repo, path.clone()));
                break;
            }

            // Last tier after the watched-root prefix and the ancestor `.git` walk: with no
            // repo evidence the parent directory is used (`ParentGuess`); only
            // `RepoEvidence::AnyAttribution` accepts it.
            if let Some(repo) = worktree_git_repo(
                event,
                worktree_enabled,
                RepoEvidence::AnyAttribution,
                &EventPathVerdict::new(path, registry, callback_arc),
            ) {
                Self::emit_attributed_worktree_event(
                    AttributedWorktreeEvent {
                        event,
                        path,
                        repo,
                        registry,
                    },
                    callback_arc,
                    followup_delay,
                    schedule_delayed,
                );
                break;
            }
        }
    }

    /// Deliver an event attributed by the watched-root/ancestor-walk arm.
    fn emit_attributed_worktree_event(
        attributed: AttributedWorktreeEvent<'_>,
        callback_arc: &Arc<PendingCallback>,
        followup_delay: Duration,
        schedule_delayed: &DelayedEventScheduler,
    ) {
        let AttributedWorktreeEvent {
            event,
            path,
            repo,
            registry,
        } = attributed;

        if Self::is_unregistered_common_gitdir_wake(&repo, path, registry) {
            return;
        }

        // A new directory's watch may arm after files land in it, dropping those
        // creates; schedule one coalesced follow-up refresh to catch them.
        let is_new_directory = is_directory_create(event.kind, path);
        // The repository and every watched superproject holding it as a
        // submodule: the edit changes how each reports its gitlink.
        let owners = submodule_links::owners_to_refresh(
            &repo,
            registry,
            callback_arc,
            ChildChange::WorkingTree,
        );
        for root in owners.into_iter().chain(std::iter::once(repo)) {
            if is_new_directory {
                Self::schedule_directory_followup(
                    schedule_delayed,
                    root.clone(),
                    path.to_path_buf(),
                    followup_delay,
                );
            }
            callback_arc(PendingEvent::git(root, path.to_path_buf()));
        }
    }

    /// Whether this emission is a cross-repo wake from a common-gitdir watch on an
    /// unregistered main checkout, which must be dropped.
    fn is_unregistered_common_gitdir_wake(
        repo: &Path,
        path: &Path,
        registry: &WatchRegistry,
    ) -> bool {
        // Cheap check first.
        !registry.root_is_registered(repo) && registry.is_under_registered_common_gitdir(path)
    }

    /// Emit one Git event per registered superproject whose gitlink may change via
    /// submodule metadata at `path`; no other arm reaches these. The path names
    /// the superproject of a git directory under `.git/modules`. The relation of
    /// the roots names those of every other repository whose status `path`
    /// changes: one with its own `.git`, one whose git directory is elsewhere
    /// (`external`, and `dependents` for a shared one), and the superprojects
    /// just named.
    fn emit_submodule_parent_fanout(
        path: &Path,
        external: Option<&Path>,
        dependents: &[PathBuf],
        registry: &Arc<WatchRegistry>,
        callback_arc: &Arc<PendingCallback>,
    ) {
        let parents = registry.attribute_submodule_parents(path);
        let changed = own_git_dir_root(path)
            .into_iter()
            .chain(external)
            .chain(dependents.iter().chain(&parents).map(PathBuf::as_path));
        let mut owners: Vec<(PathBuf, &Path)> = Vec::new();
        for repo in changed {
            for owner in submodule_links::owners_of_moved_repo(repo, registry, callback_arc) {
                if !parents.contains(&owner) && !owners.iter().any(|(known, _)| *known == owner) {
                    owners.push((owner, repo));
                }
            }
        }

        // `path` may be an ordinary file to the owner, which would then scan
        // that file alone; a `.git` entry gets a full scan.
        for (owner, repo) in owners {
            callback_arc(PendingEvent::git(owner, repo.join(".git")));
        }
        if parents.is_empty() {
            return;
        }
        // Callbacks must not run under the registry lock.
        for parent in registry.filter_registered_roots(parents) {
            callback_arc(PendingEvent::git(parent, path.to_path_buf()));
        }
    }

    /// Deliver the classified event, plus a Git refresh for `Language`/`Config`/`Theme`
    /// when the path is in a genuine repo (e.g. `Cargo.toml` also changes status).
    fn emit_classified_event(
        worktree_ctx: &WorktreeEventContext<'_>,
        path: &Path,
        pending: PendingEvent,
        callback_arc: &Arc<PendingCallback>,
    ) {
        let is_language = matches!(pending.event, super::FileEvent::Language { .. });
        if !is_language
            && !matches!(
                pending.event,
                super::FileEvent::Config { .. } | super::FileEvent::Theme { .. }
            )
        {
            callback_arc(pending);
            return;
        }

        // One attribution and ignore verdict serves both decisions below.
        let verdict = EventPathVerdict::new(path, worktree_ctx.registry, callback_arc);
        if let Some(repo) = worktree_git_repo(
            worktree_ctx.event,
            worktree_ctx.worktree_enabled,
            RepoEvidence::GenuineRepoOnly,
            &verdict,
        ) {
            submodule_links::refresh_with_owners(
                &repo,
                worktree_ctx.registry,
                callback_arc,
                |root| PendingEvent::git(root, path.to_path_buf()),
            );
        }

        if is_language && verdict.language_marker_is_ignored() {
            return;
        }
        if !is_language
            && let Some(language) = language_event_below_reload_path(path, worktree_ctx.registry)
            && !verdict.language_marker_is_ignored()
        {
            let repo = pending.repo.clone();
            callback_arc(PendingEvent {
                event: language,
                repo,
            });
        }

        callback_arc(pending);
    }

    /// Emit one whole-repo Git event per watched root affected by an overflow,
    /// and a config event if a config edit may be among the dropped events.
    fn handle_rescan(
        event: &Event,
        callback_arc: &Arc<PendingCallback>,
        registry: &Arc<WatchRegistry>,
    ) {
        if let Some(path) = registry.config_path_in_scopes(&event.paths) {
            callback_arc(PendingEvent::config(path));
        }
        let mut roots = Self::affected_rescan_roots(event, registry);
        // First, so a superproject whose answer was "no submodule" is
        // refreshed below when the new lookup lands, not left out.
        submodule_links::events_dropped(&roots, registry);
        // Changes dropped in a submodule were dropped for its superprojects too.
        for index in 0..roots.len() {
            let owners = roots.get(index).map_or_default(|root| {
                submodule_links::owners_to_refresh(
                    root,
                    registry,
                    callback_arc,
                    ChildChange::GitDir,
                )
            });
            for owner in owners {
                if !roots.contains(&owner) {
                    roots.push(owner);
                }
            }
        }
        for root in roots {
            callback_arc(PendingEvent::git_whole_repo(root));
        }
    }

    /// Watched roots a rescan event affects: the one holding each directory it
    /// names and every one below it, since the OS may name a directory above
    /// all of them, up to `/`, and those whose git directory is elsewhere and
    /// lies there. A pathless event (inotify `IN_Q_OVERFLOW`) affects all roots.
    fn affected_rescan_roots(event: &Event, registry: &WatchRegistry) -> Vec<PathBuf> {
        if event.paths.is_empty() {
            return registry.root_snapshot();
        }

        let mut roots: Vec<PathBuf> = event
            .paths
            .iter()
            .filter_map(|path| attribute_repo(path, registry))
            .collect();
        roots.extend(registry.roots_below(&event.paths));
        roots.extend(registry.roots_with_gitdir_in(&event.paths));
        roots.sort();
        roots.dedup();
        roots
    }

    /// Schedule one coalesced follow-up Git refresh for `repo`, due after `delay`.
    /// Debouncer-owned so bursts collapse and nothing outlives `stop`.
    fn schedule_directory_followup(
        schedule_delayed: &DelayedEventScheduler,
        repo: PathBuf,
        dir_path: PathBuf,
        delay: Duration,
    ) {
        // `Instant + Duration` panics on overflow.
        let due = Instant::now()
            .checked_add(delay)
            .unwrap_or_else(Instant::now);
        schedule_delayed(PendingEvent::git(repo, dir_path), due);
    }

    /// Stop the file watcher and clean up.
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);

        // Scoped: the probe may block on this mutex mid-swap, so release before joining.
        self.backend.lock_or_recover().watcher = None;

        if let Some(tx) = self.event_tx.take() {
            tx.send(Event::new(EventKind::Other));
        }

        // Probes check `stop_flag` each iteration, so these return promptly.
        if let Some(handle) = self.probe_handle.take()
            && let Err(e) = handle.join()
        {
            crate::debug::write_debug_log(
                "watcher",
                &format!("probe worker thread panicked: {e:?}"),
            );
        }
        if let Some(probes) = &self.repo_probes {
            probes.join_all();
        }
        if let Some(handle) = self.handle.take()
            && let Err(e) = handle.join()
        {
            crate::debug::write_debug_log(
                "watcher",
                &format!("filesystem watcher worker thread panicked: {e:?}"),
            );
        }
    }
}

impl Drop for FileSystemWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
