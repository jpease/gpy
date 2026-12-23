//! Whether the directory at a path is still the one a watch was armed on.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Device, inode and birth time (`None` where the filesystem records none);
/// `None` where no portable inode exists or the path cannot be read. The birth
/// time matters because Linux hands a just-freed inode number to the next
/// directory created.
pub type DirIdentity = Option<(u64, u64, Option<SystemTime>)>;

/// The identity of the directory at `path` now.
#[cfg(unix)]
pub fn dir_identity(path: &Path) -> DirIdentity {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.created().ok()))
}

/// The identity of the directory at `path` now.
#[cfg(not(unix))]
pub const fn dir_identity(_path: &Path) -> DirIdentity {
    None
}

/// Whether `old` and `new` are different directories. Anything unknown, an
/// identity or a birth time, counts as unchanged.
pub fn identity_changed(old: DirIdentity, new: DirIdentity) -> bool {
    let (Some((old_dev, old_ino, old_birth)), Some((new_dev, new_ino, new_birth))) = (old, new)
    else {
        return false;
    };
    (old_dev, old_ino) != (new_dev, new_ino)
        || old_birth
            .zip(new_birth)
            .is_some_and(|(before, now)| before != now)
}

/// A directory as it was when its watch was armed.
#[derive(Debug, Clone)]
pub struct DirState {
    /// Every link resolved: the path to watch, so that releasing the watch
    /// still names it after a link moved.
    pub canonical: PathBuf,
    identity: DirIdentity,
}

impl DirState {
    /// The directory `path` leads to now; `None` when there is none.
    pub fn read(path: &Path) -> Option<Self> {
        let canonical = std::fs::canonicalize(path).ok()?;
        canonical.is_dir().then(|| Self {
            identity: dir_identity(&canonical),
            canonical,
        })
    }

    /// Whether `now` is another directory than `armed`, or one of them is missing.
    pub fn moved(armed: Option<&Self>, now: Option<&Self>) -> bool {
        match (armed, now) {
            (Some(old), Some(new)) => {
                old.canonical != new.canonical || identity_changed(old.identity, new.identity)
            }
            (None, None) => false,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{dir_identity, identity_changed};
    use std::time::{Duration, SystemTime};

    /// A reused inode is told apart by its birth time; an unknown birth time
    /// or identity is never a change.
    #[test]
    fn identity_changes_only_on_known_differences() {
        let born = SystemTime::UNIX_EPOCH;
        let later = born + Duration::from_nanos(100);
        let old = Some((1, 2, Some(born)));

        assert!(!identity_changed(old, old));
        assert!(identity_changed(old, Some((1, 2, Some(later)))));
        assert!(identity_changed(old, Some((1, 3, Some(born)))));
        assert!(identity_changed(old, Some((9, 2, None))));
        assert!(!identity_changed(old, Some((1, 2, None))));
        assert!(!identity_changed(Some((1, 2, None)), old));
        assert!(!identity_changed(old, None));
        assert!(!identity_changed(None, old));
    }

    /// Creating entries changes a directory's ctime and mtime, not its identity.
    #[test]
    fn new_entries_keep_the_identity() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let before = dir_identity(dir.path());
        std::fs::write(dir.path().join("entry"), "x").expect("write entry");
        assert_eq!(dir_identity(dir.path()), before);
    }
}
