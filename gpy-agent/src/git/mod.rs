//! Git repository operations and status detection.
//!
//! Path terms: `path` is untrusted IPC input, `repo_path` is validated,
//! `git_root` is the canonical repo root, `git_dir` is the `.git` directory.

/// Caching layer for git operations
pub mod cache;
pub(crate) mod incremental;
/// Native git subprocess backend implementation
pub mod native;
/// High-level git status detection
pub mod status;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Walk up from `path` to the canonical directory containing a `.git` entry
/// (directory or pointer file). One stat per level; no bare repos, no
/// absolutizing (see [`find_repo_root`]).
#[must_use]
pub fn find_worktree_root(path: &Path) -> Option<PathBuf> {
    let mut current = path;
    loop {
        let git_dir = current.join(".git");
        if git_dir.exists() {
            return fs::canonicalize(current)
                .ok()
                .or_else(|| Some(current.to_path_buf()));
        }
        current = current.parent()?;
    }
}

/// Whether `path` is a bare repository (`HEAD`/`objects`/`refs`/`config`, no `.git`).
fn is_bare_repo_dir(path: &Path) -> bool {
    path.join("HEAD").is_file()
        && path.join("objects").is_dir()
        && path.join("refs").is_dir()
        && path.join("config").is_file()
}

/// Walk up recognizing bare repos, absolutizing relative paths and starting
/// from a file's parent. Costlier than [`find_worktree_root`]; used as its fallback.
fn find_repo_root_bare_and_relative_aware(path: &Path) -> Option<PathBuf> {
    let mut current = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .ok()
            .map_or_else(|| path.to_path_buf(), |cwd| cwd.join(path))
    };

    if current.is_file() {
        current.pop();
    }

    loop {
        if current.join(".git").exists() || is_bare_repo_dir(&current) {
            return fs::canonicalize(&current).ok().or(Some(current));
        }
        if !current.pop() {
            break;
        }
    }
    None
}

/// Find the repository root containing `path`: the cheap `.git` walk, then a
/// fallback that also recognizes bare repos and relative paths.
///
/// The watcher deliberately uses the cheap walk to exclude bare repos.
#[must_use]
pub fn find_repo_root(path: &Path) -> Option<PathBuf> {
    find_worktree_root(path).or_else(|| find_repo_root_bare_and_relative_aware(path))
}

/// Whether canonical `root`, once resolved as a repository root, still is one:
/// it holds a `.git` entry (one stat) or is a bare repository. A stat that
/// fails for another reason (permissions, a stalled mount) proves nothing, so
/// the scan that follows decides.
#[must_use]
pub(crate) fn is_repo_root(root: &Path) -> bool {
    root.join(".git").try_exists().unwrap_or(true) || is_bare_repo_dir(root)
}

/// Resolve `target` against `base` unless absolute. No filesystem access.
#[must_use]
pub(crate) fn resolve_relative_to(base: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    }
}

/// Extract the target of a `gitdir:` line; `None` if missing or empty.
#[must_use]
pub(crate) fn gitdir_pointer_target(contents: &str) -> Option<&str> {
    let target = contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)?;
    if target.is_empty() {
        None
    } else {
        Some(target)
    }
}

/// Read cap for single-line pointer files (`.git` and `commondir`).
pub(crate) const POINTER_READ_CAP: usize = 4_096;

/// The git directory of `repo_root`: `<root>/.git`, or the target of its
/// `gitdir:` pointer file (worktrees, submodules). Not canonicalized; `None`
/// when there is no `.git` or the pointer is unreadable or malformed.
#[must_use]
pub(crate) fn resolve_gitdir(repo_root: &Path) -> Option<PathBuf> {
    let git_entry = repo_root.join(".git");
    if git_entry.is_dir() {
        return Some(git_entry);
    }
    if git_entry.is_file() {
        let contents = crate::fs_util::read_small_file(&git_entry, POINTER_READ_CAP).ok()?;
        return parse_gitdir_link(&contents, repo_root);
    }
    None
}

/// Resolve `gitdir:` pointer contents against `base`, without canonicalizing.
#[must_use]
pub(crate) fn parse_gitdir_link(content: &str, base: &Path) -> Option<PathBuf> {
    let target = Path::new(gitdir_pointer_target(content)?);
    Some(resolve_relative_to(base, target))
}

/// Common git directory of a linked worktree; `None` for ordinary repos and
/// submodules (no `commondir` pointer).
pub(crate) fn resolve_common_dir(git_dir: &Path) -> Option<PathBuf> {
    let common = crate::fs_util::read_small_file(&git_dir.join("commondir"), POINTER_READ_CAP)
        .ok()
        .and_then(|contents| join_commondir_pointer(git_dir, &contents))
        .or_else(|| common_dir_from_worktrees_layout(git_dir))?;
    (common != git_dir).then_some(common)
}

/// Parse `commondir` contents, joining relative paths onto `git_dir`.
#[must_use]
pub(crate) fn parse_commondir_pointer(git_dir: &Path, contents: &str) -> Option<PathBuf> {
    let target = Path::new(contents.trim());
    if target.is_empty() {
        return None;
    }
    Some(resolve_relative_to(git_dir, target))
}

/// Resolve a `commondir` pointer (typically `../..`) to a canonical path.
fn join_commondir_pointer(git_dir: &Path, contents: &str) -> Option<PathBuf> {
    let resolved = parse_commondir_pointer(git_dir, contents)?;
    fs::canonicalize(&resolved).ok()
}

/// Fallback when `commondir` is unreadable: git's (unpromised) layout is
/// `<common>/worktrees/<name>`. The `gitdir` backlink distinguishes a linked
/// worktree's admin directory from an ordinary repository named `worktrees`.
fn common_dir_from_worktrees_layout(git_dir: &Path) -> Option<PathBuf> {
    if !git_dir.join("gitdir").is_file() {
        return None;
    }
    let parent = git_dir.parent()?;
    if parent.file_name()? != "worktrees" {
        return None;
    }
    fs::canonicalize(parent.parent()?).ok()
}

/// The common dir of the worktree at `root`, after checking that its git
/// directories are safe to watch: `.git` files, `.git` symlinks and
/// `commondir` pointers come from the repository and can name any directory.
/// Both paths must be canonical. A real `<root>/.git` that points nowhere else
/// is always safe. `Ok(None)` when `git_dir` is its own common dir.
///
/// # Errors
/// Returns the directory that must not be watched: `/`, the home directory or
/// an ancestor of it, an ancestor of `root` (other than the bare repository a
/// linked worktree is nested in), or one that is no git directory.
pub(crate) fn watchable_common_dir(
    root: &Path,
    git_dir: &Path,
) -> std::result::Result<Option<PathBuf>, PathBuf> {
    let common = resolve_common_dir(git_dir);
    if common.is_none() && git_dir == root.join(".git") {
        return Ok(None);
    }

    let home = crate::paths::home_path().map(|home| fs::canonicalize(&home).unwrap_or(home));
    let covers_home_or_root = |dir: &Path| {
        dir.parent().is_none()
            || home
                .as_deref()
                .is_some_and(|user_home| user_home.starts_with(dir))
    };
    let above_root = |dir: &Path| dir != root && root.starts_with(dir);

    // `symlink_metadata`: an old-style symlink HEAD may point at an unborn ref.
    if covers_home_or_root(git_dir)
        || above_root(git_dir)
        || fs::symlink_metadata(git_dir.join("HEAD")).is_err()
    {
        return Err(git_dir.to_path_buf());
    }

    let shared = common.as_deref().unwrap_or(git_dir);
    // `git worktree add` inside a bare repository nests the worktree in it.
    let nested_in_common = git_dir.parent() == Some(shared.join("worktrees").as_path());
    if covers_home_or_root(shared)
        || (!nested_in_common && above_root(shared))
        || fs::symlink_metadata(shared.join("HEAD")).is_err()
        || !shared.join("objects").is_dir()
        || !shared.join("refs").is_dir()
    {
        return Err(shared.to_path_buf());
    }

    Ok(common)
}

/// High-level repository states used for prompt rendering and IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepositoryState {
    /// Repository has no pending worktree or index changes.
    Clean,
    /// Repository has pending index or worktree changes.
    Dirty,
    /// Repository has merge conflicts.
    Conflicts,
    /// Repository is in the middle of a merge operation.
    Merging,
    /// Repository is in the middle of a rebase operation.
    Rebasing,
    /// Repository is in the middle of a cherry-pick operation.
    CherryPicking,
    /// Repository is in the middle of a revert operation.
    Reverting,
    /// Repository is in the middle of a bisect operation.
    Bisecting,
    /// Repository is applying patches (e.g., `git am`).
    Applying,
}

impl RepositoryState {
    /// Human-readable representation used in prompts and IPC messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Dirty => "dirty",
            Self::Conflicts => "conflicts",
            Self::Merging => "merging",
            Self::Rebasing => "rebasing",
            Self::CherryPicking => "cherry-picking",
            Self::Reverting => "reverting",
            Self::Bisecting => "bisecting",
            Self::Applying => "applying",
        }
    }

    /// `Some(self)` for in-progress operations an incremental update must
    /// preserve; `None` for states re-derived from counts.
    #[must_use]
    pub(crate) const fn as_preserved_special_state(self) -> Option<Self> {
        match self {
            Self::Clean | Self::Dirty | Self::Conflicts => None,
            special => Some(special),
        }
    }
}

/// Git repository status information
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent status facts (detached, stale_error, ...) reported one by one"
)]
pub struct RepositoryStatus {
    /// Current branch name
    pub branch: String,
    /// Commits ahead of upstream
    pub ahead: u32,
    /// Commits behind upstream
    pub behind: u32,
    /// Whether the ahead count was capped by configuration
    #[serde(default)]
    pub ahead_capped: bool,
    /// Whether the behind count was capped by configuration
    #[serde(default)]
    pub behind_capped: bool,
    /// Staged files count
    pub staged: u32,
    /// Unstaged files count
    pub unstaged: u32,
    /// Untracked files count
    pub untracked: u32,
    /// Conflicted files count
    pub conflicts: u32,
    /// Repository state (clean, merging, rebasing, etc.)
    pub state: RepositoryState,
    /// Number of stashed changesets
    #[serde(default)]
    pub stash_count: u32,
    /// Whether HEAD is detached (not on a branch)
    #[serde(default)]
    pub detached: bool,
    /// Step/total progress for an interactive rebase, when one is in progress
    #[serde(default)]
    pub rebase_progress: Option<RebaseProgress>,
    /// The last status query for this repository failed, so the upstream
    /// counts are unknown and render as `↑?`. Omitted from the wire when
    /// false; an absent field reads as false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale_error: bool,
}

/// `skip_serializing_if` predicate that keeps a false flag off the wire.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes the field by reference"
)]
const fn is_false(value: &bool) -> bool {
    !*value
}

/// Step/total progress for an interactive rebase (`git rebase -i`).
///
/// Only interactive rebases (`.git/rebase-merge`) report progress. `total` is
/// `msgnum` plus remaining `git-rebase-todo` steps, since git never rewrites
/// `end` on `--edit-todo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebaseProgress {
    /// Current step in the rebase sequence (1-indexed)
    pub step: u32,
    /// Total number of steps in the rebase sequence
    pub total: u32,
}

/// Status of a single file
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "represents atomic boolean states for file changes"
)]
pub struct FileStatus {
    /// File has staged changes
    pub staged: bool,
    /// File has unstaged changes
    pub unstaged: bool,
    /// File is untracked
    pub untracked: bool,
    /// File has merge conflicts
    pub conflicted: bool,
    /// File is unstaged and marked with `git add -N`, the only kind git reports
    /// as added, renamed or copied in the worktree
    pub intent_to_add: bool,
}

impl FileStatus {
    /// Check if the file status is effectively clean (no changes)
    #[must_use]
    pub const fn is_clean(self) -> bool {
        !self.staged && !self.unstaged && !self.untracked && !self.conflicted
    }
}

/// A full status scan: the summary plus the per-file statuses behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteStatus {
    /// The summarized repository status.
    pub status: RepositoryStatus,
    /// Per-file statuses the summary was aggregated from.
    pub files: HashMap<PathBuf, FileStatus>,
    /// Commit id of `HEAD`; `None` for an unborn branch.
    pub head: Option<String>,
    /// The upstream the branch tracks (`origin/main`), if it has one.
    pub upstream: Option<String>,
}

/// An incremental scan of named paths: their statuses and the
/// `core.ignorecase` rule the scan matched them under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathspecScan {
    /// Statuses of the named paths that are not clean.
    pub files: HashMap<PathBuf, FileStatus>,
    /// Whether the pathspecs matched case-insensitively; the caller merges
    /// the result under the same rule.
    pub ignore_case: bool,
}

impl RepositoryStatus {
    /// Zero the ahead/behind counts and their capped flags.
    /// Used when `git.show_upstream` is disabled.
    #[must_use]
    pub const fn without_upstream(mut self) -> Self {
        self.ahead = 0;
        self.behind = 0;
        self.ahead_capped = false;
        self.behind_capped = false;
        self.stale_error = false;
        self
    }
}

/// Derived aggregate counts for a collection of file statuses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StatusAggregate {
    /// Staged files count
    pub staged: u32,
    /// Unstaged files count
    pub unstaged: u32,
    /// Untracked files count
    pub untracked: u32,
    /// Conflicted files count
    pub conflicts: u32,
}

impl StatusAggregate {
    /// Build aggregate counts from file-level status values.
    #[must_use]
    pub(crate) fn from_file_statuses<'a>(
        statuses: impl IntoIterator<Item = &'a FileStatus>,
    ) -> Self {
        statuses
            .into_iter()
            .fold(Self::default(), |aggregate, status| {
                aggregate.including(*status)
            })
    }

    #[must_use]
    fn including(self, status: FileStatus) -> Self {
        Self {
            staged: self.staged.saturating_add(u32::from(status.staged)),
            unstaged: self.unstaged.saturating_add(u32::from(status.unstaged)),
            untracked: self.untracked.saturating_add(u32::from(status.untracked)),
            conflicts: self.conflicts.saturating_add(u32::from(status.conflicted)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_directory_requires_a_worktree_pointer() {
        let dir = tempfile::TempDir::new().expect("temp directory");
        let ordinary = dir.path().join("worktrees/.git");
        fs::create_dir_all(&ordinary).expect("ordinary git directory");
        assert_eq!(resolve_common_dir(&ordinary), None);

        let bare_common = dir.path().join("main.git");
        let linked = bare_common.join("worktrees/wt");
        fs::create_dir_all(&linked).expect("linked admin directory");
        fs::write(linked.join("gitdir"), "/unused/.git\n").expect("gitdir pointer");
        assert_eq!(
            resolve_common_dir(&linked),
            Some(fs::canonicalize(&bare_common).expect("canonical common directory"))
        );

        let nested = ordinary.join("worktrees/wt");
        fs::create_dir_all(&nested).expect("nested admin directory");
        fs::write(nested.join("gitdir"), "/unused/.git\n").expect("gitdir pointer");
        fs::write(nested.join("commondir"), "../..\n").expect("commondir pointer");
        assert_eq!(
            resolve_common_dir(&nested),
            Some(fs::canonicalize(&ordinary).expect("canonical ordinary directory"))
        );
    }

    /// Payloads from older agents without stash/detached/rebase-progress
    /// fields must still deserialize with defaults.
    #[test]
    fn repository_status_new_fields_default_to_zero_false_none() {
        let json = r#"{
            "branch": "main",
            "ahead": 0,
            "behind": 0,
            "staged": 0,
            "unstaged": 0,
            "untracked": 0,
            "conflicts": 0,
            "state": "clean"
        }"#;

        let status: RepositoryStatus =
            serde_json::from_str(json).expect("old-shape payload should still deserialize");

        assert_eq!(status.stash_count, 0);
        assert!(!status.detached);
        assert!(status.rebase_progress.is_none());
    }

    #[test]
    fn gitdir_pointer_target_extracts_path_after_colon() {
        assert_eq!(
            gitdir_pointer_target("gitdir: /abs/path\n"),
            Some("/abs/path")
        );
    }

    #[test]
    fn gitdir_pointer_target_tolerates_no_space_after_colon() {
        assert_eq!(gitdir_pointer_target("gitdir:../foo\n"), Some("../foo"));
    }

    #[test]
    fn gitdir_pointer_target_tolerates_extra_surrounding_whitespace() {
        assert_eq!(
            gitdir_pointer_target("   gitdir:    /abs/path   \n"),
            Some("/abs/path")
        );
    }

    #[test]
    fn gitdir_pointer_target_returns_none_without_gitdir_line() {
        assert_eq!(gitdir_pointer_target("not a pointer file\n"), None);
    }

    #[test]
    fn gitdir_pointer_target_returns_none_for_empty_target() {
        assert_eq!(gitdir_pointer_target("gitdir:\n"), None);
        assert_eq!(gitdir_pointer_target("gitdir:    \n"), None);
    }

    #[test]
    fn gitdir_pointer_target_returns_none_for_empty_contents() {
        assert_eq!(gitdir_pointer_target(""), None);
    }

    #[test]
    fn gitdir_pointer_target_finds_the_line_among_others() {
        assert_eq!(
            gitdir_pointer_target("# a comment\n\ngitdir: /abs/path\ntrailing\n"),
            Some("/abs/path")
        );
    }

    #[test]
    fn parse_gitdir_link_joins_relative_target_against_base() {
        assert_eq!(
            parse_gitdir_link("gitdir: ../../.git/worktrees/foo\n", Path::new("/repo/sub")),
            Some(PathBuf::from("/repo/sub/../../.git/worktrees/foo"))
        );
    }

    #[test]
    fn parse_gitdir_link_passes_through_absolute_target() {
        assert_eq!(
            parse_gitdir_link("gitdir: /abs/worktree\n", Path::new("/repo")),
            Some(PathBuf::from("/abs/worktree"))
        );
    }

    #[test]
    fn parse_gitdir_link_returns_none_without_gitdir_line() {
        assert_eq!(
            parse_gitdir_link("ref: refs/heads/main\n", Path::new("/repo")),
            None
        );
    }

    /// The composed [`find_repo_root`] must reach its bare-repo fallback.
    ///
    /// The cheap walk cannot see bare repos, so this pins the fallback wiring.
    #[test]
    fn find_repo_root_falls_back_to_bare_repo_detection_when_fast_walk_finds_nothing() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let bare = temp.path().join("bare.git");
        fs::create_dir_all(bare.join("objects")).expect("objects dir");
        fs::create_dir_all(bare.join("refs")).expect("refs dir");
        fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD file");
        fs::write(bare.join("config"), "[core]\n\tbare = true\n").expect("config file");

        // Otherwise an ancestor repo would make this test vacuous.
        assert_eq!(
            find_worktree_root(&bare),
            None,
            "temp dir must not sit inside a repository for this test to mean anything"
        );

        let found = find_repo_root(&bare).expect("composed finder should detect the bare repo");
        assert_eq!(
            found,
            fs::canonicalize(&bare).unwrap_or(bare),
            "should resolve to the bare repo directory itself"
        );
    }
}
