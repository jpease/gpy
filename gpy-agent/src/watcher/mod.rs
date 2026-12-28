//! File system watching for live prompt updates.
//!
//! Pipeline: `filesystem::FileSystemWatcher` (raw notify events) →
//! `debouncer::DebounceEngine` (coalescing) → `WatchCoordinator`.
//!
//! A flush thread sleeps until the earliest pending deadline (or, with nothing
//! pending, until the next event), drains expired events under the debouncer
//! lock, and queues them for a fixed pool of dispatch threads, so a slow
//! callback never stalls ingestion or the flush loop. The pool bounds how many
//! callbacks (and so git scans) run at once; once every worker is busy, further
//! events wait in the queue. The timer thread is needed because expiry must
//! happen even when events stop.
//!
//! Entries flush once quiet for the debounce window (default
//! [`crate::env_config::DEFAULT_DEBOUNCE_MS`], `GPY_DEBOUNCE_MS`) or once older than the max-delay
//! cap ([`debouncer::DebounceEngine::default_max_delay`]), so sustained
//! churn cannot starve flushes.

mod coordinator;
pub mod debouncer;
pub(crate) mod dir_identity;
pub mod filesystem;
pub(crate) mod hot_reload;
pub mod multi_repo;
mod registry;
#[cfg(all(test, unix))]
mod reload_path_tests;
mod watch_set;

pub use coordinator::{DelayedEventScheduler, EventCallback, PendingCallback, WatchCoordinator};
pub use registry::WatchRegistry;
pub(crate) use registry::{ReloadKind, RepoFilter};

use crate::env_config::{DEBOUNCE_MS, DEFAULT_DEBOUNCE_MS};
use registry::is_git_significant_relative;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
/// Which paths one Git event covers. Coalesced bursts accumulate paths up to
/// [`GitPaths::MAX_PATHS`], then degrade to [`GitPaths::WholeRepo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitPaths {
    /// Changed paths, deduplicated, in observed order; never empty.
    Paths(Vec<PathBuf>),
    /// Whole repository changed (overflow, rescan, or too many paths).
    WholeRepo,
}

impl GitPaths {
    /// Most paths one event may accumulate before degrading to `WholeRepo`.
    pub const MAX_PATHS: usize = 32;

    /// The single path a raw filesystem event carries.
    #[must_use]
    pub fn single(path: PathBuf) -> Self {
        Self::Paths(vec![path])
    }

    /// The accumulated paths, or `None` for a whole-repository event.
    #[must_use]
    pub fn as_slice(&self) -> Option<&[PathBuf]> {
        match self {
            Self::Paths(paths) => Some(paths),
            Self::WholeRepo => None,
        }
    }

    /// Fold `other` into `self`, deduplicating and degrading to `WholeRepo`
    /// past [`GitPaths::MAX_PATHS`]. A `Vec` keeps order deterministic.
    pub fn merge(&mut self, other: &Self) {
        let (Self::Paths(existing), Self::Paths(incoming)) = (&mut *self, other) else {
            *self = Self::WholeRepo;
            return;
        };
        for path in incoming {
            if existing.contains(path) {
                continue;
            }
            if existing.len() >= Self::MAX_PATHS {
                *self = Self::WholeRepo;
                return;
            }
            existing.push(path.clone());
        }
    }
}

/// File system events that should trigger prompt updates
#[derive(Debug, Clone)]
pub enum FileEvent {
    /// Git repository changed
    Git {
        /// Paths that triggered the update.
        paths: GitPaths,
    },
    /// Language files changed (package.json, Cargo.toml, etc.)
    Language {
        /// Path that triggered the update.
        path: PathBuf,
    },
    /// Configuration changed
    Config {
        /// Path that triggered the update.
        path: PathBuf,
    },
    /// Theme file changed
    Theme {
        /// Path that triggered the update.
        path: PathBuf,
    },
}

/// Pending event emitted by the filesystem filter before debouncing.
#[derive(Debug, Clone)]
pub struct PendingEvent {
    /// Original filesystem event.
    pub event: FileEvent,
    /// Canonical repository root associated with the event.
    pub repo: PathBuf,
}

impl PendingEvent {
    /// A `Git` pending event covering the single changed `path`.
    #[must_use]
    pub fn git(repo: PathBuf, path: PathBuf) -> Self {
        Self {
            event: FileEvent::Git {
                paths: GitPaths::single(path),
            },
            repo,
        }
    }

    /// A `Config` pending event for `path`.
    #[must_use]
    pub fn config(path: PathBuf) -> Self {
        let repo = path.parent().unwrap_or(&path).to_path_buf();
        Self {
            event: FileEvent::Config { path },
            repo,
        }
    }

    /// A `Git` pending event covering the whole repository (rescan).
    #[must_use]
    pub const fn git_whole_repo(repo: PathBuf) -> Self {
        Self {
            event: FileEvent::Git {
                paths: GitPaths::WholeRepo,
            },
            repo,
        }
    }
}

/// Debounced event delivered to the agent.
#[derive(Debug, Clone)]
pub struct DebouncedEvent {
    /// Original filesystem event.
    pub event: FileEvent,
    /// Canonical repository root associated with the event.
    pub repo: PathBuf,
}

/// Determine if a file path should trigger prompt updates.
#[must_use]
pub fn should_trigger_update(path: &Path, registry: &WatchRegistry) -> Option<PendingEvent> {
    filter_ignored(path)?;
    let event = classify_event(path, registry)?;
    let repo =
        crate::git::find_worktree_root(path).or_else(|| path.parent().map(Path::to_path_buf))?;

    Some(PendingEvent { event, repo })
}

/// Index of the first component of `path` that is `head` and is immediately
/// followed by `tail`. Component-based so it works with Windows separators;
/// walks the components in place, since this runs for every file event.
fn component_run_position(path: &Path, head: &str, tail: &[&str]) -> Option<usize> {
    let mut components = path.components();
    let mut index = 0_usize;
    while let Some(component) = components.next() {
        if component.as_os_str() == OsStr::new(head) {
            let mut following = components.clone();
            if tail.iter().all(|expected| {
                following
                    .next()
                    .is_some_and(|next| next.as_os_str() == OsStr::new(*expected))
            }) {
                return Some(index);
            }
        }
        index = index.saturating_add(1);
    }
    None
}

/// Whether `path` has a `.git` component immediately followed by
/// `subdir_components`.
fn path_contains_git_subdir(path: &Path, subdir_components: &[&str]) -> bool {
    component_run_position(path, ".git", subdir_components).is_some()
}

/// `.git` subdirectories whose events never change repository state. `.git/info/`
/// stays unfiltered: `info/exclude` is git-significant.
const GIT_NOISE_SUBDIRS: &[&[&str]] = &[&["objects"], &["logs"], &["hooks"], &["refs", "tags"]];

/// Whether `path` lies in a [`GIT_NOISE_SUBDIRS`] subtree of a `.git` directory.
fn is_git_noise_path(path: &Path) -> bool {
    GIT_NOISE_SUBDIRS
        .iter()
        .any(|subdir| path_contains_git_subdir(path, subdir))
}

/// Whether the directory `path` is the top of a [`GIT_NOISE_SUBDIRS`] subtree
/// of a submodule's git directory below `.git/modules`. A git directory
/// holds a `HEAD`, which tells its `logs` from a submodule named `logs`.
fn is_submodule_git_noise_dir(path: &Path) -> bool {
    path_contains_git_subdir(path, &["modules"])
        && GIT_NOISE_SUBDIRS.iter().any(|subdir| {
            subdir
                .iter()
                .rev()
                .try_fold(path, |dir, expected| {
                    (dir.file_name() == Some(OsStr::new(*expected)))
                        .then(|| dir.parent())
                        .flatten()
                })
                .is_some_and(|git_dir| git_dir.join("HEAD").is_file())
        })
}

/// Whether `relative` (a path inside a git directory) lies in a
/// [`GIT_NOISE_SUBDIRS`] subtree.
fn is_git_noise_relative(relative: &Path) -> bool {
    GIT_NOISE_SUBDIRS.iter().any(|subdir| {
        let mut components = relative.components();
        subdir.iter().all(|expected| {
            components
                .next()
                .is_some_and(|component| component.as_os_str() == OsStr::new(*expected))
        })
    })
}

fn filter_ignored(path: &Path) -> Option<()> {
    // Match file names, not path substrings (`foo.socket.rs` must pass). The
    // agent's warning log is `agent.log`; its own writes are never a change.
    if path.file_name() == Some(OsStr::new("agent.log")) {
        return None;
    }
    if path.extension() == Some(OsStr::new("sock")) {
        return None;
    }
    if is_git_noise_path(path) {
        return None;
    }

    Some(())
}

/// Whether `path` has a `.git` component anywhere.
fn path_has_git_component(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == OsStr::new(".git"))
}

/// Whether `path` has consecutive components `first` then `second`.
fn path_has_consecutive_components(path: &Path, first: &str, second: &str) -> bool {
    component_run_position(path, first, &[second]).is_some()
}

/// Whether `path` ends with components `first` then `second`.
fn path_ends_with_components(path: &Path, first: &str, second: &str) -> bool {
    let mut components = path.components().rev();
    let Some(last) = components.next() else {
        return false;
    };
    let Some(second_last) = components.next() else {
        return false;
    };
    last.as_os_str() == OsStr::new(second) && second_last.as_os_str() == OsStr::new(first)
}

/// The components after the last `.git` component, or `None` without one.
fn path_after_last_git_component(path: &Path) -> Option<&Path> {
    let mut components = path.components();
    let mut after_last = None;
    while let Some(component) = components.next() {
        if component.as_os_str() == OsStr::new(".git") {
            after_last = Some(components.as_path());
        }
    }
    after_last
}

/// Whether `path` is a `gpy/themes` directory or lies under one.
fn is_in_gpy_themes(path: &Path) -> bool {
    path_has_consecutive_components(path, "gpy", "themes")
        || path_ends_with_components(path, "gpy", "themes")
}

fn classify_event(path: &Path, registry: &WatchRegistry) -> Option<FileEvent> {
    if registry.is_registered_config_path(path) {
        return Some(FileEvent::Config {
            path: path.to_path_buf(),
        });
    }

    let file_name = path.file_name()?.to_str()?;

    let is_in_git_dir = path_has_git_component(path);

    // Theme saves often go via temp file + rename, so any change under
    // gpy/themes invalidates.
    if !is_in_git_dir && is_in_gpy_themes(path) {
        return Some(FileEvent::Theme {
            path: path.to_path_buf(),
        });
    }

    if !is_in_git_dir && let Some(kind) = registry.reload_kind(path) {
        let changed = path.to_path_buf();
        return Some(match kind {
            ReloadKind::Config => FileEvent::Config { path: changed },
            ReloadKind::Theme => FileEvent::Theme { path: changed },
        });
    }

    // In-tree `.git/…` metadata; external gitdirs go through
    // `attribute_external_gitdir`.
    if is_in_git_dir
        && let Some(relative) = path_after_last_git_component(path)
        && is_git_significant_relative(relative)
    {
        return Some(FileEvent::Git {
            paths: GitPaths::single(path.to_path_buf()),
        });
    }

    let event = if is_language_cache_trigger(path, file_name) {
        FileEvent::Language {
            path: path.to_path_buf(),
        }
    } else if file_name.ends_with("gpy.toml") || file_name.eq_ignore_ascii_case("config.toml") {
        FileEvent::Config {
            path: path.to_path_buf(),
        }
    } else {
        return None;
    };

    Some(event)
}

/// The language change a language marker is as well as the config or theme
/// change its registered directory makes of it: a shell may be working there.
fn language_event_below_reload_path(path: &Path, registry: &WatchRegistry) -> Option<FileEvent> {
    let file_name = path.file_name()?.to_str()?;
    let is_marker = registry.reload_kind(path).is_some()
        && !registry.is_registered_config_path(path)
        && !is_in_gpy_themes(path)
        && is_language_cache_trigger(path, file_name);
    is_marker.then(|| FileEvent::Language {
        path: path.to_path_buf(),
    })
}

/// Lockfiles that invalidate the language cache but are neither
/// language-detection markers nor version files (`crate::language::version`).
const LANGUAGE_CACHE_LOCKFILES: &[&str] = &[
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "Cargo.lock",
    "poetry.lock",
    "Gemfile.lock",
    "mix.lock",
    "Package.resolved",
    "settings.gradle",
];

/// Whether a change to `path` (named `file_name`) should invalidate the
/// language cache: detection markers, [`LANGUAGE_CACHE_LOCKFILES`] and version
/// files, mise's included. Case-sensitive.
fn is_language_cache_trigger(path: &Path, file_name: &str) -> bool {
    crate::language::metadata::marker_file_names().contains(file_name)
        || LANGUAGE_CACHE_LOCKFILES.contains(&file_name)
        || crate::language::version::VERSION_PIN_FILES.contains(&file_name)
        || crate::language::version::is_tool_version_config_path(path)
}
/// Watcher tuning parsed at startup.
#[derive(Clone, Copy, Debug)]
pub struct WatcherConfig {
    debounce: u64,
}

impl WatcherConfig {
    /// Create a new watcher configuration with an explicit debounce in milliseconds.
    #[must_use]
    pub const fn new(debounce_ms: u64) -> Self {
        Self {
            debounce: debounce_ms,
        }
    }

    /// Load watcher configuration from environment variables.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(DEBOUNCE_MS.positive())
    }

    /// Debounce duration as a `Duration`.
    #[must_use]
    pub const fn debounce_duration(self) -> Duration {
        Duration::from_millis(self.debounce)
    }
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self::new(DEFAULT_DEBOUNCE_MS)
    }
}

#[cfg(test)]
mod tests;
