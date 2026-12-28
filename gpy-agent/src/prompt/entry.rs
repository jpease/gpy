//! The shell-side read of the instant prompt cache (`__gpy_read_instant_cache`).

use super::Dialect;
use super::link;
use super::pill::Place;
use crate::cache::InstantPromptCache;
use crate::cache::instant_prompt::{LANG_MARKER_EMPTY, LangScope};
use crate::env_config::{GIT_INSTANT_CACHE_TTL_SECONDS, LANGUAGE_CACHE_TTL_SECONDS};
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The cache variant at `place` (`git`, `git_first`, `git_last`,
/// `git_first_last`), as the agent's `position_suffix` names its files.
pub(super) fn variant_suffix(base: &str, place: Place) -> String {
    let mut suffix = base.to_owned();
    if place.is_first {
        suffix.push_str("_first");
    }
    if place.is_last {
        suffix.push_str("_last");
    }
    suffix
}

/// What the instant cache says about a project's language segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Presence {
    /// Never answered: the agent has no entry here yet.
    Unknown,
    /// Answered with nothing to draw; `stale` past the shell-side TTL.
    Absent { stale: bool },
    /// Entries to draw; `stale` past the shell-side TTL.
    Present { stale: bool },
}

impl Presence {
    /// Whether the answer is missing or old enough to ask for again.
    pub(super) const fn is_due(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Absent { stale: true } | Self::Present { stale: true }
        )
    }
}

/// Whether the agent's language entries under `key` for the readers in
/// `scope` draw anything, from the presence marker the agent writes with
/// them: one small read, whichever positions and `prev_bg` contexts exist.
/// A marker saying [`LANG_MARKER_EMPTY`] is "nothing to draw"; any other,
/// the empty file of an older agent included, is "present". Its mtime is
/// the answer's age.
pub(super) fn language_presence(key: &Path, scope: &LangScope, dialect: Dialect) -> Presence {
    let Some(marker) =
        InstantPromptCache::lang_marker_for_dir(key, scope, dialect.prompt_dialect())
            .ok()
            .and_then(|path| std::fs::File::open(path).ok())
    else {
        return Presence::Unknown;
    };
    let Some(modified) = marker
        .metadata()
        .ok()
        .filter(std::fs::Metadata::is_file)
        .map(|metadata| metadata.modified().ok())
    else {
        return Presence::Unknown;
    };
    let stale = modified.is_some_and(|at| is_stale(at, LANGUAGE_CACHE_TTL_SECONDS.count()));
    // Capped: no body that means anything is longer.
    let mut body = String::new();
    let _ = marker.take(MARKER_READ_CAP).read_to_string(&mut body);
    if body == LANG_MARKER_EMPTY {
        Presence::Absent { stale }
    } else {
        Presence::Present { stale }
    }
}

/// Bytes read of a presence marker.
const MARKER_READ_CAP: u64 = 16;

/// Whether a file modified at `modified` is older than `ttl_seconds`, or
/// stamped in the future.
fn is_stale(modified: std::time::SystemTime, ttl_seconds: u64) -> bool {
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .is_ok_and(|at| {
            !link::is_recent(
                at.as_secs().into(),
                link::now_secs().into(),
                ttl_seconds.into(),
            )
        })
}

/// One instant-cache read (`__gpy_read_instant_cache`).
pub(super) struct Entry {
    pub(super) text: String,
    /// Older than the shell-side TTL, or stamped in the future.
    pub(super) stale: bool,
    /// Served from the `.none` file for a request with a real `prev_bg`.
    pub(super) variant: bool,
}

/// Read the entry for `suffix` under `key` as rendered for the readers in
/// `scope` (the default for git), falling back to `.none`.
pub(super) fn read_entry(
    key: &Path,
    suffix: &str,
    prev_bg: &str,
    base: &str,
    scope: &LangScope,
    shell: Dialect,
) -> Option<Entry> {
    let dialect = shell.prompt_dialect();
    let exact = InstantPromptCache::scoped_file_for_dir(
        key,
        suffix,
        (!prev_bg.is_empty()).then_some(prev_bg),
        scope,
        dialect,
    )
    .ok()?;
    // One open per candidate: the handle gives the age and the text.
    let open = |path: PathBuf| {
        let file = std::fs::File::open(path).ok()?;
        let metadata = file.metadata().ok().filter(std::fs::Metadata::is_file)?;
        Some((file, metadata))
    };
    let ((mut file, metadata), variant) = match open(exact) {
        Some(opened) => (opened, false),
        None if prev_bg.is_empty() => return None,
        None => (
            open(InstantPromptCache::scoped_file_for_dir(key, suffix, None, scope, dialect).ok()?)?,
            true,
        ),
    };
    let ttl = if base == "git" {
        GIT_INSTANT_CACHE_TTL_SECONDS.count()
    } else {
        LANGUAGE_CACHE_TTL_SECONDS.count()
    };
    let stale = metadata
        .modified()
        .is_ok_and(|modified| is_stale(modified, ttl));
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(Entry {
        text: text.trim_end_matches('\n').to_owned(),
        stale,
        variant,
    })
}
