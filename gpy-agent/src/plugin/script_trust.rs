//! Reuse of script trust answers within one pass.
//!
//! Discovery applies the same ownership, mode and ACL checks to every plugin,
//! and plugins under one root share every directory above it. A [`TrustMemo`]
//! lives for one pass (one discovery, one manifest load, one export of the
//! enabled script segments or one script resolution) and remembers which
//! canonical paths passed which check, so each
//! is inspected once per pass. Only complete walks are remembered: a script is
//! trusted through the whole chain from it up to `/`, so the paths a walk
//! passes are kept only when the walk reaches `/` without a failure. A path
//! that fails, and every path below it in that walk, is inspected again for
//! the next plugin, which then reports the failure under its own name.
//! Nothing outlives the pass, so the next one (the export that follows
//! discovery, or the next prompt) sees the file system afresh.

use super::script::check_owned_and_not_shared_as;
use super::script_ancestry::check_ancestor_not_replaceable;
use crate::{Error, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What one pass over the script trust checks has established so far.
#[derive(Default)]
pub(crate) struct TrustMemo {
    /// The plugin root resolved last. A pass finishes one plugin before the
    /// next, so one slot serves every lookup for a plugin.
    root: Option<ResolvedRoot>,
    /// The checks passed so far.
    passed: PassedChecks,
}

/// A plugin root as the pass names it, with what it resolves to.
struct ResolvedRoot {
    /// The root as given.
    given: PathBuf,
    /// Its canonical form.
    canonical: PathBuf,
}

impl TrustMemo {
    /// The canonical form of `root`, resolved once while consecutive calls
    /// name the same root, with the checks for the paths beneath and above it.
    ///
    /// # Errors
    /// Returns an error naming `root` if it cannot be resolved.
    pub(super) fn for_root(&mut self, root: &Path) -> Result<(&Path, &mut PassedChecks)> {
        let resolved = match self.root.take() {
            Some(known) if known.given == root => known,
            _ => ResolvedRoot {
                canonical: root.canonicalize().map_err(|e| {
                    Error::invalid(format!(
                        "Cannot resolve plugin root {}: {e}",
                        root.display()
                    ))
                })?,
                given: root.to_path_buf(),
            },
        };
        let entered = self.root.insert(resolved);
        Ok((entered.canonical.as_path(), &mut self.passed))
    }

    /// The canonical form of `root`, as [`Self::for_root`] resolves it.
    ///
    /// # Errors
    /// Returns an error naming `root` if it cannot be resolved.
    #[cfg(unix)]
    pub(crate) fn canonical_root(&mut self, root: &Path) -> Result<&Path> {
        self.for_root(root).map(|(canonical, _checks)| canonical)
    }
}

/// The canonical paths that passed each trust check in this pass, and the
/// user those checks compare against. The two checks differ (a sticky
/// world-writable directory may sit above a plugin root but not inside one),
/// so a pass under one never stands for the other.
///
/// Only complete walks are remembered: [`Self::script_and_ancestors`] adds
/// the paths it passed when it reached `/` without a failure, and adds
/// nothing when it stopped at one. Failures are never held.
#[derive(Default)]
pub(super) struct PassedChecks {
    /// Paths that passed [`check_owned_and_not_shared_as`].
    owned: HashSet<PathBuf>,
    /// Directories that passed [`check_ancestor_not_replaceable`].
    ancestors: HashSet<PathBuf>,
    /// The current user, looked up when a check first needs the name.
    identity: Identity,
}

impl PassedChecks {
    /// Apply [`check_owned_and_not_shared_as`] to the canonical `path`, unless
    /// it passed earlier in this pass.
    ///
    /// A pass is recorded at once. This check is the whole question asked
    /// about `path`: its answer depends on that path's owner, mode and ACL and
    /// on no other path, so unlike a step of a walk it cannot be left standing
    /// by a failure found later.
    ///
    /// # Errors
    /// As [`check_owned_and_not_shared_as`].
    pub(super) fn owned_and_not_shared(&mut self, path: &Path) -> Result<()> {
        if !self.owned.contains(path) {
            check_owned_and_not_shared_as(path, &self.identity)?;
            self.owned.insert(path.to_path_buf());
        }
        Ok(())
    }

    /// Check a resolved script and everything above it up to `/`: the script
    /// and each directory down to `canonical_root` must be owned and not
    /// shared, and each directory above the root must not let another user
    /// replace it.
    ///
    /// A path held from an earlier complete walk (or single check) is not
    /// inspected again. The paths this walk inspects are remembered only when
    /// it reaches `/`: a walk that fails records nothing, so the next walk
    /// over the same paths inspects each of them again.
    ///
    /// # Errors
    /// Returns the error of the first path, from the script upwards, that
    /// fails its check.
    pub(super) fn script_and_ancestors(
        &mut self,
        canonical: &Path,
        canonical_root: &Path,
    ) -> Result<()> {
        let mut newly_owned = Vec::new();
        let mut newly_above = Vec::new();
        let mut checked = canonical;
        loop {
            if checked.starts_with(canonical_root) {
                if !self.owned.contains(checked) {
                    check_owned_and_not_shared_as(checked, &self.identity)?;
                    newly_owned.push(checked);
                }
            } else if !self.ancestors.contains(checked) {
                check_ancestor_not_replaceable(checked, &self.identity)?;
                newly_above.push(checked);
            }
            let Some(parent) = checked.parent() else {
                break;
            };
            checked = parent;
        }
        self.owned
            .extend(newly_owned.into_iter().map(Path::to_path_buf));
        self.ancestors
            .extend(newly_above.into_iter().map(Path::to_path_buf));
        Ok(())
    }
}

/// The current user as the trust checks see them. The user and group
/// databases are asked only when a check needs a name (an ACL entry that
/// names a user, a group-writable directory above a plugin root), and then
/// once for the pass that holds this value.
#[cfg(unix)]
#[derive(Default)]
pub(super) struct Identity {
    /// Login name of the real uid; `None` inside once the user database was
    /// asked and holds no record for it.
    name: std::cell::OnceCell<Option<String>>,
    /// Whether the primary group is private to the user.
    primary_group_private: std::cell::OnceCell<bool>,
}

#[cfg(unix)]
impl Identity {
    /// Login name of the process's real uid, or `None` when the user database
    /// has no record for it.
    pub(super) fn user_name(&self) -> Option<&str> {
        self.name
            .get_or_init(|| {
                nix::unistd::User::from_uid(nix::unistd::getuid())
                    .ok()
                    .flatten()
                    .map(|user| user.name)
            })
            .as_deref()
    }

    /// Whether the process's primary group is named like the user (a
    /// user-private group) and has no member other than the user or root. A
    /// shared group such as macOS `staff` is never private, because the
    /// directory service does not list every member in it.
    pub(super) fn primary_group_is_private(&self) -> bool {
        *self.primary_group_private.get_or_init(|| {
            let Some(user) = self.user_name() else {
                return false;
            };
            let Ok(Some(group)) = nix::unistd::Group::from_gid(nix::unistd::getgid()) else {
                return false;
            };
            group.name == user
                && group
                    .mem
                    .iter()
                    .all(|member| member == user || member == "root")
        })
    }
}

/// Windows builds the CLI only and runs no script segments: its checks
/// compare against no one.
#[cfg(not(unix))]
#[derive(Default)]
pub(super) struct Identity;
