//! Shared watcher state: watched roots, external git directories, config paths.

use super::filesystem;
use crate::env_config::WATCH_WORKTREE;
use crate::sync_ext::{MutexExt, RwLockExt};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Decides whether the repository rooted at the path may be watched. Built by
/// the agent from configuration so the watcher does not depend on it.
pub(crate) type RepoFilter = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// What a change at or below a registered reload path reloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReloadKind {
    /// The configuration, and with it the palette and the active theme.
    Config,
    /// The active theme alone.
    Theme,
}

/// All watcher state, shared by the coordinators and filesystem watcher of one
/// process. Fields are independently locked: they are read on separate hot
/// paths and never need mutual consistency.
pub struct WatchRegistry {
    /// Watched git roots; mirrors `MultiRepoWatcher::watched_repos` keys and is
    /// used for longest-prefix event attribution.
    roots: Mutex<HashSet<PathBuf>>,
    /// Watched roots whose working tree has a live recursive watch. The rest
    /// (worktree watching off, the home directory, a watch the OS refused)
    /// report changes inside their git directory only.
    worktree_roots: Mutex<HashSet<PathBuf>>,
    /// See [`ExternalGitDirs`].
    external_gitdirs: RwLock<ExternalGitDirs>,
    /// See [`CommonGitDirs`].
    common_gitdirs: RwLock<CommonGitDirs>,
    /// Config-file paths classified as [`FileEvent::Config`], canonical and absolute.
    config_paths: RwLock<HashSet<PathBuf>>,
    /// Files and directories whose changes reload the config or the theme,
    /// whatever git ignore rules and `git.watch_worktree` say.
    reload_paths: RwLock<HashMap<PathBuf, ReloadKind>>,
    /// The effective `git.watch_worktree` setting.
    worktree_enabled: AtomicBool,
    /// Which repositories may be watched; `None` allows all.
    repo_filter: RwLock<Option<RepoFilter>>,
    /// Ignore caches consulted by the filesystem layer.
    ignore: filesystem::IgnoreCaches,
    /// Which watched roots hold another as a submodule. Dropped with either
    /// root, so [`Self::remove_roots`] and [`Self::clear_roots`] own that.
    submodule_links: filesystem::SubmoduleLinks,
}

impl WatchRegistry {
    /// An empty registry; worktree watching from `GPY_WATCH_WORKTREE`, else on.
    #[must_use]
    pub fn new() -> Self {
        Self::with_ignore(filesystem::IgnoreCaches::default())
    }

    /// [`Self::new`] over the given ignore caches.
    pub(crate) fn with_ignore(ignore: filesystem::IgnoreCaches) -> Self {
        Self::with_sources(ignore, filesystem::SubmoduleLinks::default())
    }

    /// [`Self::new`] over the given ignore caches and submodule relations.
    pub(crate) fn with_sources(
        ignore: filesystem::IgnoreCaches,
        submodule_links: filesystem::SubmoduleLinks,
    ) -> Self {
        Self {
            roots: Mutex::new(HashSet::new()),
            worktree_roots: Mutex::new(HashSet::new()),
            external_gitdirs: RwLock::new(ExternalGitDirs::new()),
            common_gitdirs: RwLock::new(CommonGitDirs::new()),
            config_paths: RwLock::new(HashSet::new()),
            reload_paths: RwLock::new(HashMap::new()),
            worktree_enabled: AtomicBool::new(env_watch_worktree_override().unwrap_or(true)),
            repo_filter: RwLock::new(None),
            ignore,
            submodule_links,
        }
    }

    /// Whether worktree watching is currently in effect.
    pub(crate) fn worktree_enabled(&self) -> bool {
        self.worktree_enabled.load(Ordering::Relaxed)
    }

    /// Apply `git.watch_worktree`; `GPY_WATCH_WORKTREE` overrides it.
    pub(crate) fn set_worktree_enabled(&self, config_enabled: bool) {
        let effective = env_watch_worktree_override().unwrap_or(config_enabled);
        self.worktree_enabled.store(effective, Ordering::Relaxed);
    }

    /// Install the predicate deciding which repositories may be watched.
    pub(crate) fn set_repo_filter(&self, filter: RepoFilter) {
        *self.repo_filter.write_or_recover() = Some(filter);
    }

    /// Whether the repository at `root` may be watched; `true` until a filter is set.
    pub(crate) fn repo_allowed(&self, root: &Path) -> bool {
        // Clone out so the filter never runs under the lock.
        let filter = self.repo_filter.read_or_recover().clone();
        filter.is_none_or(|allowed| allowed(root))
    }

    /// The `.gitignore`/force-added caches for the watcher this registry backs.
    pub(crate) const fn ignore(&self) -> &filesystem::IgnoreCaches {
        &self.ignore
    }

    /// The cached submodule relations among the watched roots.
    pub(crate) const fn submodule_links(&self) -> &filesystem::SubmoduleLinks {
        &self.submodule_links
    }

    /// Record `root` as a watched git root.
    pub(crate) fn insert_root(&self, root: PathBuf) {
        self.roots.lock_or_recover().insert(root);
    }

    /// Drop every root in `roots` from the watched set, under one lock.
    pub(crate) fn remove_roots<'a>(&self, roots: impl IntoIterator<Item = &'a Path>) {
        let mut guard = self.roots.lock_or_recover();
        let mut worktree_guard = self.worktree_roots.lock_or_recover();
        for root in roots {
            guard.remove(root);
            worktree_guard.remove(root);
            self.submodule_links.forget_root(root);
            self.ignore.forget_root(root);
        }
    }

    /// Forget every watched root.
    pub(crate) fn clear_roots(&self) {
        self.roots.lock_or_recover().clear();
        self.worktree_roots.lock_or_recover().clear();
        self.submodule_links.clear();
    }

    /// Record whether the working tree of `root` has a live recursive watch.
    /// The watcher calls this wherever it sets a repository's worktree state.
    pub(crate) fn set_root_worktree_watched(&self, root: &Path, watched: bool) {
        let mut guard = self.worktree_roots.lock_or_recover();
        if !watched {
            guard.remove(root);
        } else if !guard.contains(root) {
            guard.insert(root.to_path_buf());
        }
    }

    /// Whether changes in the working tree of `root` are being reported.
    pub(crate) fn root_worktree_watched(&self, root: &Path) -> bool {
        self.worktree_roots.lock_or_recover().contains(root)
    }

    /// Whether `root` is a registered watched root.
    pub(crate) fn root_is_registered(&self, root: &Path) -> bool {
        self.roots.lock_or_recover().contains(root)
    }

    /// Every watched root.
    pub(crate) fn root_snapshot(&self) -> Vec<PathBuf> {
        self.roots.lock_or_recover().iter().cloned().collect()
    }

    /// The watched roots at or below any of `dirs`.
    pub(crate) fn roots_below(&self, dirs: &[PathBuf]) -> Vec<PathBuf> {
        self.roots
            .lock_or_recover()
            .iter()
            .filter(|root| dirs.iter().any(|dir| root.starts_with(dir)))
            .cloned()
            .collect()
    }

    /// The deepest watched root that is an ancestor of (or equal to) `path`:
    /// one hash lookup per path component, longest first.
    pub(crate) fn longest_root_prefix(&self, path: &Path) -> Option<PathBuf> {
        let guard = self.roots.lock_or_recover();
        path.ancestors()
            .find(|ancestor| guard.contains(*ancestor))
            .map(Path::to_path_buf)
    }

    /// `path` relative to the deepest watched root at or above it; empty for a
    /// root itself, `None` outside every root.
    pub(crate) fn path_below_longest_root<'path>(&self, path: &'path Path) -> Option<&'path Path> {
        let guard = self.roots.lock_or_recover();
        let root = path
            .ancestors()
            .find(|ancestor| guard.contains(*ancestor))?;
        drop(guard);
        path.strip_prefix(root).ok()
    }

    /// The subset of `candidates` that are registered watched roots.
    pub(crate) fn filter_registered_roots(&self, candidates: Vec<PathBuf>) -> Vec<PathBuf> {
        let guard = self.roots.lock_or_recover();
        let registered = candidates
            .into_iter()
            .filter(|candidate| guard.contains(candidate))
            .collect();
        drop(guard);
        registered
    }

    /// Classify changes to `path` as config changes. Returns the spellings
    /// stored (canonical and absolute), for [`Self::unregister_config_path`].
    pub(crate) fn register_config_path(&self, path: &Path) -> Vec<PathBuf> {
        let spellings = normalize_config_paths(path);
        self.config_paths
            .write_or_recover()
            .extend(spellings.iter().cloned());
        spellings
    }

    /// Drop one spelling [`Self::register_config_path`] returned.
    pub(crate) fn unregister_config_path(&self, path: &Path) {
        self.config_paths.write_or_recover().remove(path);
    }

    /// How many config and reload spellings are registered.
    #[cfg(all(test, unix))]
    pub(crate) fn registered_reload_count(&self) -> usize {
        let config_paths = self.config_paths.read_or_recover().len();
        config_paths.saturating_add(self.reload_paths.read_or_recover().len())
    }

    /// Whether `path` is a registered config path. Hot path, so no
    /// normalization: event paths are absolute and registration stores both
    /// canonical and absolute spellings.
    pub(crate) fn is_registered_config_path(&self, path: &Path) -> bool {
        self.config_paths.read_or_recover().contains(path)
    }

    /// Classify every change at or below `path` as `kind`. Returns the
    /// spellings stored (canonical and absolute), for
    /// [`Self::unregister_reload_path`]: once `path` moved, they can no longer
    /// be derived from it.
    #[must_use = "the spellings are needed to unregister"]
    pub(crate) fn register_reload_path(&self, path: &Path, kind: ReloadKind) -> Vec<PathBuf> {
        let spellings = normalize_config_paths(path);
        self.reload_paths
            .write_or_recover()
            .extend(spellings.iter().map(|spelling| (spelling.clone(), kind)));
        spellings
    }

    /// Drop one spelling [`Self::register_reload_path`] returned.
    pub(crate) fn unregister_reload_path(&self, path: &Path) {
        self.reload_paths.write_or_recover().remove(path);
    }

    /// What a change to `path` reloads: the kind of the nearest registered
    /// path at or above it.
    pub(crate) fn reload_kind(&self, path: &Path) -> Option<ReloadKind> {
        let guard = self.reload_paths.read_or_recover();
        if guard.is_empty() {
            return None;
        }
        path.ancestors()
            .find_map(|ancestor| guard.get(ancestor).copied())
    }

    /// A registered config path that a change somewhere in `scopes`, or
    /// anywhere when empty, may have touched: one at, above or below a scope.
    pub(crate) fn config_path_in_scopes(&self, scopes: &[PathBuf]) -> Option<PathBuf> {
        let in_scope = |path: &&PathBuf| {
            scopes.is_empty()
                || scopes
                    .iter()
                    .any(|scope| path.starts_with(scope) || scope.starts_with(path))
        };
        let file = self
            .config_paths
            .read_or_recover()
            .iter()
            .find(in_scope)
            .cloned();
        file.or_else(|| {
            self.reload_paths
                .read_or_recover()
                .iter()
                .filter(|(_, kind)| **kind == ReloadKind::Config)
                .map(|(path, _)| path)
                .find(in_scope)
                .cloned()
        })
    }

    /// Record an external gitdir → working-root mapping; both paths canonical.
    pub(crate) fn register_external_gitdir(&self, git_dir: &Path, git_root: &Path) {
        self.external_gitdirs
            .write_or_recover()
            .insert(git_dir.to_path_buf(), git_root.to_path_buf());
    }

    /// Remove a previously registered external gitdir mapping (no-op if absent).
    pub(crate) fn unregister_external_gitdir(&self, git_dir: &Path) {
        self.external_gitdirs.write_or_recover().remove(git_dir);
    }

    /// The working root of the longest registered external gitdir prefixing
    /// `path`, if the remainder is git-significant.
    pub(crate) fn attribute_external_gitdir(&self, path: &Path) -> Option<PathBuf> {
        let guard = self.external_gitdirs.read_or_recover();
        let (git_dir, git_root) = guard
            .iter()
            .filter(|(git_dir, _)| path.starts_with(git_dir))
            .max_by_key(|(git_dir, _)| git_dir.as_os_str().len())?;
        let relative = path.strip_prefix(git_dir).ok()?;
        let is_significant = is_git_significant_relative(relative);
        let root = git_root.clone();
        drop(guard);
        is_significant.then_some(root)
    }

    /// Record that `git_root` (a canonical linked-worktree working root) depends on
    /// the shared metadata in `common_dir` (canonical). Idempotent.
    pub(crate) fn register_common_gitdir(&self, common_dir: &Path, git_root: &Path) {
        self.common_gitdirs
            .write_or_recover()
            .entry(common_dir.to_path_buf())
            .or_default()
            .insert(git_root.to_path_buf());
    }

    /// Drop one dependent working root, removing the whole entry once the last one
    /// is gone (no-op if absent).
    pub(crate) fn unregister_common_gitdir(&self, common_dir: &Path, git_root: &Path) {
        let mut guard = self.common_gitdirs.write_or_recover();
        if let Some(dependents) = guard.get_mut(common_dir) {
            dependents.remove(git_root);
            if dependents.is_empty() {
                guard.remove(common_dir);
            }
        }
    }

    /// Linked-worktree roots that must refresh because shared metadata at `path`
    /// changed. Longest common-dir prefix wins, so a submodule's beats its super's.
    pub(crate) fn attribute_common_gitdir(&self, path: &Path) -> Vec<PathBuf> {
        let guard = self.common_gitdirs.read_or_recover();
        let Some((common_dir, dependents)) = guard
            .iter()
            .filter(|(common_dir, _)| path.starts_with(common_dir))
            .max_by_key(|(common_dir, _)| common_dir.as_os_str().len())
        else {
            return Vec::new();
        };
        let Ok(relative) = path.strip_prefix(common_dir) else {
            return Vec::new();
        };
        if !is_common_gitdir_significant_relative(relative) {
            return Vec::new();
        }
        let attributed = dependents.iter().cloned().collect();
        drop(guard);
        attributed
    }

    /// The working roots whose external or common git directory may have changed
    /// somewhere in `dirs`: it lies in one of them or holds one. A directory
    /// inside a common git directory counts only where metadata is shared.
    pub(crate) fn roots_with_gitdir_in(&self, dirs: &[PathBuf]) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .external_gitdirs
            .read_or_recover()
            .iter()
            .filter(|(git_dir, _)| {
                dirs.iter()
                    .any(|dir| git_dir.starts_with(dir) || dir.starts_with(git_dir))
            })
            .map(|(_, git_root)| git_root.clone())
            .collect();
        roots.extend(
            self.common_gitdirs
                .read_or_recover()
                .iter()
                .filter(|(common_dir, _)| {
                    dirs.iter().any(|dir| {
                        common_dir.starts_with(dir)
                            || dir
                                .strip_prefix(common_dir)
                                .is_ok_and(may_hold_shared_metadata)
                    })
                })
                .flat_map(|(_, dependents)| dependents.iter().cloned()),
        );
        roots
    }

    /// Whether `path` lies under any registered common git directory.
    pub(crate) fn is_under_registered_common_gitdir(&self, path: &Path) -> bool {
        self.common_gitdirs
            .read_or_recover()
            .keys()
            .any(|common_dir| path.starts_with(common_dir))
    }

    /// `path` relative to the deepest registered external gitdir (submodule,
    /// linked-worktree or `--separate-git-dir` gitdir) or common git directory
    /// holding it; `None` outside every one.
    pub(crate) fn path_below_registered_gitdir<'path>(
        &self,
        path: &'path Path,
    ) -> Option<&'path Path> {
        let below = |git_dir: &PathBuf| path.strip_prefix(git_dir).ok();
        let depth = |relative: &&Path| relative.as_os_str().len();
        let external = self
            .external_gitdirs
            .read_or_recover()
            .keys()
            .filter_map(below)
            .min_by_key(depth);
        let common = self
            .common_gitdirs
            .read_or_recover()
            .keys()
            .filter_map(below)
            .min_by_key(depth);
        external.into_iter().chain(common).min_by_key(depth)
    }

    /// Link the repository at `child`, watched or not, to every watched root
    /// above it; returns the lookups to start. The roots stay locked meanwhile,
    /// as in [`Self::remove_roots`], so a root on its way out gets no new link.
    pub(crate) fn link_to_roots_above(&self, child: &Path) -> Vec<filesystem::Lookup> {
        let guard = self.roots.lock_or_recover();
        let above = child
            .ancestors()
            .skip(1)
            .filter(|ancestor| guard.contains(*ancestor));
        self.submodule_links
            .link_to(child, above, guard.contains(child))
    }

    /// Parent repository roots whose gitlink status can change because
    /// submodule metadata at `path` changed; empty outside submodule gitdirs
    /// kept in the parent's (for one that keeps its own `.git`, see
    /// [`own_git_dir_root`]).
    /// Includes registered intermediate parents for nested submodules. External
    /// admin ownership is resolved at registration, replaced on re-arm, and
    /// removed at teardown; no git or filesystem lookup runs on this path.
    /// The owner's recursive admin watch covers `modules/` even without a
    /// registered child, including linked-worktree admin directories.
    pub(crate) fn attribute_submodule_parents(&self, path: &Path) -> Vec<PathBuf> {
        let mut parents = Vec::new();
        if let Some((super_root, modules_root)) = split_at_git_dir_modules(path)
            && owning_submodule_gitdir(path, &modules_root).is_some()
        {
            parents.push(super_root);
        }

        let guard = self.external_gitdirs.read_or_recover();
        parents.extend(guard.iter().filter_map(|(git_dir, git_root)| {
            let relative = path.strip_prefix(git_dir).ok()?;
            owning_submodule_gitdir(relative, Path::new("modules"))?;
            Some(git_root.clone())
        }));
        drop(guard);
        parents
    }
}

impl Default for WatchRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// `GPY_WATCH_WORKTREE` when set to a recognized boolean spelling; an
/// unrecognised value is ignored (and logged once), so config decides.
fn env_watch_worktree_override() -> Option<bool> {
    WATCH_WORKTREE.flag_override()
}

fn normalize_config_paths(path: &Path) -> Vec<PathBuf> {
    let mut normalized = Vec::with_capacity(2);
    let absolute = crate::paths::absolutize(path);

    if let Ok(canonical) = absolute.canonicalize() {
        normalized.push(canonical);
    }

    if !normalized.iter().any(|candidate| candidate == &absolute) {
        normalized.push(absolute);
    }

    normalized
}

/// Maps a canonical external git directory (submodule or linked worktree) to its
/// working root. Recorded at registration because the gitdir name need not match
/// the working path, so it cannot be derived from event paths.
type ExternalGitDirs = std::collections::HashMap<PathBuf, PathBuf>;

/// Whether `relative` (a path inside a git directory) names metadata whose
/// change should refresh the prompt.
pub(super) fn is_git_significant_relative(relative: &Path) -> bool {
    // `refs/tags/` is excluded: no segment displays tags.
    if relative.starts_with("refs/heads")
        || relative.starts_with("refs/remotes")
        || relative == Path::new("refs/stash")
    {
        return true;
    }
    // Per-repo `.gitignore` equivalent.
    if relative == Path::new("info/exclude") {
        return true;
    }
    // Rebase operation dirs plus only the files the status readers use; the
    // whole subtree is rewritten on every step (`git am` once per patch).
    // `git-rebase-todo` matters because `--edit-todo` changes the step total.
    if relative == Path::new("rebase-merge")
        || relative == Path::new("rebase-merge/msgnum")
        || relative == Path::new("rebase-merge/end")
        || relative == Path::new("rebase-merge/git-rebase-todo")
        || relative == Path::new("rebase-apply")
        || relative == Path::new("rebase-apply/applying")
    {
        return true;
    }
    // `get_repo_state` reads `sequencer/todo`; reftable repos rewrite
    // `tables.list` on every ref transaction.
    if relative == Path::new("sequencer")
        || relative == Path::new("sequencer/todo")
        || relative == Path::new("reftable/tables.list")
    {
        return true;
    }
    // Remaining significant files sit directly under the git dir.
    let is_top_level = relative.parent().is_none_or(std::path::Path::is_empty);
    if !is_top_level {
        return false;
    }
    matches!(
        relative.file_name().and_then(std::ffi::OsStr::to_str),
        Some(
            "HEAD"
                | "index"
                | "config"
                | "MERGE_HEAD"
                | "REBASE_HEAD"
                | "CHERRY_PICK_HEAD"
                | "REVERT_HEAD"
                | "BISECT_LOG"
                | "ORIG_HEAD"
                | "packed-refs"
                | "FETCH_HEAD"
        )
    )
}

/// Maps a canonical common git directory to the working roots of every
/// registered linked worktree sharing it. Kept separate from
/// [`ExternalGitDirs`] so a per-worktree `HEAD` write can never fan out to
/// siblings.
type CommonGitDirs = std::collections::HashMap<PathBuf, std::collections::HashSet<PathBuf>>;

/// Whether `relative` (inside a common git directory) names state shared by all
/// worktrees: branch/remote refs, `refs/stash`, `packed-refs`, `config`,
/// `info/exclude`, and the reftable manifest. That manifest also stores
/// main-checkout refs, so replacement conservatively refreshes siblings.
/// Loose `HEAD` and `index` remain per-checkout and never fan out.
pub(super) fn is_common_gitdir_significant_relative(relative: &Path) -> bool {
    if relative.starts_with("refs/heads")
        || relative.starts_with("refs/remotes")
        || relative == Path::new("refs/stash")
        || relative == Path::new("reftable/tables.list")
        || relative == Path::new("info/exclude")
    {
        return true;
    }
    let is_top_level = relative.parent().is_none_or(std::path::Path::is_empty);
    is_top_level
        && matches!(
            relative.file_name().and_then(std::ffi::OsStr::to_str),
            Some("packed-refs" | "config")
        )
}

/// Whether `relative`, a path inside a common git directory that dropped events
/// are reported for, is or may hold what
/// [`is_common_gitdir_significant_relative`] names.
fn may_hold_shared_metadata(relative: &Path) -> bool {
    ["refs", "reftable", "info"]
        .iter()
        .any(|shared| relative.starts_with(shared))
        || is_common_gitdir_significant_relative(relative)
}

/// Split `path` at its first `.git`/`modules` pair into `(super_root,
/// modules_root)`. Only submodules produce this shape; nested repos and linked
/// worktrees (`.git/worktrees`) cannot, so the parent fan-out stays structural.
pub(super) fn split_at_git_dir_modules(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let git_index = super::component_run_position(path, ".git", &["modules"])?;
    let super_root: PathBuf = path.components().take(git_index).collect();
    let modules_root: PathBuf = path
        .components()
        .take(git_index.saturating_add(2))
        .collect();
    Some((super_root, modules_root))
}

/// The git directory of the submodule whose metadata `path` names, or `None`
/// for internal churn. Submodule names may contain `/`, so ancestors are
/// scanned deepest-first for one whose remainder is git-significant. A
/// `<gitdir>/logs` match is tolerated: reflog writes coalesce with the ref update.
fn owning_submodule_gitdir<'path>(path: &'path Path, modules_root: &Path) -> Option<&'path Path> {
    for ancestor in path.ancestors().skip(1) {
        if ancestor == modules_root || !ancestor.starts_with(modules_root) {
            return None;
        }
        if let Ok(relative) = path.strip_prefix(ancestor)
            && is_git_significant_relative(relative)
        {
            return Some(ancestor);
        }
    }
    None
}

/// The root of the repository whose own `.git` directory holds the
/// git-significant metadata at `path`. `None` elsewhere, so also below the
/// `modules` and `worktrees` of a `.git`, which belong to other roots.
pub(super) fn own_git_dir_root(path: &Path) -> Option<&Path> {
    let git_dir = path
        .ancestors()
        .find(|ancestor| ancestor.file_name() == Some(std::ffi::OsStr::new(".git")))?;
    let relative = path.strip_prefix(git_dir).ok()?;
    is_git_significant_relative(relative)
        .then(|| git_dir.parent())
        .flatten()
}

#[cfg(test)]
mod submodule_tests {
    use super::*;

    #[test]
    fn external_admin_submodule_metadata_routes_only_to_its_owner() {
        let registry = WatchRegistry::new();
        let admin = Path::new("/common/worktrees/linked");
        let owner = Path::new("/linked");
        registry.register_external_gitdir(admin, owner);
        registry.register_external_gitdir(
            Path::new("/common/worktrees/sibling"),
            Path::new("/sibling"),
        );
        for relative in [
            "modules/sub/HEAD",
            "modules/libs/sub/index",
            "modules/sub/modules/nested/refs/heads/main",
        ] {
            assert_eq!(
                registry.attribute_submodule_parents(&admin.join(relative)),
                vec![owner.to_path_buf()]
            );
        }
        for relative in [
            "HEAD",
            "index",
            "modules/sub/objects/aa/bb",
            "modules/sub/description",
            "modules/sub/refs/tags/v1",
        ] {
            assert_eq!(
                registry.attribute_submodule_parents(&admin.join(relative)),
                Vec::<PathBuf>::new()
            );
        }
        registry.unregister_external_gitdir(admin);
        assert_eq!(
            registry.attribute_submodule_parents(&admin.join("modules/sub/HEAD")),
            Vec::<PathBuf>::new()
        );
    }
}
