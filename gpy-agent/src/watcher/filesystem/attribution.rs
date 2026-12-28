//! Which repository an event path belongs to, and whether its change can alter
//! `git status` there.

use super::WatchRegistry;
use super::ignore::{EventPathVerdict, IgnoreTokenHit, path_matches_ignored_patterns};
use notify::Event;
use notify::event::{CreateKind, EventKind, MetadataKind, ModifyKind};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub(super) fn is_in_git_dir(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == OsStr::new(".git"))
}

/// Whether `path` is git metadata, not a working-tree file: it has a `.git`
/// component at or below its deepest watched root, or has one and no watched
/// root. A linked worktree checked out inside a repository's `.git`
/// (`git worktree add .git/inner`) is a working tree once it is watched; with
/// only the main checkout watched, its files stay metadata there.
///
/// The component test runs first: writes below `.git/objects` are frequent
/// and most paths have no `.git` component at all.
fn is_git_metadata_path(path: &Path, registry: &WatchRegistry) -> bool {
    is_in_git_dir(path)
        && registry
            .path_below_longest_root(path)
            .is_none_or(is_in_git_dir)
}

/// Whether `path` names an ignore file the matcher caches: a `.gitignore` or
/// a git directory's `info/exclude`.
pub(super) fn is_ignore_file(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new(".gitignore"))
        || super::super::path_ends_with_components(path, "info", "exclude")
}

/// Whether `worktree_git_repo` may accept an evidence-free `ParentGuess`.
#[derive(Clone, Copy)]
pub(super) enum RepoEvidence {
    /// Accept any attribution, including `ParentGuess`.
    AnyAttribution,
    /// Reject `ParentGuess`; used for the extra Git emission on Language/Config
    /// paths (e.g. `~/.config/gpy/config.toml` is not a repo).
    GenuineRepoOnly,
}

/// Repo root if the verdict's path passes every worktree Git-refresh filter,
/// shared so both emission arms apply identical rules. The verdict may already
/// hold the attribution and ignore result of the path.
pub(super) fn worktree_git_repo(
    event: &Event,
    worktree_enabled: bool,
    repo_evidence: RepoEvidence,
    verdict: &EventPathVerdict<'_>,
) -> Option<PathBuf> {
    let path = verdict.path();
    if !worktree_enabled {
        return None;
    }
    // `PollWatcher` reports file edits only as `Modify(Metadata(WriteTime))`, so
    // metadata must be accepted. `AccessTime` can't change `git status`; exclude it.
    if !matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(
                ModifyKind::Name(_)
                    | ModifyKind::Data(_)
                    | ModifyKind::Any
                    | ModifyKind::Metadata(
                        MetadataKind::Any
                            | MetadataKind::WriteTime
                            | MetadataKind::Permissions
                            | MetadataKind::Ownership
                            | MetadataKind::Extended
                            | MetadataKind::Other
                    )
            )
    ) {
        return None;
    }
    if is_git_metadata_path(path, verdict.registry()) {
        return None;
    }
    // Attribute first: ignore tokens are scoped relative to the repo root.
    let attribution = verdict.attribution()?;
    // Below a registered git directory whose path has no `.git` component
    // (`--separate-git-dir`, a bare `proj.git`), only a watched root is a
    // working tree; the git files that matter there are routed elsewhere.
    if attribution.trusted_root().is_none()
        && verdict
            .registry()
            .path_below_registered_gitdir(path)
            .is_some()
    {
        return None;
    }
    if matches!(repo_evidence, RepoEvidence::GenuineRepoOnly) && !attribution.is_genuine_repo() {
        return None;
    }
    // In a trusted root a directory token (`vendor/`...) defers to gitignore,
    // since committed files live there.
    match path_matches_ignored_patterns(path, attribution.trusted_root()) {
        Some(IgnoreTokenHit::Noise) => return None,
        Some(IgnoreTokenHit::Directory) if attribution.trusted_root().is_none() => return None,
        Some(IgnoreTokenHit::Directory) | None => {}
    }
    // Ignored files never show in `git status`.
    if verdict.is_gitignored() {
        return None;
    }
    Some(attribution.repo().to_path_buf())
}

/// Whether a `Create` event is a directory. `FSEvents` emits `Any`/`Other`, so stat
/// best-effort; a missed follow-up after a race is caught by reconcile.
pub(super) fn is_directory_create(kind: EventKind, path: &Path) -> bool {
    match kind {
        EventKind::Create(CreateKind::Folder) => true,
        EventKind::Create(CreateKind::Any | CreateKind::Other) => path.is_dir(),
        _ => false,
    }
}

/// Whether `event` is the poll backend's directory-mtime echo of a child change;
/// the child event carries the real change, so this one is dropped.
pub(super) fn is_poll_directory_mtime_noise(event: &Event) -> bool {
    matches!(
        event.kind,
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::WriteTime))
    ) && !event.paths.is_empty()
        && event.paths.iter().all(|path| path.is_dir())
}

/// How an event path was attributed to a repo.
pub(super) enum RepoAttribution {
    /// Under a registered watched root: a trustworthy repo boundary.
    WatchedRoot(PathBuf),
    /// Found via an ancestor `.git` walk: genuinely in a repo, but not registry-backed.
    AncestorGitDir(PathBuf),
    /// Bare parent-directory guess with no `.git` evidence.
    ParentGuess(PathBuf),
}

impl RepoAttribution {
    /// The attributed repo root.
    pub(super) fn repo(&self) -> &Path {
        match self {
            Self::WatchedRoot(root) | Self::AncestorGitDir(root) | Self::ParentGuess(root) => root,
        }
    }

    /// The attributed repo root, owned.
    pub(super) fn into_repo(self) -> PathBuf {
        match self {
            Self::WatchedRoot(root) | Self::AncestorGitDir(root) | Self::ParentGuess(root) => root,
        }
    }

    /// Root to scope ignore tokens against; only `WatchedRoot` is trusted.
    pub(super) fn trusted_root(&self) -> Option<&Path> {
        match self {
            Self::WatchedRoot(root) => Some(root.as_path()),
            Self::AncestorGitDir(_) | Self::ParentGuess(_) => None,
        }
    }

    /// Whether `path` is genuinely inside a repository.
    pub(super) const fn is_genuine_repo(&self) -> bool {
        !matches!(self, Self::ParentGuess(_))
    }
}

/// Attribute an event path to the watched repo that produced it.
///
/// Longest watched-root prefix wins (zero stats): a watched nested repo wins, while
/// an unwatched one never had its own watch, so the outer root is correct. Falls
/// back to an ancestor `.git` walk, then the parent directory.
pub(super) fn attribute_repo_detailed(
    path: &Path,
    registry: &WatchRegistry,
) -> Option<RepoAttribution> {
    if let Some(root) = registry.longest_root_prefix(path) {
        return Some(RepoAttribution::WatchedRoot(root));
    }

    if let Some(root) = crate::git::find_worktree_root(path) {
        return Some(RepoAttribution::AncestorGitDir(root));
    }

    path.parent()
        .map(Path::to_path_buf)
        .map(RepoAttribution::ParentGuess)
}

/// Attribute `path` to its repo root, discarding provenance.
pub(super) fn attribute_repo(path: &Path, registry: &WatchRegistry) -> Option<PathBuf> {
    attribute_repo_detailed(path, registry).map(RepoAttribution::into_repo)
}
