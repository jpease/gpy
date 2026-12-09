#[cfg(unix)]
use super::super::sweep::CACHE_ENTRY_MAX_AGE;
use super::super::*;
use super::{set_mtime, temp_cache, temp_cache_in};
use crate::paths::gpy_cache_dir;
use crate::sync_ext::MutexExt;
use std::time::Duration;

#[test]
fn test_write_cache_file_is_atomic_no_temp_leftovers() {
    let (temp_dir, cache) = temp_cache();
    cache
        .write_entry("repo", "git.none", PromptDialect::Ansi, "hello world")
        .expect("write");

    let leftover_count = std::fs::read_dir(temp_dir.path())
        .expect("read dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
        .count();
    assert_eq!(
        leftover_count, 0_usize,
        "stray temp files remain after atomic write"
    );

    let content =
        std::fs::read_to_string(cache.cache_file_path("repo", "git.none", PromptDialect::Ansi))
            .expect("read");
    assert_eq!(content, "hello world");
}

#[test]
fn last_written_evicts_least_recently_written() {
    let (_temp_dir, base_cache) = temp_cache();
    let cache = base_cache.with_last_written_capacity(24);
    let write = |key: &str, content: &str| {
        cache
            .write_entry(key, "git.none", PromptDialect::Ansi, content)
            .expect("write")
    };
    // Oldest first: one past capacity evicts exactly the oldest record.
    for i in 0_u32..=24_u32 {
        assert!(write(&format!("k{i:04}"), "c"));
    }
    let newest = "k0024";
    assert!(!write(newest, "c"), "newest key is still recorded");
    assert!(!write("k0012", "c"), "a middle key is still recorded");
    assert!(write("k0000", "c"), "the oldest key was evicted");
    assert!(write(newest, "d"), "changed content is written");
}

#[test]
fn known_contexts_evicts_least_recently_used_key() {
    let (_temp_dir, cache) = temp_cache();
    for i in 0..INSTANT_PROMPT_KEY_CAPACITY {
        cache.known_contexts(&format!("k{i:04}"), Some("red"));
    }
    // Using the oldest key makes k0001 the least recently used.
    cache.known_contexts("k0000", Some("blue"));
    cache.known_contexts("new", None);

    assert_eq!(
        cache.known_contexts("k0000", Some("red")),
        vec![Some("red".to_owned()), Some("blue".to_owned())],
        "the recently used key keeps its contexts"
    );
    assert_eq!(
        cache.known_contexts("k1023", Some("green")),
        vec![Some("red".to_owned()), Some("green".to_owned())],
        "the newest key keeps its contexts"
    );
    assert_eq!(
        cache.known_contexts("k0001", Some("green")),
        vec![Some("green".to_owned())],
        "the least recently used key was evicted"
    );
}

/// Permission bits of `path`.
#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

#[cfg(unix)]
#[test]
fn instant_cache_dir_and_files_are_private() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    let temp_dir = tempfile::TempDir::new().expect("temp dir");
    let parent = temp_dir.path().join("gpy");
    let root = parent.join("instant-prompts");
    std::fs::DirBuilder::new()
        .mode(0o755)
        .recursive(true)
        .create(&root)
        .expect("create root");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let cache = InstantPromptCache::new_in_dir(root.clone()).expect("cache");
    assert_eq!(mode_of(&root), 0o700, "instant-prompts root is owner-only");
    assert_eq!(mode_of(&parent), 0o755, "the parent keeps its mode");

    assert!(
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "content")
            .expect("write")
    );
    let file = cache.cache_file_path("repo", "git.none", PromptDialect::Ansi);
    assert_eq!(mode_of(&file), 0o600, "cache files are owner-only");
}

#[cfg(unix)]
#[test]
fn recreated_cache_dir_is_private() {
    let temp_dir = tempfile::TempDir::new().expect("temp dir");
    let root = temp_dir.path().join("instant-prompts");
    let cache = InstantPromptCache::new_in_dir(root.clone()).expect("cache");
    std::fs::remove_dir_all(&root).expect("remove root");

    assert!(
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "content")
            .expect("write")
    );
    assert_eq!(mode_of(&root), 0o700, "re-created root is owner-only");
    let file = cache.cache_file_path("repo", "git.none", PromptDialect::Ansi);
    assert_eq!(mode_of(&file), 0o600, "cache files are owner-only");
}

#[test]
fn write_cache_file_reports_content_change() {
    let (_temp_dir, cache) = temp_cache();

    // First write of new content is reported as written (changed).
    assert!(
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "alpha")
            .expect("write"),
        "first write of new content should report a change"
    );
    // Identical content with the file present is a no-op.
    assert!(
        !cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "alpha")
            .expect("write"),
        "rewriting identical content should report no change"
    );
    // Different content is reported as changed.
    assert!(
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "beta")
            .expect("write"),
        "writing different content should report a change"
    );
    // A missing file is rewritten even when the record matches.
    std::fs::remove_file(cache.cache_file_path("repo", "git.none", PromptDialect::Ansi))
        .expect("remove");
    assert!(
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "beta")
            .expect("write"),
        "rewriting a missing file should report a change"
    );
}

// Invariant: the dir equals a fresh render of the latest inputs, touched files
// have fresh mtimes, and no temp files remain.

/// One step applied to the cache under test.
enum Op {
    /// Write `content` for `(key, variant.token)` (Ansi dialect).
    Write(&'static str, &'static str, &'static str),
    /// Backdate every file by this many seconds.
    Age(u64),
    /// `threads` writers released together by a `Barrier`, thread `i`
    /// writing `versions[i % versions.len()]` for `(key, variant.token)`.
    Concurrent(&'static str, &'static str, &'static [&'static str], usize),
    /// Remove the whole cache directory, as `rm -rf ~/.cache/gpy` would.
    DeleteDir,
    /// Write all four git variants for a `key_len`-byte key (chunked above 200).
    WriteVariants(usize, &'static str),
    /// Age every file past `CACHE_ENTRY_MAX_AGE` and sweep; the dir must empty.
    #[cfg(unix)]
    Sweep,
}

/// Independent model of the on-disk name of `(key, variant.token)`; Windows never chunks.
fn expected_name(key: &str, suffix: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let stem = if cfg!(windows) || chars.len() <= 200 {
        key.to_owned()
    } else {
        chars
            .chunks(50)
            .map(|chunk| chunk.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("/")
    };
    format!("{stem}.{suffix}.ansi")
}

/// Every file under `dir` as `relative/path -> content`; panics on an
/// empty subdirectory, which the writer, sweep and clear must never leave.
fn collect_files(dir: &Path, prefix: &str, out: &mut HashMap<String, String>) {
    for dir_entry in std::fs::read_dir(dir).expect("read dir") {
        let entry = dir_entry.expect("dir entry");
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type().expect("file type").is_dir() {
            let before = out.len();
            collect_files(&entry.path(), &format!("{name}/"), out);
            assert!(out.len() > before, "empty directory {name} left behind");
        } else {
            out.insert(
                name,
                std::fs::read_to_string(entry.path()).expect("read file"),
            );
        }
    }
}

struct CacheHarness {
    _dir: tempfile::TempDir,
    cache: InstantPromptCache,
    /// Independently computed expected directory: file name -> bytes.
    expected: HashMap<String, String>,
    /// Files the most recent `Write` wrote or verified.
    touched: Option<String>,
}

impl CacheHarness {
    fn new() -> Self {
        let (dir, cache) = temp_cache_in("ip");
        Self {
            _dir: dir,
            cache,
            expected: HashMap::new(),
            touched: None,
        }
    }

    fn write_variants(&mut self, key_len: usize, content: &str) {
        let key = "k".repeat(key_len);
        for suffix in [
            "git.none",
            "git_last.none",
            "git_first.none",
            "git_first_last.none",
        ] {
            self.cache
                .write_entry(&key, suffix, PromptDialect::Ansi, content)
                .expect("every variant name that fits NAME_MAX must be writable");
            let name = expected_name(&key, suffix);
            self.expected.insert(name.clone(), content.to_owned());
            self.touched = Some(name);
        }
    }

    #[cfg(unix)]
    fn sweep(&mut self) {
        let when = SystemTime::now()
            .checked_sub(CACHE_ENTRY_MAX_AGE)
            .and_then(|t| t.checked_sub(Duration::from_mins(1)))
            .expect("backdating within range");
        for name in self.expected.keys() {
            set_mtime(&self.cache.cache_dir.join(name), when);
        }
        let (removed, _) = prune_stale_entries(&self.cache.cache_dir, SystemTime::now());
        assert_eq!(removed, u64::try_from(self.expected.len()).expect("count"));
        self.expected.clear();
        self.touched = None;
    }

    fn apply(&mut self, op: &Op) {
        match *op {
            Op::WriteVariants(key_len, content) => self.write_variants(key_len, content),
            #[cfg(unix)]
            Op::Sweep => self.sweep(),
            Op::DeleteDir => {
                std::fs::remove_dir_all(&self.cache.cache_dir).expect("remove dir");
                self.expected.clear();
                self.touched = None;
                // Nothing to compare: the directory is legitimately absent.
                return;
            }
            Op::Write(key, suffix, content) => {
                self.cache
                    .write_entry(key, suffix, PromptDialect::Ansi, content)
                    .expect("write");
                let name = expected_name(key, suffix);
                self.expected.insert(name.clone(), content.to_owned());
                self.touched = Some(name);
            }
            Op::Age(secs) => {
                let when = SystemTime::now()
                    .checked_sub(Duration::from_secs(secs))
                    .expect("backdating within range");
                for name in self.expected.keys() {
                    set_mtime(&self.cache.cache_dir.join(name), when);
                }
                self.touched = None;
            }
            Op::Concurrent(key, suffix, versions, threads) => {
                let gate = std::sync::Barrier::new(threads);
                let writer_cache = &self.cache;
                std::thread::scope(|s| {
                    for &content in versions.iter().cycle().take(threads) {
                        let gate_ref = &gate;
                        s.spawn(move || {
                            gate_ref.wait();
                            writer_cache
                                .write_entry(key, suffix, PromptDialect::Ansi, content)
                                .expect("write");
                        });
                    }
                });
                let name = expected_name(key, suffix);
                let recorded = self
                    .cache
                    .last_written
                    .lock_or_recover()
                    .entries
                    .get(&format!("{key}.{suffix}.ansi"))
                    .map(|written| written.content.clone())
                    .expect("a concurrent write must be recorded");
                assert!(
                    versions.contains(&recorded.as_str()),
                    "record is a written version"
                );
                // The record must equal disk; `check` compares disk to it.
                self.expected.insert(name.clone(), recorded);
                self.touched = Some(name);
            }
        }
        self.check();
    }

    fn check(&self) {
        let mut actual = HashMap::new();
        collect_files(&self.cache.cache_dir, "", &mut actual);
        assert_eq!(
            actual, self.expected,
            "directory must equal a fresh render (no temp/orphan files)"
        );
        if let Some(name) = &self.touched {
            let mtime = std::fs::metadata(self.cache.cache_dir.join(name))
                .and_then(|m| m.modified())
                .expect("mtime");
            let floor = SystemTime::now()
                .checked_sub(Duration::from_secs(2))
                .expect("floor within range");
            assert!(
                mtime >= floor,
                "{name}: mtime must reflect the last write-or-verification"
            );
        }
    }
}

#[test]
fn instant_cache_writes_every_variant_for_a_near_name_max_key() {
    let mut h = CacheHarness::new();
    // 225-byte key -> 250-byte longest variant name; its temp name must stay under NAME_MAX.
    h.apply(&Op::WriteVariants(225, "x"));
    h.apply(&Op::Age(60));
    h.apply(&Op::WriteVariants(225, "x"));
    h.apply(&Op::WriteVariants(225, "y"));
}

// Chunking is a Unix-only scheme: native Windows keys are capped by
// `windows_harden_cache_key` and a 300-byte key is simply skipped.
#[cfg(unix)]
#[test]
fn instant_cache_writes_and_sweeps_a_chunked_300_byte_key() {
    let mut h = CacheHarness::new();
    // 300-byte key: flat it would be a 325-byte name; chunked it is
    // 5 directories of 50 plus a 75-byte final name.
    h.apply(&Op::WriteVariants(300, "x"));
    h.apply(&Op::Age(60));
    h.apply(&Op::WriteVariants(300, "x"));
    h.apply(&Op::WriteVariants(300, "y"));
    h.apply(&Op::Write("repo", "git.none", "x"));
    // The sweep removes chunked entries and their emptied directories.
    h.apply(&Op::Sweep);
    // Chunk directories are recreated by the write's retry.
    h.apply(&Op::WriteVariants(300, "z"));
    h.apply(&Op::DeleteDir);
    h.apply(&Op::WriteVariants(300, "z"));
}

#[test]
fn instant_cache_dedup_after_aging_keeps_mtime_fresh() {
    let mut h = CacheHarness::new();
    h.apply(&Op::Write("repo", "git.none", "x"));
    h.apply(&Op::Age(60));
    h.apply(&Op::Write("repo", "git.none", "x"));
    h.apply(&Op::Age(600));
    h.apply(&Op::Write("repo", "git.none", "x"));
}

#[test]
fn instant_cache_content_change_rewrites_and_variants_stay_independent() {
    let mut h = CacheHarness::new();
    h.apply(&Op::Write("repo", "git.none", "x"));
    h.apply(&Op::Write("repo", "git.red", "v"));
    h.apply(&Op::Age(60));
    h.apply(&Op::Write("repo", "git.none", "y"));
    h.apply(&Op::Write("repo", "git.red", "v"));
    h.apply(&Op::Age(60));
    h.apply(&Op::Write("repo", "git.none", "y"));
}

#[test]
fn instant_cache_recovers_after_directory_deleted() {
    let mut h = CacheHarness::new();
    h.apply(&Op::Write("repo", "git.none", "x"));
    h.apply(&Op::DeleteDir);
    // Changed value: write path recreates the directory.
    h.apply(&Op::Write("repo", "git.none", "y"));
    h.apply(&Op::DeleteDir);
    // Identical to the recorded value: dedup finds the file gone and rewrites.
    h.apply(&Op::Write("repo", "git.none", "y"));
    h.apply(&Op::Write("repo", "git.red", "v"));
    h.apply(&Op::DeleteDir);
    h.apply(&Op::Write("repo", "git.red", "v"));
    h.apply(&Op::Write("repo", "git.none", "z"));
}

#[test]
fn write_cache_file_recreates_missing_cache_dir() {
    let (dir, cache) = temp_cache_in("instant-prompts");
    std::fs::remove_dir_all(dir.path().join("instant-prompts")).expect("remove dir");

    assert!(
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "x")
            .expect("write after dir removal"),
        "first write after removal reports a change"
    );
    assert_eq!(
        std::fs::read_to_string(cache.cache_file_path("repo", "git.none", PromptDialect::Ansi))
            .expect("read"),
        "x"
    );
}

#[test]
fn instant_cache_concurrent_writers_keep_record_equal_to_disk() {
    let mut h = CacheHarness::new();
    for _ in 0..500_u32 {
        h.apply(&Op::Concurrent("repo", "git.none", &["A", "B"], 32));
        h.apply(&Op::Write("repo", "git.none", "A"));
    }
}

#[test]
fn write_cache_file_record_matches_disk_under_contention() {
    let (_dir, owned) = temp_cache();
    let cache = std::sync::Arc::new(owned);
    let path = cache.cache_file_path("repo", "git.none", PromptDialect::Ansi);
    for round in 0..500_u32 {
        let gate = std::sync::Arc::new(std::sync::Barrier::new(32));
        let handles: Vec<_> = ["A", "B"]
            .iter()
            .cycle()
            .take(32)
            .map(|&content| {
                let writer_cache = std::sync::Arc::clone(&cache);
                let writer_gate = std::sync::Arc::clone(&gate);
                std::thread::spawn(move || {
                    writer_gate.wait();
                    writer_cache
                        .write_entry("repo", "git.none", PromptDialect::Ansi, content)
                        .expect("write");
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("writer thread");
        }
        cache
            .write_entry("repo", "git.none", PromptDialect::Ansi, "A")
            .expect("write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "A",
            "round {round}: write of A after contention must leave A on disk"
        );
    }
}

/// A file name past `NAME_MAX` bytes (here through a long render-context
/// token) is skipped without an error, and its key logged once.
#[test]
fn write_cache_file_skips_a_name_over_name_max() {
    let (_temp_dir, cache) = temp_cache_in("ip");
    let variant_token = format!("git.{}", "t".repeat(NAME_MAX_BYTES));
    for _ in 0_u8..2_u8 {
        assert!(
            !cache
                .write_entry("repo", &variant_token, PromptDialect::Ansi, "x")
                .expect("an unrepresentable name is skipped, not an error")
        );
    }
    assert_eq!(cache.unwritable_keys.lock_or_recover().len(), 1);
}

/// `new()` succeeds exactly when `gpy_cache_dir` resolves; the env is
/// read, not set (`set_var` needs unsafe).
#[test]
fn instant_cache_creation_follows_the_environment() {
    let resolved_root = gpy_cache_dir();

    let cache = InstantPromptCache::new();

    assert_eq!(
        cache.is_ok(),
        resolved_root.is_ok(),
        "new() must succeed exactly when a cache root resolves"
    );

    if let (Ok(instant_cache), Ok(root)) = (cache, resolved_root) {
        assert!(
            instant_cache.cache_dir.starts_with(&root),
            "the cache must live under the resolved root: {:?} not under {:?}",
            instant_cache.cache_dir,
            root
        );
    }
}
