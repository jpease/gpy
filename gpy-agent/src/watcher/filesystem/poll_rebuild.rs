//! Rebuilding a root's poll expansion when its ignore rules change.
//!
//! The poll backend arms each directory of a working tree on its own and
//! leaves out the ignored ones. Created and removed directories are tracked as
//! they happen ([`track_poll_expansion`](super::backend::track_poll_expansion));
//! a rule change moves directories in or out of the ignored set without either,
//! so the tree is walked again.

use super::attribution::is_ignore_file;
use super::backend::{PollRebuild, WatcherBackend, poll_targets_from};
use super::ignore::Lookup;
use super::ignore::force_added::force_added_set;
use super::ignore::settings::SettingsListener;
use super::submodule_links::refresh_with_owners;
use crate::sync_ext::MutexExt;
use crate::watcher::{PendingCallback, PendingEvent, WatchRegistry};
use notify::Event;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

/// Walks of one root before a walk that raced directory changes is applied
/// anyway, as additions only.
const WALK_ATTEMPTS: u32 = 3;

/// Rebuilds poll expansions off the event thread, one walk per root at a time.
pub(super) struct PollRebuilder {
    backend: Arc<Mutex<WatcherBackend>>,
    /// [`WatcherBackend::poll_active`], read without the backend mutex.
    poll_active: Arc<AtomicBool>,
    registry: Arc<WatchRegistry>,
    /// Where the watcher delivers its events.
    callback: Arc<PendingCallback>,
    /// Roots with a rebuild running; `true` once another was requested
    /// meanwhile, so a burst of rule changes costs two walks, not one each.
    running: Mutex<HashMap<PathBuf, bool>>,
}

impl PollRebuilder {
    /// A rebuilder for the watcher that owns `backend` and delivers to `callback`.
    pub(super) fn new(
        backend: Arc<Mutex<WatcherBackend>>,
        poll_active: Arc<AtomicBool>,
        registry: Arc<WatchRegistry>,
        callback: Arc<PendingCallback>,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend,
            poll_active,
            registry,
            callback,
            running: Mutex::new(HashMap::new()),
        })
    }

    /// Request a rebuild of every polled root an ignore file among the paths
    /// of `event` can affect: the roots containing the file and, for an
    /// `info/exclude`, the roots whose repository reads it (a linked worktree
    /// reads the one in its common directory).
    pub(super) fn ignore_files_changed(self: &Arc<Self>, event: &Event) {
        for file in event.paths.iter().filter(|path| is_ignore_file(path)) {
            let is_exclude = file.file_name() != Some(OsStr::new(".gitignore"));
            let roots = self.backend.lock_or_recover().recursive_roots();
            for root in roots {
                if file.starts_with(&root)
                    || (is_exclude && self.registry.ignore().info_exclude(&root) == *file)
                {
                    self.request(&root);
                }
            }
        }
    }

    /// List the force-added files of every polled root whose index is among
    /// the paths of `event`, in the background. An ignored directory is
    /// armed for the force-added files in it, and nothing else looks at the
    /// set until an event for an ignored file does, which an unarmed
    /// directory never sends. A set that changed comes back through
    /// [`SettingsListener::force_added_changed`].
    pub(super) fn index_changed(&self, event: &Event) {
        let is_index = |path: &&PathBuf| path.file_name() == Some(OsStr::new("index"));
        for file in event.paths.iter().filter(is_index) {
            let roots = self.backend.lock_or_recover().recursive_roots();
            for root in roots {
                if self.registry.ignore().index(&root) == *file {
                    drop(force_added_set(&root, &self.registry, Lookup::NoWait));
                }
            }
        }
    }

    /// Request a rebuild of every polled root that `event` reports dropped
    /// events for, all of them if it names no path: an ignore-file edit or a
    /// directory creation may be among the events lost.
    pub(super) fn events_dropped(self: &Arc<Self>, event: &Event) {
        let roots = self.backend.lock_or_recover().recursive_roots();
        for root in roots {
            let affected = event.paths.is_empty()
                || event
                    .paths
                    .iter()
                    .any(|path| path.starts_with(&root) || root.starts_with(path));
            if affected {
                self.request(&root);
            }
        }
    }

    /// Rebuild the poll expansion of `root` on a background thread. A request
    /// made while one runs makes it run once more when it ends. Does nothing
    /// on the native backend.
    pub(super) fn request(self: &Arc<Self>, root: &Path) {
        if !self.poll_active.load(Ordering::Acquire) {
            return;
        }
        {
            let mut running = self.running.lock_or_recover();
            if let Some(again) = running.get_mut(root) {
                *again = true;
                return;
            }
            running.insert(root.to_path_buf(), false);
        }
        let rebuilder = Arc::clone(self);
        let root_owned = root.to_path_buf();
        thread::spawn(move || rebuilder.run(&root_owned));
    }

    /// Rebuild `root` until no request arrived during the last rebuild.
    fn run(&self, root: &Path) {
        loop {
            self.rebuild(root);
            let mut running = self.running.lock_or_recover();
            match running.get_mut(root) {
                Some(again) if *again => *again = false,
                _ => {
                    running.remove(root);
                    return;
                }
            }
        }
    }

    /// Walk `root` with no lock held, then swap the result in under the
    /// backend lock. The result is discarded if `root` was released or the
    /// watcher stopped or left polling meanwhile.
    ///
    /// A directory that joins the expansion is polled from its current state
    /// and reports nothing that changed in it before, so the repository is
    /// refreshed as a whole, and with it the superprojects holding it.
    fn rebuild(&self, root: &Path) {
        for attempt in 1..=WALK_ATTEMPTS {
            let Some(epoch) = self.backend.lock_or_recover().poll_expansion_epoch(root) else {
                return;
            };
            // `Lookup::Wait` inside: every ignore file's fingerprint is
            // checked, so this does not depend on the event thread having
            // dropped the edited file from the cache first.
            let wanted = poll_targets_from(root, root, &self.registry);
            let outcome = self.backend.lock_or_recover().rebuild_poll_expansion(
                root,
                wanted,
                epoch,
                attempt == WALK_ATTEMPTS,
            );
            match outcome {
                PollRebuild::Raced => {}
                PollRebuild::Gone | PollRebuild::Applied { added: false } => return,
                PollRebuild::Applied { added: true } => {
                    // Only a watched repository has a status to refresh.
                    if self.registry.root_is_registered(root) {
                        refresh_with_owners(
                            root,
                            &self.registry,
                            &self.callback,
                            PendingEvent::git_whole_repo,
                        );
                    }
                    return;
                }
            }
        }
    }
}

impl SettingsListener for PollRebuilder {
    /// A changed excludes file or case setting changes which directories of
    /// `repo_root` are ignored.
    fn settings_changed(self: Arc<Self>, repo_root: &Path) {
        self.request(repo_root);
    }

    /// A file force-added or no longer tracked changes which ignored
    /// directories of `repo_root` hold one.
    fn force_added_changed(self: Arc<Self>, repo_root: &Path) {
        self.request(repo_root);
    }
}
