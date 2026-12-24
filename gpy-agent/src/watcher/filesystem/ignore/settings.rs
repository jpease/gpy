//! The git settings that change how ignore rules are read: which global
//! excludes file applies (`core.excludesFile`) and whether patterns fold case
//! (`core.ignorecase`). Both can change while the agent runs.

use super::super::WatchRegistry;
use super::Lookup;
use crate::cache::bounded::IGNORE_CACHE_CAPACITY;
use crate::sync_ext::MutexExt;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// How long resolved settings are served before git is asked again. No watch
/// sees an edit of `~/.gitconfig` or of a file it includes; this bounds how
/// long such an edit goes unnoticed.
const SETTINGS_MAX_AGE: Duration = Duration::from_mins(1);

/// How one repository's ignore rules are read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RepoIgnoreSettings {
    /// `core.excludesFile`, or git's default global ignore file.
    pub(crate) excludes_file: Option<PathBuf>,
    /// `core.ignorecase`: patterns match whatever the case of a name.
    pub(crate) ignore_case: bool,
}

/// Reads a repo's [`RepoIgnoreSettings`] from git; `None` when git fails or
/// times out, which keeps the settings already cached.
pub(crate) type IgnoreSettingsSource =
    Arc<dyn Fn(&Path) -> Option<RepoIgnoreSettings> + Send + Sync>;

/// Told when a repository's resolved settings differ from the ones served
/// before, on the thread that resolved them and with no lock held.
pub(in crate::watcher::filesystem) trait SettingsListener:
    Send + Sync
{
    /// The settings of `repo_root` changed.
    fn settings_changed(self: Arc<Self>, repo_root: &Path);
}

/// The listeners of one registry; a watcher's entry dies with the watcher.
pub(super) type SettingsListeners = Mutex<Vec<Weak<dyn SettingsListener>>>;

/// Tell `listener` about every later settings change seen through `registry`,
/// for as long as something else keeps it alive.
pub(in crate::watcher::filesystem) fn subscribe(
    registry: &WatchRegistry,
    listener: Weak<dyn SettingsListener>,
) {
    let mut listeners = registry.ignore().settings_listeners.lock_or_recover();
    listeners.retain(|known| known.strong_count() > 0);
    listeners.push(listener);
}

/// One repository's settings and the state of their resolution.
pub(super) struct CachedIgnoreSettings {
    /// `None` until a resolution has landed; rules are then read as git reads
    /// them by default, case-sensitively and without a global file.
    settings: Option<Arc<RepoIgnoreSettings>>,
    /// A resolution is running; prevents one `git config` per event.
    resolving: bool,
    /// The repository's git config changed after the last resolution started.
    stale: bool,
    /// When the last resolution ended; `None` before the first.
    resolved_at: Option<Instant>,
}

impl CachedIgnoreSettings {
    /// An entry nothing has been resolved for.
    const fn unresolved() -> Self {
        Self {
            settings: None,
            resolving: false,
            stale: false,
            resolved_at: None,
        }
    }

    /// Whether git should be asked again.
    fn needs_resolution(&self, now: Instant) -> bool {
        !self.resolving
            && (self.stale
                || self.resolved_at.is_none_or(|resolved_at| {
                    now.saturating_duration_since(resolved_at) >= SETTINGS_MAX_AGE
                }))
    }

    /// Mark a resolution as running; it will see every change made so far.
    const fn begin(&mut self) {
        self.resolving = true;
        self.stale = false;
    }
}

/// Per-repo ignore settings, keyed by repo root; one small entry each.
pub(super) type IgnoreSettingsCache = Mutex<HashMap<PathBuf, CachedIgnoreSettings>>;

/// The ignore settings of `repo_root`; `None` until the first resolution lands.
///
/// Cached settings are served as they are. Once they are older than
/// [`SETTINGS_MAX_AGE`], or the repository's git config was seen to change,
/// one background resolution starts and the old ones are served meanwhile.
/// Only a [`Lookup::Wait`] caller with nothing cached runs git inline.
pub(super) fn ignore_settings(
    repo_root: &Path,
    registry: &Arc<WatchRegistry>,
    lookup: Lookup,
) -> Option<Arc<RepoIgnoreSettings>> {
    let now = Instant::now();
    let (settings, inline) = {
        let mut cache = registry.ignore().settings.lock_or_recover();
        if !cache.contains_key(repo_root) {
            if cache.len() >= IGNORE_CACHE_CAPACITY {
                cache.clear();
            }
            cache.insert(repo_root.to_path_buf(), CachedIgnoreSettings::unresolved());
        }
        let cached = cache.get_mut(repo_root)?;
        let settings = cached.settings.clone();
        if !cached.needs_resolution(now) {
            return settings;
        }
        cached.begin();
        let inline = settings.is_none() && lookup == Lookup::Wait;
        drop(cache);
        (settings, inline)
    };
    if inline {
        return resolve_ignore_settings(repo_root, registry);
    }
    spawn_resolution(repo_root, registry);
    settings
}

/// React to the watcher's own event on `path` when it is a git directory's
/// `config` file: ask git for the settings of every watched repository that
/// reads it, in the background. A linked worktree reads the config of its
/// common directory, a submodule that of its own git directory.
pub(in crate::watcher::filesystem) fn git_config_changed(
    path: &Path,
    registry: &Arc<WatchRegistry>,
) {
    if path.file_name() != Some(OsStr::new("config")) {
        return;
    }
    for repo_root in registry.attribute_common_gitdir(path) {
        settings_changed_on_disk(&repo_root, registry);
    }
    if let Some(repo_root) = registry.attribute_external_gitdir(path) {
        settings_changed_on_disk(&repo_root, registry);
    }
    if let Some(git_dir) = path.parent()
        && git_dir.file_name() == Some(OsStr::new(".git"))
        && let Some(repo_root) = git_dir.parent()
    {
        settings_changed_on_disk(repo_root, registry);
    }
}

/// Resolve the settings of `repo_root` again, unless nothing has asked for
/// them yet. A resolution already running is told to run once more, since git
/// may have read the config before this change.
fn settings_changed_on_disk(repo_root: &Path, registry: &Arc<WatchRegistry>) {
    let start = {
        let mut cache = registry.ignore().settings.lock_or_recover();
        let Some(cached) = cache.get_mut(repo_root) else {
            return;
        };
        cached.stale = true;
        let start = !cached.resolving;
        if start {
            cached.begin();
        }
        drop(cache);
        start
    };
    if start {
        spawn_resolution(repo_root, registry);
    }
}

/// Run [`resolve_ignore_settings`] on a thread of its own.
fn spawn_resolution(repo_root: &Path, registry: &Arc<WatchRegistry>) {
    let repo_root_owned = repo_root.to_path_buf();
    // Owned handle: the thread outlives this call.
    let registry_for_resolution = Arc::clone(registry);
    thread::spawn(move || {
        drop(resolve_ignore_settings(
            &repo_root_owned,
            &registry_for_resolution,
        ));
    });
}

/// Ask git for the settings of `repo_root` with no lock held and store the
/// answer, again for as long as the config changes meanwhile. The caller has
/// marked the entry as resolving. A failed read keeps the previous settings.
///
/// Changed settings change what git ignores, so they also count as a rule
/// change: the force-added sets are listed again and the listeners are told.
fn resolve_ignore_settings(
    repo_root: &Path,
    registry: &Arc<WatchRegistry>,
) -> Option<Arc<RepoIgnoreSettings>> {
    let ignore = registry.ignore();
    loop {
        let resolved = (ignore.settings_source)(repo_root);
        let (settings, changed, again) = {
            let mut cache = ignore.settings.lock_or_recover();
            let cached = cache
                .entry(repo_root.to_path_buf())
                .or_insert_with(CachedIgnoreSettings::unresolved);
            let mut changed = false;
            if let Some(fresh) = resolved {
                // Until now the defaults were in effect.
                changed = cached.settings.as_deref().map_or_else(
                    || fresh != RepoIgnoreSettings::default(),
                    |old| *old != fresh,
                );
                if changed || cached.settings.is_none() {
                    cached.settings = Some(Arc::new(fresh));
                }
            }
            cached.resolved_at = Some(Instant::now());
            let again = cached.stale;
            cached.stale = false;
            cached.resolving = again;
            let settings = cached.settings.clone();
            drop(cache);
            (settings, changed, again)
        };
        if changed {
            ignore.rules_changed();
            // Upgraded under the lock, called outside it.
            let listeners: Vec<Arc<dyn SettingsListener>> = ignore
                .settings_listeners
                .lock_or_recover()
                .iter()
                .filter_map(Weak::upgrade)
                .collect();
            for listener in listeners {
                listener.settings_changed(repo_root);
            }
        }
        if !again {
            return settings;
        }
    }
}
