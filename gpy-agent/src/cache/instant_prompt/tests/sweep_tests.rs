use super::super::sweep::{CACHE_ENTRY_MAX_AGE, ORPHAN_TMP_MAX_AGE};
use super::super::*;
use super::set_mtime;
use std::time::Duration;

/// Write `name` into `dir` and backdate its mtime by `age`.
fn aged_file(dir: &Path, name: &str, age: Duration) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, "x").expect("write cache file");
    set_mtime(
        &path,
        SystemTime::now()
            .checked_sub(age)
            .expect("backdating must stay within SystemTime range"),
    );
    path
}

#[test]
fn sweep_keeps_recent_entries_and_removes_ancient_ones() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let fresh = aged_file(dir.path(), "repo.git.none.ansi", Duration::from_mins(1));
    let ancient = aged_file(
        dir.path(),
        "old.git.none.ansi",
        CACHE_ENTRY_MAX_AGE.saturating_add(Duration::from_mins(1)),
    );

    let (entries, orphans) = prune_stale_entries(dir.path(), SystemTime::now());

    assert_eq!(entries, 1, "only the ancient entry should be swept");
    assert_eq!(orphans, 0);
    assert!(fresh.exists(), "a recently used entry must survive");
    assert!(
        !ancient.exists(),
        "an entry unused for weeks must be removed"
    );
}

#[test]
fn sweep_removes_orphaned_temp_files_on_a_shorter_clock() {
    // A surviving temp file means the writer died between write and rename.
    let dir = tempfile::TempDir::new().expect("temp dir");
    let orphan = aged_file(
        dir.path(),
        ".tmp-1234-5",
        ORPHAN_TMP_MAX_AGE.saturating_add(Duration::from_mins(1)),
    );
    // Past the orphan threshold but not the entry threshold.
    let live_entry = aged_file(
        dir.path(),
        "repo.git.none.ansi",
        ORPHAN_TMP_MAX_AGE.saturating_add(Duration::from_mins(1)),
    );

    let (entries, orphans) = prune_stale_entries(dir.path(), SystemTime::now());

    assert_eq!(orphans, 1, "the orphaned temp file should be swept");
    assert_eq!(entries, 0, "a normal entry that age must be left alone");
    assert!(!orphan.exists());
    assert!(live_entry.exists());
}

#[test]
fn sweep_keeps_cache_files_whose_key_contains_tmp() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let legit = aged_file(
        dir.path(),
        "_sx.tmp-1.git.none.ansi",
        Duration::from_hours(2),
    );

    let (entries, orphans) = prune_stale_entries(dir.path(), SystemTime::now());

    assert_eq!((entries, orphans), (0, 0));
    assert!(legit.exists(), "a key containing .tmp- is not an orphan");
}

#[test]
fn sweep_spares_an_in_flight_temp_file() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let in_flight = aged_file(dir.path(), ".tmp-99-1", Duration::from_secs(1));

    let (_, orphans) = prune_stale_entries(dir.path(), SystemTime::now());

    assert_eq!(
        orphans, 0,
        "a concurrently running agent's in-flight write must not be deleted"
    );
    assert!(in_flight.exists());
}

#[test]
fn sweep_tolerates_a_missing_directory() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let absent = dir.path().join("does-not-exist");
    assert_eq!(prune_stale_entries(&absent, SystemTime::now()), (0, 0));
}

#[test]
fn sweep_ignores_files_dated_in_the_future() {
    // Clock skew on a networked filesystem must not make the sweep guess.
    let dir = tempfile::TempDir::new().expect("temp dir");
    let path = dir.path().join("skewed.git.none.ansi");
    std::fs::write(&path, "x").expect("write");
    set_mtime(
        &path,
        SystemTime::now()
            .checked_add(ORPHAN_TMP_MAX_AGE)
            .expect("future timestamp must stay within SystemTime range"),
    );

    let (entries, orphans) = prune_stale_entries(dir.path(), SystemTime::now());

    assert_eq!((entries, orphans), (0, 0));
    assert!(path.exists());
}
