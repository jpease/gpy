//! In-memory cache for directory language detection results.

use crate::cache::bounded::{DETECTION_CACHE_CAPACITY, evict_to_capacity};
use crate::language::detector::DetectedLanguage;
use crate::sync_ext::RwLockExt;
use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

/// Minimum age before a cached language entry is re-detected.
pub(crate) const LANGUAGE_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

/// Age past which an entry is re-detected although neither its git-status
/// signature nor `HEAD` moved, when its working tree changed since the
/// detection or nothing reports such changes: files added inside an
/// already-untracked directory move no status count.
pub(crate) const LANGUAGE_SIGNATURE_MAX_AGE: Duration = Duration::from_mins(5);

/// Age past which an entry is re-detected although its watched working tree
/// reported no change at all. It bounds how long a change the watcher never
/// delivered can go unnoticed.
pub(crate) const LANGUAGE_QUIET_MAX_AGE: Duration = Duration::from_hours(1);

/// What has been reported about a repository's content: its `HEAD` commit and
/// how many times its working tree changed. Two equal stamps mean nothing
/// was reported in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ContentStamp {
    /// Hash of the `HEAD` commit the last status scan saw; `None` before the
    /// first scan.
    head: Option<u64>,
    /// Working-tree change reports so far.
    worktree_changes: u64,
}

/// The reports for one repository.
struct RepoMarks {
    stamp: ContentStamp,
    /// Last report; eviction recency.
    touched: Instant,
}

struct DetectionEntry {
    languages: Vec<DetectedLanguage>,
    last_refresh: Instant,
    signature: Option<u64>,
    /// The repository's stamp when this detection's walk started.
    seen: ContentStamp,
    /// The store that made it ([`Detection`]).
    stored: u64,
}

/// Languages the cache stored for a directory, numbered by the store that
/// made them, so whoever renders them can tell whether the cache still holds
/// them ([`DetectionCache::holds`]) or a later store replaced them. The
/// default is a detection the cache never stored, so never holds.
#[derive(Debug, Clone, Default)]
pub struct Detection {
    /// The detected languages.
    pub languages: Vec<DetectedLanguage>,
    /// The store that made it: unique among the cache's stores, which count
    /// from 1; 0 for the default.
    stored: u64,
    /// When it was stored; `None` for the default.
    stored_at: Option<Instant>,
}

impl Detection {
    /// Time since it was stored; `None` if it never was.
    #[must_use]
    pub fn age(&self) -> Option<Duration> {
        self.stored_at.map(|at| at.elapsed())
    }

    /// When it was stored, as a file time; `None` if it never was.
    #[must_use]
    pub(crate) fn as_of(&self) -> Option<SystemTime> {
        SystemTime::now().checked_sub(self.age()?)
    }
}

impl DetectionEntry {
    /// The detection held.
    fn detection(&self) -> Detection {
        Detection {
            languages: self.languages.clone(),
            stored: self.stored,
            stored_at: Some(self.last_refresh),
        }
    }
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<PathBuf, DetectionEntry>,
    marks: HashMap<PathBuf, RepoMarks>,
    /// Advanced by each [`DetectionCache::restart_detections`]; a detection
    /// is stored only in the generation its walk began in.
    generation: u64,
    /// Stores so far; numbers each stored [`Detection`].
    stores: u64,
}

impl CacheState {
    /// The current stamp of `path`; the empty stamp when nothing was reported.
    fn stamp(&self, path: &Path) -> ContentStamp {
        self.marks.get(path).map_or_default(|marks| marks.stamp)
    }

    /// Apply `update` to the stamp of `path`, creating it when absent.
    fn update_stamp(&mut self, path: &Path, update: impl FnOnce(&mut ContentStamp)) {
        let now = Instant::now();
        if let Some(marks) = self.marks.get_mut(path) {
            update(&mut marks.stamp);
            marks.touched = now;
            return;
        }
        let mut stamp = ContentStamp::default();
        update(&mut stamp);
        self.marks.insert(
            path.to_path_buf(),
            RepoMarks {
                stamp,
                touched: now,
            },
        );
        evict_to_capacity(&mut self.marks, DETECTION_CACHE_CAPACITY, |marks| {
            marks.touched
        });
    }

    /// Store `results` for `path`, detected from a walk that began when the
    /// repository's stamp was `seen`, and return the stored detection.
    fn insert(
        &mut self,
        path: &Path,
        results: Vec<DetectedLanguage>,
        signature: Option<u64>,
        seen: ContentStamp,
    ) -> Detection {
        self.stores = self.stores.wrapping_add(1);
        let fresh = DetectionEntry {
            languages: results,
            last_refresh: Instant::now(),
            signature,
            seen,
            stored: self.stores,
        };
        let stored = fresh.detection();
        self.entries.insert(path.to_path_buf(), fresh);
        evict_to_capacity(&mut self.entries, DETECTION_CACHE_CAPACITY, |entry| {
            entry.last_refresh
        });
        stored
    }
}

/// Per-directory detection results shared across threads.
#[derive(Default, Clone)]
pub struct DetectionCache {
    state: Arc<RwLock<CacheState>>,
}

impl DetectionCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Cached results for `path`.
    #[must_use]
    pub fn get(&self, path: &Path) -> Option<Vec<DetectedLanguage>> {
        let state = self.state.read_or_recover();
        state.entries.get(path).map(|entry| entry.languages.clone())
    }

    /// The detection held for `path` now.
    #[must_use]
    pub fn detection(&self, path: &Path) -> Option<Detection> {
        let state = self.state.read_or_recover();
        state.entries.get(path).map(DetectionEntry::detection)
    }

    /// Whether the cache holds `detection` for `path`: no store has replaced
    /// it and nothing dropped it since it was stored.
    ///
    /// Lock order: the cache's lock is a leaf. While holding it the cache
    /// takes no other lock and calls only closures that take none (the
    /// `keep` of `restart_detections`); `detect_and_store` walks without it.
    /// So this may run under a lock of the caller's, as the instant cache
    /// checks each language write under its `last_written`.
    #[must_use]
    pub fn holds(&self, path: &Path, detection: &Detection) -> bool {
        let state = self.state.read_or_recover();
        state
            .entries
            .get(path)
            .is_some_and(|entry| entry.stored == detection.stored)
    }

    /// Store `results` for `path` without a refresh signature.
    #[cfg(test)]
    pub fn set(&self, path: &Path, results: Vec<DetectedLanguage>) {
        let seen = self.stamp(path);
        self.set_detected(path, results, None, seen);
    }

    /// Store `results` for `path` from a detection whose walk started when
    /// the repository's stamp was `seen` (see [`Self::stamp`]), so a change
    /// reported during the walk still counts as newer than the results.
    #[cfg(test)]
    pub(crate) fn set_detected(
        &self,
        path: &Path,
        results: Vec<DetectedLanguage>,
        signature: Option<u64>,
        seen: ContentStamp,
    ) {
        self.state
            .write_or_recover()
            .insert(path, results, signature, seen);
    }

    /// Detect the languages of `path` with `detect`, store them with
    /// `signature`, and return the stored detection. The repository's stamp
    /// is taken before the walk, so a change reported during it still counts
    /// as newer than the results. A [`Self::restart_detections`] during the
    /// walk makes it walk again rather than store what it found: `detect`
    /// reads how to detect (the detection mode) when it runs, and the walk
    /// that was under way may have read it before the restart.
    pub(crate) fn detect_and_store(
        &self,
        path: &Path,
        signature: Option<u64>,
        mut detect: impl FnMut() -> Vec<DetectedLanguage>,
    ) -> Detection {
        loop {
            let (seen, generation) = {
                let state = self.state.read_or_recover();
                (state.stamp(path), state.generation)
            };
            let detected = detect();
            let mut state = self.state.write_or_recover();
            if state.generation == generation {
                return state.insert(path, detected, signature, seen);
            }
        }
    }

    /// Restart detection after a change of how languages are detected: drop
    /// every entry `keep` rejects, and make every walk under way detect
    /// again ([`Self::detect_and_store`]). A kept entry is served until a
    /// detection replaces it; the caller starts that detection. Call it after
    /// the new detection settings are readable by `detect`. `keep` runs
    /// under the cache's lock, so it must take no lock ([`Self::holds`]).
    pub(crate) fn restart_detections(&self, keep: impl Fn(&Path) -> bool) {
        let mut state = self.state.write_or_recover();
        state.generation = state.generation.wrapping_add(1);
        state.entries.retain(|path, _entry| keep(path));
    }

    /// The stamp of `path` now: what has been reported about its content.
    /// [`Self::detect_and_store`] takes it before each walk.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn stamp(&self, path: &Path) -> ContentStamp {
        self.state.read_or_recover().stamp(path)
    }

    /// Record the `HEAD` commit a status scan of `path` saw (`None` for an
    /// unborn branch). The first report for a repository tells the cache
    /// where an existing detection stood; a later different one makes that
    /// detection due.
    pub(crate) fn note_head(&self, path: &Path, head: Option<&str>) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        head.hash(&mut hasher);
        let reported = Some(hasher.finish());
        if self.state.read_or_recover().stamp(path).head == reported {
            return;
        }

        let mut state = self.state.write_or_recover();
        let first_report = state.stamp(path).head.is_none();
        state.update_stamp(path, |stamp| stamp.head = reported);
        if first_report
            && let Some(entry) = state.entries.get_mut(path)
            && entry.seen.head.is_none()
        {
            entry.seen.head = reported;
        }
    }

    /// Record that the working tree of `path` changed, or may have changed
    /// while nothing was watching it.
    pub(crate) fn note_worktree_change(&self, path: &Path) {
        self.state.write_or_recover().update_stamp(path, |stamp| {
            stamp.worktree_changes = stamp.worktree_changes.wrapping_add(1);
        });
    }

    /// Drop the entry for `path`.
    pub fn invalidate(&self, path: &Path) {
        self.state.write_or_recover().entries.remove(path);
    }

    /// Whether a refresh should run. There is none without an entry and none
    /// before the entry is `min_interval` old. Past that, a different
    /// `signature` or `HEAD` commit makes it due at once; otherwise it is due
    /// at [`LANGUAGE_QUIET_MAX_AGE`] when `worktree_watched` and no
    /// working-tree change was reported since its walk started, and at
    /// [`LANGUAGE_SIGNATURE_MAX_AGE`] when not.
    #[must_use]
    pub fn should_refresh(
        &self,
        path: &Path,
        signature: u64,
        min_interval: Duration,
        worktree_watched: bool,
    ) -> bool {
        let state = self.state.read_or_recover();
        let Some(entry) = state.entries.get(path) else {
            return true;
        };
        let age = entry.last_refresh.elapsed();
        if age < min_interval {
            return false;
        }
        let stamp = state.stamp(path);
        if entry.signature != Some(signature) || entry.seen.head != stamp.head {
            return true;
        }
        let quiet = worktree_watched && entry.seen == stamp;
        age >= if quiet {
            LANGUAGE_QUIET_MAX_AGE
        } else {
            LANGUAGE_SIGNATURE_MAX_AGE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::DetectedLanguage;

    impl DetectionCache {
        /// Backdate the entry for `path` by `by`; no-op if absent.
        pub(crate) fn age_entry_for_test(&self, path: &Path, by: Duration) {
            if let Some(entry) = self.state.write_or_recover().entries.get_mut(path) {
                entry.last_refresh = Instant::now().checked_sub(by).unwrap_or_else(Instant::now);
            }
        }
    }

    const SIGNATURE: u64 = 7;
    const PAST_INTERVAL: Duration = Duration::from_secs(31);
    const PAST_SIGNATURE_MAX_AGE: Duration = Duration::from_secs(5 * 60 + 1);
    const PAST_QUIET_MAX_AGE: Duration = Duration::from_secs(60 * 60 + 1);

    fn sample_lang() -> Vec<DetectedLanguage> {
        vec![DetectedLanguage {
            name: "rust".to_owned(),
            confidence: 1.0,
            file_count: 1,
            total_bytes: 1,
        }]
    }

    fn repo() -> &'static Path {
        Path::new("/tmp/repo")
    }

    /// A cache holding one detection of [`repo`] under [`SIGNATURE`], taken
    /// after a status scan reported `HEAD` at `aaa`.
    fn detected_cache() -> DetectionCache {
        let cache = DetectionCache::new();
        cache.note_head(repo(), Some("aaa"));
        let seen = cache.stamp(repo());
        cache.set_detected(repo(), sample_lang(), Some(SIGNATURE), seen);
        cache
    }

    /// Whether the entry is due once it is `age` old.
    fn due_at(cache: &DetectionCache, age: Duration, worktree_watched: bool) -> bool {
        cache.age_entry_for_test(repo(), age);
        cache.should_refresh(
            repo(),
            SIGNATURE,
            LANGUAGE_REFRESH_INTERVAL,
            worktree_watched,
        )
    }

    #[test]
    fn missing_entry_is_due() {
        let cache = DetectionCache::new();

        assert!(cache.should_refresh(repo(), SIGNATURE, LANGUAGE_REFRESH_INTERVAL, true));
    }

    #[test]
    fn changed_signature_is_due_only_after_the_refresh_interval() {
        let cache = detected_cache();
        let other = 8;

        assert!(!cache.should_refresh(repo(), other, LANGUAGE_REFRESH_INTERVAL, true));
        cache.age_entry_for_test(repo(), PAST_INTERVAL);
        assert!(cache.should_refresh(repo(), other, LANGUAGE_REFRESH_INTERVAL, true));
    }

    #[test]
    fn quiet_watched_repository_waits_for_the_quiet_max_age() {
        let cache = detected_cache();

        assert!(!due_at(&cache, PAST_SIGNATURE_MAX_AGE, true));
        assert!(due_at(&cache, PAST_QUIET_MAX_AGE, true));
    }

    #[test]
    fn unwatched_worktree_keeps_the_signature_max_age() {
        let cache = detected_cache();

        assert!(!due_at(&cache, PAST_INTERVAL, false));
        assert!(due_at(&cache, PAST_SIGNATURE_MAX_AGE, false));
    }

    #[test]
    fn worktree_change_makes_a_watched_repository_due_at_the_signature_max_age() {
        let cache = detected_cache();
        cache.note_worktree_change(repo());

        assert!(!due_at(&cache, PAST_INTERVAL, true));
        assert!(due_at(&cache, PAST_SIGNATURE_MAX_AGE, true));
    }

    #[test]
    fn worktree_change_during_the_walk_outlives_the_detection_it_raced() {
        let cache = detected_cache();
        let seen = cache.stamp(repo());
        cache.note_worktree_change(repo());
        cache.set_detected(repo(), sample_lang(), Some(SIGNATURE), seen);

        assert!(due_at(&cache, PAST_SIGNATURE_MAX_AGE, true));
    }

    #[test]
    fn detection_after_a_worktree_change_is_quiet_again() {
        let cache = detected_cache();
        cache.note_worktree_change(repo());
        let seen = cache.stamp(repo());
        cache.set_detected(repo(), sample_lang(), Some(SIGNATURE), seen);

        assert!(!due_at(&cache, PAST_SIGNATURE_MAX_AGE, true));
    }

    #[test]
    fn moved_head_is_due_after_the_refresh_interval() {
        let cache = detected_cache();
        cache.note_head(repo(), Some("bbb"));

        assert!(!cache.should_refresh(repo(), SIGNATURE, LANGUAGE_REFRESH_INTERVAL, true));
        assert!(due_at(&cache, PAST_INTERVAL, true));
    }

    #[test]
    fn repeated_report_of_the_same_head_changes_nothing() {
        let cache = detected_cache();
        cache.note_head(repo(), Some("aaa"));

        assert!(!due_at(&cache, PAST_SIGNATURE_MAX_AGE, true));
    }

    #[test]
    fn first_head_report_after_a_detection_is_not_a_move() {
        let cache = DetectionCache::new();
        let seen = cache.stamp(repo());
        cache.set_detected(repo(), sample_lang(), Some(SIGNATURE), seen);

        cache.note_head(repo(), Some("aaa"));
        assert!(!due_at(&cache, PAST_INTERVAL, true));

        cache.note_head(repo(), None);
        assert!(due_at(&cache, PAST_INTERVAL, true), "unborn is a move too");
    }

    /// A walk that began before a restart may have read the old detection
    /// mode, so it walks again and stores only the second result.
    #[test]
    fn restart_during_a_walk_makes_it_detect_again() {
        let cache = DetectionCache::new();
        let mut walks = 0_u32;
        let stored = cache.detect_and_store(repo(), Some(SIGNATURE), || {
            walks = walks.saturating_add(1);
            if walks == 1 {
                cache.restart_detections(|_path| true);
                return Vec::new();
            }
            sample_lang()
        });

        assert_eq!(walks, 2, "the walk the restart overtook must run again");
        assert_eq!(stored.languages.len(), 1, "{stored:?}");
        assert_eq!(
            cache.get(repo()).map(|languages| languages.len()),
            Some(1),
            "the cache must hold the walk that began after the restart"
        );
    }

    #[test]
    fn restart_drops_the_entries_it_does_not_keep() {
        let cache = DetectionCache::new();
        let other = Path::new("/tmp/other");
        cache.set(repo(), sample_lang());
        cache.set(other, sample_lang());

        cache.restart_detections(|path| path == repo());

        assert!(cache.get(repo()).is_some(), "a kept entry is still served");
        assert!(cache.get(other).is_none(), "an entry not kept is dropped");
    }

    #[test]
    fn cache_is_bounded_when_visiting_many_directories() {
        let cache = DetectionCache::new();
        let visits = DETECTION_CACHE_CAPACITY.saturating_mul(2);
        for i in 0..visits {
            let path = PathBuf::from(format!("/dir/{i}"));
            cache.note_worktree_change(&path);
            cache.set(&path, sample_lang());
        }

        let state = cache.state.read().expect("cache read lock");
        assert!(
            state.entries.len() <= DETECTION_CACHE_CAPACITY,
            "cache grew to {} entries, exceeding cap {DETECTION_CACHE_CAPACITY}",
            state.entries.len()
        );
        assert!(
            state.marks.len() <= DETECTION_CACHE_CAPACITY,
            "marks grew to {} entries, exceeding cap {DETECTION_CACHE_CAPACITY}",
            state.marks.len()
        );
    }
}
