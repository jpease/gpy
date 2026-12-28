//! Ignore matching: built-in noise tokens, per-repo gitignore caches, and the
//! force-added file set ([`force_added`]).
//!
//! A path is judged like git does: each `.gitignore` is matched relative to
//! its own directory, the deepest one that decides wins, then the repository's
//! `info/exclude`, then the global excludes file (`core.excludesFile`).
//! Patterns fold case when the repository's `core.ignorecase` says so.

pub(super) mod force_added;
pub(super) mod settings;

use super::WatchRegistry;
use super::attribution::{RepoAttribution, attribute_repo_detailed};
use crate::cache::bounded::{IGNORE_CACHE_CAPACITY, evict_to_capacity};
use crate::git::native::NativeGitBackend;
use crate::sync_ext::MutexExt;
use crate::watcher::PendingCallback;
use ::ignore::Match;
use ::ignore::gitignore::{Gitignore, GitignoreBuilder};
use force_added::{ForceAddedCache, force_added_set, is_force_added};
use settings::{
    IgnoreSettingsCache, IgnoreSettingsSource, RepoIgnoreSettings, SettingsListeners,
    ignore_settings,
};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Directory names that are high-churn hints: a hint that defers to gitignore
/// inside a trusted repo root. Generic words (`tmp`, `env`) are excluded since
/// they collide with ordinary paths.
const NOISE_DIR_NAMES: &[&str] = &[
    "node_modules",
    "dist",
    "build",
    ".next",
    "target",
    "vendor",
    "__pycache__",
    "venv",
    ".venv",
];

/// OS metadata file names, suppressed unconditionally.
const NOISE_FILE_NAMES: &[&str] = &[".DS_Store", "Thumbs.db"];

/// How long the event thread trusts a cached ignore file or git-path lookup
/// before checking its fingerprint again. An event for an ignore file drops
/// its entry at once ([`IgnoreCaches::invalidate_ignore_file`]); this bounds
/// staleness for edits no watch sees, such as the global excludes file.
const EVENT_REVALIDATE: Duration = Duration::from_secs(2);

/// Compiled ignore files kept, present or absent; an absent entry is a few bytes.
const IGNORE_FILE_CACHE_CAPACITY: usize = 4096;

/// Match `path` against the built-in high-churn names (`node_modules`, `build`, ...)
/// as path components.
///
/// With a trusted `repo_root` only the in-repo portion is tested, so a repo under
/// `/work/build/` isn't suppressed; otherwise the whole path is tested.
pub(super) fn path_matches_ignored_patterns(
    path: &Path,
    repo_root: Option<&Path>,
) -> Option<IgnoreTokenHit> {
    let scoped_path = repo_root.map_or(path, |root| path.strip_prefix(root).unwrap_or(path));
    let mut directory_hit = false;

    for component in scoped_path.components() {
        let Some(name) = component.as_os_str().to_str() else {
            continue;
        };
        if NOISE_FILE_NAMES.contains(&name) {
            return Some(IgnoreTokenHit::Noise);
        }
        if NOISE_DIR_NAMES.contains(&name) {
            directory_hit = true;
        }
    }

    directory_hit.then_some(IgnoreTokenHit::Directory)
}

/// Which kind of built-in name `path_matches_ignored_patterns` hit.
pub(super) enum IgnoreTokenHit {
    /// Directory-name hint (`vendor`, `dist`, ...): defers to gitignore.
    Directory,
    /// OS metadata file, suppressed unconditionally.
    Noise,
}

/// Whether a lookup may run slow work (`git`) on the calling thread.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Lookup {
    /// Run a missing lookup inline and re-check every fingerprint: arming
    /// walks and other callers off the event thread.
    Wait,
    /// The shared event thread: never run `git`. A missing lookup starts in
    /// the background and is served empty meanwhile; cached files are
    /// trusted for [`EVENT_REVALIDATE`].
    NoWait,
}

/// File mtime and length, or `None` if absent; length catches same-second edits
/// on coarse-mtime filesystems.
type FileFingerprint = Option<(std::time::SystemTime, u64)>;

/// One compiled ignore file and the fingerprint it was compiled from.
struct CachedIgnoreFile {
    /// `None` when the file is absent or holds no patterns.
    matcher: Option<Arc<Gitignore>>,
    fingerprint: FileFingerprint,
    /// When `fingerprint` was last compared with the file.
    checked_at: Instant,
    /// Recency tick for eviction.
    last_used: u64,
}

/// Compiled ignore files keyed by `(file, root its patterns are relative to,
/// whether they fold case)`. A global excludes file is shared by repositories
/// with different roots and different `core.ignorecase`.
type IgnoreFileCache = Mutex<HashMap<(PathBuf, PathBuf, bool), CachedIgnoreFile>>;

/// Lists a repo's tracked files that match an ignore rule (`git ls-files -i`);
/// `None` when the listing failed or timed out.
pub(crate) type LsFiles = Arc<dyn Fn(&Path) -> Option<Vec<PathBuf>> + Send + Sync>;

/// Where git keeps a repository's index and exclude file. In a linked worktree
/// or submodule `<root>/.git` is a pointer file, so these cannot be derived
/// from the root alone.
#[derive(Clone)]
struct RepoGitPaths {
    /// `<gitdir>/index`.
    index: PathBuf,
    /// `<common dir or gitdir>/info/exclude`.
    info_exclude: PathBuf,
}

impl RepoGitPaths {
    /// Resolve from the filesystem; falls back to `<root>/.git` when unresolvable.
    fn resolve(repo_root: &Path) -> Self {
        let git_dir =
            crate::git::resolve_gitdir(repo_root).unwrap_or_else(|| repo_root.join(".git"));
        let exclude_dir =
            crate::git::resolve_common_dir(&git_dir).unwrap_or_else(|| git_dir.clone());
        Self {
            index: git_dir.join("index"),
            info_exclude: exclude_dir.join("info/exclude"),
        }
    }
}

/// [`RepoGitPaths`], when its index was last seen to exist, and the index
/// fingerprint read last with the time that read began.
struct CachedGitPaths {
    paths: RepoGitPaths,
    checked_at: Instant,
    index_read: Option<(FileFingerprint, Instant)>,
}

/// The ignore-related memoization caches owned by a [`WatchRegistry`].
pub(crate) struct IgnoreCaches {
    /// Compiled ignore files.
    ignore_files: IgnoreFileCache,
    /// Per-repo cache of force-added file sets.
    pub(super) force_added: ForceAddedCache,
    /// Per-repo git file locations; one small entry per repository.
    git_paths: Mutex<HashMap<PathBuf, CachedGitPaths>>,
    /// Per-repo global excludes file and case folding.
    settings: IgnoreSettingsCache,
    /// Source of recency ticks.
    tick: AtomicU64,
    /// Counts changes to the ignore rules. One counter for every repository:
    /// telling whose rules an ignore file feeds would take a tree walk, and a
    /// spare listing in the others is cheap.
    rules_generation: AtomicU64,
    /// Source of the force-added sets.
    ls_files: LsFiles,
    /// Source of the per-repo settings.
    settings_source: IgnoreSettingsSource,
    /// Who is told when a repository's settings change.
    settings_listeners: SettingsListeners,
}

impl IgnoreCaches {
    /// Empty caches whose force-added sets come from `ls_files`, with git's
    /// default settings: no global excludes file, case-sensitive (so tests
    /// never read the user's git config).
    #[cfg(test)]
    pub(crate) fn new(ls_files: LsFiles) -> Self {
        Self::with_sources(
            ls_files,
            Arc::new(|_: &Path| Some(RepoIgnoreSettings::default())),
        )
    }

    /// Empty caches over the given force-added and settings sources.
    pub(crate) fn with_sources(ls_files: LsFiles, settings_source: IgnoreSettingsSource) -> Self {
        Self {
            ignore_files: Mutex::new(HashMap::new()),
            force_added: Mutex::new(HashMap::new()),
            git_paths: Mutex::new(HashMap::new()),
            settings: Mutex::new(HashMap::new()),
            tick: AtomicU64::new(0),
            rules_generation: AtomicU64::new(0),
            ls_files,
            settings_source,
            settings_listeners: Mutex::new(Vec::new()),
        }
    }

    /// A strictly increasing recency tick.
    fn next_tick(&self) -> u64 {
        self.tick.fetch_add(1, Ordering::Relaxed)
    }

    /// How many times the ignore rules have changed; a force-added set listed
    /// under an older count is stale.
    fn rules_generation(&self) -> u64 {
        self.rules_generation.load(Ordering::Acquire)
    }

    /// Record that an ignore rule changed.
    fn rules_changed(&self) {
        self.rules_generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Git file locations of `repo_root`, re-resolved once the cached index is
    /// found missing (worktree moved, index not created yet); the index is
    /// checked at most every [`EVENT_REVALIDATE`].
    fn repo_git_paths(&self, repo_root: &Path) -> RepoGitPaths {
        let now = Instant::now();
        let mut cache = self.git_paths.lock_or_recover();
        if let Some(cached) = cache.get_mut(repo_root) {
            let fresh = now.saturating_duration_since(cached.checked_at) < EVENT_REVALIDATE;
            if fresh || fingerprint_file(&cached.paths.index).is_some() {
                if !fresh {
                    cached.checked_at = now;
                }
                return cached.paths.clone();
            }
        }
        let resolved = RepoGitPaths::resolve(repo_root);
        if cache.len() >= IGNORE_CACHE_CAPACITY {
            cache.clear();
        }
        cache.insert(
            repo_root.to_path_buf(),
            CachedGitPaths {
                paths: resolved.clone(),
                checked_at: now,
                index_read: None,
            },
        );
        resolved
    }

    /// The fingerprint of `repo_root`'s index. The event thread
    /// ([`Lookup::NoWait`]) trusts one read less than [`EVENT_REVALIDATE`]
    /// ago instead of reading the file for every ignored path; the watcher's
    /// own event for the index ends that trust at once
    /// ([`Self::index_changed`]). Every read is kept, so the event thread
    /// never judges by an older one than a listing has seen.
    pub(super) fn index_fingerprint(&self, repo_root: &Path, lookup: Lookup) -> FileFingerprint {
        let started = Instant::now();
        if lookup == Lookup::NoWait
            && let Some((fingerprint, read_at)) = self
                .git_paths
                .lock_or_recover()
                .get(repo_root)
                .and_then(|cached| cached.index_read)
            && started.saturating_duration_since(read_at) < EVENT_REVALIDATE
        {
            return fingerprint;
        }
        let fingerprint = fingerprint_file(&self.repo_git_paths(repo_root).index);
        if let Some(cached) = self.git_paths.lock_or_recover().get_mut(repo_root)
            && cached
                .index_read
                .is_none_or(|(_, read_at)| read_at <= started)
        {
            cached.index_read = Some((fingerprint, started));
        }
        fingerprint
    }

    /// Forget the fingerprint read of every index at `path`: the watcher saw
    /// it change. Called for every event path, so anything not named `index`
    /// returns before the lock.
    pub(in crate::watcher::filesystem) fn index_changed(&self, path: &Path) {
        if path.file_name() != Some(std::ffi::OsStr::new("index")) {
            return;
        }
        for cached in self.git_paths.lock_or_recover().values_mut() {
            if cached.paths.index == path {
                cached.index_read = None;
            }
        }
    }

    /// The `info/exclude` file the repository at `repo_root` reads.
    pub(super) fn info_exclude(&self, repo_root: &Path) -> PathBuf {
        self.repo_git_paths(repo_root).info_exclude
    }

    /// The index file of the repository at `repo_root`.
    pub(super) fn index(&self, repo_root: &Path) -> PathBuf {
        self.repo_git_paths(repo_root).index
    }

    /// The live listeners, for a caller that holds no lock when it calls them.
    fn listeners(&self) -> Vec<Arc<dyn settings::SettingsListener>> {
        self.settings_listeners
            .lock_or_recover()
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect()
    }

    /// The ignore file `file` compiled with patterns relative to `root`,
    /// folding case if `ignore_case`; `None` when it is absent or empty. File
    /// I/O runs with no lock held.
    fn ignore_file(
        &self,
        file: &Path,
        root: &Path,
        ignore_case: bool,
        lookup: Lookup,
    ) -> Option<Arc<Gitignore>> {
        let key = (file.to_path_buf(), root.to_path_buf(), ignore_case);
        let tick = self.next_tick();
        let now = Instant::now();
        if lookup == Lookup::NoWait {
            let mut cache = self.ignore_files.lock_or_recover();
            if let Some(entry) = cache.get_mut(&key)
                && now.saturating_duration_since(entry.checked_at) < EVENT_REVALIDATE
            {
                entry.last_used = tick;
                return entry.matcher.clone();
            }
        }

        let fingerprint = fingerprint_file(file);
        // `Some(None)`: cached, but compiled from other contents.
        let cached = self
            .ignore_files
            .lock_or_recover()
            .get(&key)
            .map(|entry| (entry.fingerprint == fingerprint).then(|| entry.matcher.clone()));
        let matcher = match cached {
            Some(Some(matcher)) => matcher,
            stale_or_new => {
                // An edit no watch reported, such as one to the global excludes file.
                if stale_or_new.is_some() {
                    self.rules_changed();
                }
                fingerprint
                    .is_some()
                    .then(|| compile_ignore_file(file, root, ignore_case))
                    .flatten()
            }
        };

        let mut cache = self.ignore_files.lock_or_recover();
        cache.insert(
            key,
            CachedIgnoreFile {
                matcher: matcher.clone(),
                fingerprint,
                checked_at: now,
                last_used: tick,
            },
        );
        evict_to_capacity(&mut cache, IGNORE_FILE_CACHE_CAPACITY, |entry| {
            entry.last_used
        });
        drop(cache);
        matcher
    }

    /// Drop every cached compilation of `file`, so the next lookup re-reads it,
    /// and mark every force-added set stale: the rule change can alter which
    /// tracked files match without touching an index.
    fn invalidate_ignore_file(&self, file: &Path) {
        self.ignore_files
            .lock_or_recover()
            .retain(|(cached, _, _), _| cached != file);
        self.rules_changed();
    }

    /// Drop the compiled ignore files of a repository no longer watched: a
    /// compiled file takes up to hundreds of KB. A lookup below a nested
    /// repository that is still watched compiles its files again.
    pub(in crate::watcher) fn forget_root(&self, repo_root: &Path) {
        self.ignore_files
            .lock_or_recover()
            .retain(|(_, root, _), _| !root.starts_with(repo_root));
    }

    /// Ignore files with a cached compilation.
    #[cfg(test)]
    fn cached_ignore_files(&self) -> Vec<PathBuf> {
        self.ignore_files
            .lock_or_recover()
            .keys()
            .map(|(file, _, _)| file.clone())
            .collect()
    }
}

impl Default for IgnoreCaches {
    /// Force-added sets and ignore settings from the repository's own git.
    fn default() -> Self {
        Self::with_sources(
            Arc::new(NativeGitBackend::tracked_ignored_files),
            Arc::new(|repo_root: &Path| {
                // `None` when git cannot answer, so a failure is not taken
                // for "case-sensitive, no global file".
                let ignore_case = NativeGitBackend::ignore_case(repo_root)?;
                Some(RepoIgnoreSettings {
                    excludes_file: NativeGitBackend::global_excludes_file(repo_root),
                    ignore_case,
                })
            }),
        )
    }
}

/// Start what the event thread may not run itself for `repo_root`: the lookup
/// of its ignore settings and its force-added listing.
pub(super) fn prime_in_background(repo_root: &Path, registry: &Arc<WatchRegistry>) {
    drop(ignore_settings(repo_root, registry, Lookup::NoWait));
    drop(force_added_set(repo_root, registry, Lookup::NoWait));
}

/// React to the watcher's own event on the ignore file `file` (a `.gitignore`
/// or `info/exclude`): apply the edit to the events queued behind it, and list
/// the watched repository's force-added set again at once, so its next edit
/// usually finds a current one. The listing runs in the background.
pub(super) fn ignore_file_changed(file: &Path, registry: &Arc<WatchRegistry>) {
    registry.ignore().invalidate_ignore_file(file);
    if let Some(root) = registry.longest_root_prefix(file) {
        drop(force_added_set(&root, registry, Lookup::NoWait));
    }
}

/// Compile `file` with patterns relative to `root`, folding case if
/// `ignore_case`; `None` if it holds none.
fn compile_ignore_file(file: &Path, root: &Path, ignore_case: bool) -> Option<Arc<Gitignore>> {
    let mut builder = GitignoreBuilder::new(root);
    // Before `add`: the option applies only to patterns added after it.
    if let Err(err) = builder.case_insensitive(ignore_case) {
        crate::debug_log!(
            "watcher",
            "Failed to set case folding for {}: {err}",
            file.display()
        );
    }
    if let Some(err) = builder.add(file) {
        crate::debug_log!(
            "watcher",
            "Failed to load ignore file {}: {err}",
            file.display()
        );
    }
    match builder.build() {
        Ok(matcher) => (!matcher.is_empty()).then(|| Arc::new(matcher)),
        Err(err) => {
            crate::debug_log!(
                "watcher",
                "Failed to build ignore matcher for {}: {err}",
                file.display()
            );
            None
        }
    }
}

/// The matchers that can decide one path, in precedence order.
struct IgnoreLayers {
    /// `(directory, matcher)` for each existing `.gitignore` from the path's
    /// directory up to the repo root, deepest first.
    nested: Vec<(PathBuf, Arc<Gitignore>)>,
    /// `info/exclude`, then the global excludes file; both rooted at the repo root.
    repo_wide: Vec<Arc<Gitignore>>,
}

impl IgnoreLayers {
    /// The layers for `path` under `repo_root`.
    fn load(repo_root: &Path, path: &Path, registry: &Arc<WatchRegistry>, lookup: Lookup) -> Self {
        let ignore = registry.ignore();
        let settings = ignore_settings(repo_root, registry, lookup);
        let ignore_case = settings.as_ref().is_some_and(|known| known.ignore_case);
        let mut nested = Vec::new();
        let dir = path.parent().unwrap_or(repo_root);
        for ancestor in dir.ancestors() {
            if !ancestor.starts_with(repo_root) {
                break;
            }
            if let Some(matcher) =
                ignore.ignore_file(&ancestor.join(".gitignore"), ancestor, ignore_case, lookup)
            {
                nested.push((ancestor.to_path_buf(), matcher));
            }
            if ancestor == repo_root {
                break;
            }
        }

        let mut repo_wide = Vec::with_capacity(2);
        let git_paths = ignore.repo_git_paths(repo_root);
        if let Some(matcher) =
            ignore.ignore_file(&git_paths.info_exclude, repo_root, ignore_case, lookup)
        {
            repo_wide.push(matcher);
        }
        if let Some(global) = settings
            .as_ref()
            .and_then(|known| known.excludes_file.as_deref())
            && let Some(matcher) = ignore.ignore_file(global, repo_root, ignore_case, lookup)
        {
            repo_wide.push(matcher);
        }
        Self { nested, repo_wide }
    }

    /// The decision for `candidate` alone: `Some(true)` ignored, `Some(false)`
    /// re-included by a negation, `None` when no pattern matches. Within one
    /// file the last matching line wins.
    fn decide(&self, repo_root: &Path, candidate: &Path, is_dir: bool) -> Option<bool> {
        let nested = self.nested.iter().filter_map(|(dir, matcher)| {
            candidate
                .strip_prefix(dir)
                .ok()
                .filter(|relative| !relative.as_os_str().is_empty())
                .map(|relative| (relative, matcher))
        });
        let relative_to_root = candidate.strip_prefix(repo_root).ok()?;
        let repo_wide = self
            .repo_wide
            .iter()
            .map(|matcher| (relative_to_root, matcher));
        for (relative, matcher) in nested.chain(repo_wide) {
            match matcher.matched(relative, is_dir) {
                Match::Ignore(_) => return Some(true),
                Match::Whitelist(_) => return Some(false),
                Match::None => {}
            }
        }
        None
    }

    /// Whether `path` is ignored: decided by the path itself, else by its
    /// nearest decided ancestor directory (an ignored directory hides its
    /// contents), like `Gitignore::matched_path_or_any_parents`.
    fn ignores(&self, repo_root: &Path, path: &Path, is_dir: bool) -> bool {
        if self.nested.is_empty() && self.repo_wide.is_empty() {
            return false;
        }
        let mut candidate = path;
        let mut candidate_is_dir = is_dir;
        while candidate != repo_root {
            if let Some(ignored) = self.decide(repo_root, candidate, candidate_is_dir) {
                return ignored;
            }
            let Some(parent) = candidate.parent() else {
                return false;
            };
            candidate = parent;
            candidate_is_dir = true;
        }
        false
    }
}

/// Fingerprint one file; absent maps to `None`.
fn fingerprint_file(path: &Path) -> FileFingerprint {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    Some((modified, metadata.len()))
}

/// Attribution and ignore verdict of one event path, each computed at most once
/// so a path consulted by several decisions is attributed and stat-ed once.
pub(super) struct EventPathVerdict<'a> {
    path: &'a Path,
    registry: &'a Arc<WatchRegistry>,
    /// Where the event being processed is delivered.
    callback: &'a Arc<PendingCallback>,
    attribution: OnceCell<Option<RepoAttribution>>,
    ignored: OnceCell<bool>,
}

impl<'a> EventPathVerdict<'a> {
    /// A verdict for `path`, seen by the watcher delivering to `callback`,
    /// with nothing computed yet.
    pub(super) const fn new(
        path: &'a Path,
        registry: &'a Arc<WatchRegistry>,
        callback: &'a Arc<PendingCallback>,
    ) -> Self {
        Self {
            path,
            registry,
            callback,
            attribution: OnceCell::new(),
            ignored: OnceCell::new(),
        }
    }

    /// The event path.
    pub(super) const fn path(&self) -> &'a Path {
        self.path
    }

    /// The registry the path is attributed through.
    pub(super) const fn registry(&self) -> &'a Arc<WatchRegistry> {
        self.registry
    }

    /// The repo the path belongs to, if any.
    pub(super) fn attribution(&self) -> Option<&RepoAttribution> {
        self.attribution
            .get_or_init(|| attribute_repo_detailed(self.path, self.registry))
            .as_ref()
    }

    /// Whether the path is gitignored and not force-added, judged without
    /// running git (this is the event thread). While the force-added set is
    /// being listed the answer is provisional: if the listing shows the file
    /// to be tracked, the callback receives a Git event for it then.
    pub(super) fn is_gitignored(&self) -> bool {
        self.ignored(Some(self.callback))
    }

    /// [`Self::is_gitignored`], reporting a provisional answer's correction to `waiter`.
    fn ignored(&self, waiter: Option<&Arc<PendingCallback>>) -> bool {
        self.attribution().is_some_and(|attribution| {
            *self.ignored.get_or_init(|| {
                let repo = attribution.repo();
                gitignore_verdict(repo, self.path, self.registry, Lookup::NoWait, waiter)
            })
        })
    }

    /// A language marker inside a gitignored subtree of a genuine repo;
    /// root-level markers always count.
    pub(super) fn language_marker_is_ignored(&self) -> bool {
        // No correction is asked for: it would be a Git event, and this is
        // not the decision to send one.
        self.attribution().is_some_and(|attribution| {
            attribution.is_genuine_repo()
                && self
                    .path
                    .parent()
                    .is_some_and(|parent| parent != attribution.repo())
        }) && self.ignored(None)
    }
}

/// Whether `path` is gitignored and not force-added, waiting for any lookup it
/// needs (see [`Lookup::Wait`]).
pub(super) fn path_is_gitignored(
    repo_root: &Path,
    path: &Path,
    registry: &Arc<WatchRegistry>,
) -> bool {
    gitignore_verdict(repo_root, path, registry, Lookup::Wait, None)
}

/// Whether a force-added file lies below the ignored directory `dir` of
/// `repo_root`. Its edits change `git status`, so the poll backend arms the
/// directory like any other; the events of the ignored files beside it are
/// still judged one by one. Waits for the first listing, as an arming walk
/// may.
pub(super) fn holds_force_added(
    repo_root: &Path,
    dir: &Path,
    registry: &Arc<WatchRegistry>,
) -> bool {
    force_added_set(repo_root, registry, Lookup::Wait)
        .iter()
        .any(|file| file.starts_with(dir))
}

/// Whether `path` under `repo_root` is gitignored and not force-added.
///
/// A path not under `repo_root` (e.g. reported through a symlinked spelling of
/// a canonical root) is never ignored: the matchers are rooted at `repo_root`.
/// Directories skip the force-added set, which lists only tracked files.
/// `waiter` is told later if a "not force-added" answer proves wrong.
fn gitignore_verdict(
    repo_root: &Path,
    path: &Path,
    registry: &Arc<WatchRegistry>,
    lookup: Lookup,
    waiter: Option<&Arc<PendingCallback>>,
) -> bool {
    let Ok(relative) = path.strip_prefix(repo_root) else {
        return false;
    };
    if relative.as_os_str().is_empty() {
        return false;
    }
    let is_dir = path.is_dir();
    let layers = IgnoreLayers::load(repo_root, path, registry, lookup);
    if !layers.ignores(repo_root, path, is_dir) {
        return false;
    }
    if is_dir {
        return true;
    }
    // Force-added files are tracked, so edits still change `git status`.
    !is_force_added(repo_root, path, registry, lookup, waiter)
}

#[cfg(test)]
mod tests {
    use super::settings::{RepoIgnoreSettings, git_config_changed};
    use super::{IGNORE_FILE_CACHE_CAPACITY, IgnoreCaches, path_is_gitignored};
    use crate::watcher::WatchRegistry;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// A registry over `excludes` as the global excludes file and an empty
    /// force-added set.
    fn registry_with_global(excludes: Option<PathBuf>) -> Arc<WatchRegistry> {
        registry_with_settings(move |_| RepoIgnoreSettings {
            excludes_file: excludes.clone(),
            ignore_case: false,
        })
    }

    /// A registry whose ignore settings come from `settings` and whose
    /// force-added sets are empty.
    fn registry_with_settings(
        settings: impl Fn(&Path) -> RepoIgnoreSettings + Send + Sync + 'static,
    ) -> Arc<WatchRegistry> {
        Arc::new(WatchRegistry::with_ignore(IgnoreCaches::with_sources(
            Arc::new(|_: &Path| -> Option<Vec<PathBuf>> { Some(Vec::new()) }),
            Arc::new(move |repo: &Path| Some(settings(repo))),
        )))
    }

    #[test]
    fn hot_ignore_file_survives_capacity_overflow() {
        let registry = registry_with_global(None);
        let repo = PathBuf::from("/gpy-ignore-cache-test-repo");
        let hot_dir = repo.join("hot");
        let hot_file = hot_dir.join("file.txt");
        assert!(!path_is_gitignored(&repo, &hot_file, &registry));

        for index in 0..IGNORE_FILE_CACHE_CAPACITY.saturating_add(16) {
            let other = repo.join(format!("other-{index}")).join("file.txt");
            assert!(!path_is_gitignored(&repo, &other, &registry));
            if index.is_multiple_of(256) {
                assert!(
                    registry
                        .ignore()
                        .cached_ignore_files()
                        .contains(&hot_dir.join(".gitignore")),
                    "hot ignore file evicted after inserting directory {index}"
                );
            }
            assert!(!path_is_gitignored(&repo, &hot_file, &registry));
        }
    }

    #[test]
    fn unwatching_a_repository_drops_its_compiled_ignore_files() {
        let registry = registry_with_global(Some(PathBuf::from("/gpy-global-excludes")));
        let (left, kept) = (PathBuf::from("/gpy-left"), PathBuf::from("/gpy-left-kept"));
        for repo in [&left, &kept] {
            assert!(!path_is_gitignored(repo, &repo.join("src/a.rs"), &registry));
        }
        let cached_before = registry.ignore().cached_ignore_files().len();

        registry.remove_roots([left.as_path()]);

        let cached = registry.ignore().cached_ignore_files();
        assert!(cached.contains(&kept.join("src/.gitignore")), "{cached:?}");
        assert!(!cached.iter().any(|file| file.starts_with(&left)));
        assert_eq!(
            cached.len().saturating_mul(2),
            cached_before,
            "the global excludes file compiled for the left repository goes too"
        );
    }

    /// `/dist` in a nested `.gitignore` is anchored to that directory.
    #[test]
    fn nested_anchored_pattern_matches_relative_to_its_directory() {
        let registry = registry_with_global(None);
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let repo = tmp.path();
        let package = repo.join("packages").join("foo");
        std::fs::create_dir_all(package.join("dist")).expect("dist dir");
        std::fs::create_dir_all(package.join("docs")).expect("docs dir");
        std::fs::write(package.join(".gitignore"), "/dist\ndocs/*.md\n").expect("gitignore");

        assert!(path_is_gitignored(
            repo,
            &package.join("dist").join("bundle.js"),
            &registry
        ));
        assert!(path_is_gitignored(
            repo,
            &package.join("docs").join("api.md"),
            &registry
        ));
        assert!(
            !path_is_gitignored(repo, &repo.join("dist").join("bundle.js"), &registry),
            "a nested anchored rule must not reach the repo root"
        );
    }

    /// A `.gitignore` negation outranks `info/exclude`, which outranks the
    /// global excludes file.
    #[test]
    fn gitignore_outranks_info_exclude_which_outranks_global_excludes() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git").join("info")).expect("info dir");
        let global = tmp.path().join("global-ignore");
        std::fs::write(&global, "*.swp\n*.keep\n.idea/\n").expect("global ignore");
        std::fs::write(
            repo.join(".git").join("info").join("exclude"),
            "!*.keep\nlocal.txt\n",
        )
        .expect("info/exclude");
        std::fs::write(repo.join(".gitignore"), "!local.txt\n").expect("gitignore");
        let registry = registry_with_global(Some(global));

        assert!(path_is_gitignored(&repo, &repo.join("a.swp"), &registry));
        assert!(path_is_gitignored(
            &repo,
            &repo.join(".idea").join("workspace.xml"),
            &registry
        ));
        assert!(
            !path_is_gitignored(&repo, &repo.join("a.keep"), &registry),
            "info/exclude must outrank the global excludes file"
        );
        assert!(
            !path_is_gitignored(&repo, &repo.join("local.txt"), &registry),
            ".gitignore must outrank info/exclude"
        );
    }

    /// A repository switched to another excludes file is judged by the new
    /// one once its config is seen to change.
    #[test]
    fn a_changed_excludes_file_is_picked_up() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
        let first = tmp.path().join("ig1");
        let second = tmp.path().join("ig2");
        std::fs::write(&first, "*.foo\n").expect("first excludes file");
        std::fs::write(&second, "*.bar\n").expect("second excludes file");
        let switched = Arc::new(AtomicBool::new(false));
        let switched_for_source = Arc::clone(&switched);
        let registry = registry_with_settings(move |_| RepoIgnoreSettings {
            excludes_file: Some(if switched_for_source.load(Ordering::SeqCst) {
                second.clone()
            } else {
                first.clone()
            }),
            ignore_case: false,
        });
        assert!(path_is_gitignored(&repo, &repo.join("x.foo"), &registry));

        switched.store(true, Ordering::SeqCst);
        git_config_changed(&repo.join(".git").join("config"), &registry);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut switched_over = false;
        while !switched_over && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            switched_over = path_is_gitignored(&repo, &repo.join("x.bar"), &registry);
        }

        assert!(switched_over, "the new excludes file must take effect");
        assert!(
            !path_is_gitignored(&repo, &repo.join("x.foo"), &registry),
            "the old excludes file must stop applying"
        );
    }

    /// Whether `keep.log` is ignored under `*.log` and `!Keep.log` in a
    /// repository with the given `core.ignorecase`.
    fn lowercase_name_is_ignored_despite_mixed_case_negation(ignore_case: bool) -> bool {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let repo = tmp.path();
        std::fs::write(repo.join(".gitignore"), "*.log\n!Keep.log\n").expect("gitignore");
        let registry = registry_with_settings(move |_| RepoIgnoreSettings {
            excludes_file: None,
            ignore_case,
        });
        path_is_gitignored(repo, &repo.join("keep.log"), &registry)
    }

    /// git matches patterns without regard to case when `core.ignorecase` is
    /// set, so a negation spelled in another case re-includes the file.
    #[test]
    fn case_insensitive_rules_follow_core_ignorecase() {
        assert!(
            !lowercase_name_is_ignored_despite_mixed_case_negation(true),
            "with core.ignorecase, `!Keep.log` re-includes keep.log"
        );
        assert!(
            lowercase_name_is_ignored_despite_mixed_case_negation(false),
            "without it, `!Keep.log` does not match keep.log"
        );
    }

    /// One global excludes file serves repositories that differ in
    /// `core.ignorecase`; each is judged by its own setting.
    #[test]
    fn a_shared_excludes_file_is_compiled_per_case_setting() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let global = tmp.path().join("global-ignore");
        std::fs::write(&global, "*.log\n!Keep.log\n").expect("global ignore");
        let folding = tmp.path().join("folding");
        let exact = tmp.path().join("exact");
        let folding_for_source = folding.clone();
        let registry = registry_with_settings(move |repo| RepoIgnoreSettings {
            excludes_file: Some(global.clone()),
            ignore_case: repo == folding_for_source,
        });

        assert!(!path_is_gitignored(
            &folding,
            &folding.join("keep.log"),
            &registry
        ));
        assert!(path_is_gitignored(
            &exact,
            &exact.join("keep.log"),
            &registry
        ));
        assert!(
            !path_is_gitignored(&folding, &folding.join("keep.log"), &registry),
            "the case-sensitive compilation must not replace the folding one"
        );
    }

    /// A path outside the (canonical) root is judged not ignored instead of
    /// tripping the matcher's "path is expected to be under the root" assert.
    #[test]
    fn path_outside_the_root_is_not_ignored() {
        let registry = registry_with_global(None);
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        std::fs::write(repo.join(".gitignore"), "*\n").expect("gitignore");

        assert!(!path_is_gitignored(
            &repo,
            &tmp.path().join("elsewhere").join("config.toml"),
            &registry
        ));
    }
}
