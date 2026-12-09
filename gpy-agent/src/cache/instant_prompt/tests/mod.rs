use super::*;
#[cfg(unix)]
use crate::sync_ext::MutexExt;

/// A resolved Rust entry, so language writes never probe a real `rustc`.
fn rust_languages() -> Vec<crate::ipc::LanguageInfo> {
    vec![crate::ipc::LanguageInfo {
        name: "rust".to_owned(),
        version: Some("1.99.0".to_owned()),
        color: crate::config::types::ColorSpec::new("#dea584").expect("color"),
    }]
}

/// A cache stored directly in a fresh temp dir; keep the guard alive for the test.
pub(super) fn temp_cache() -> (tempfile::TempDir, InstantPromptCache) {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let cache = InstantPromptCache::new_in_dir(dir.path().to_path_buf()).expect("cache");
    (dir, cache)
}

/// As [`temp_cache`], with the cache in the `subdir` child of the temp dir.
fn temp_cache_in(subdir: &str) -> (tempfile::TempDir, InstantPromptCache) {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let cache = InstantPromptCache::new_in_dir(dir.path().join(subdir)).expect("cache");
    (dir, cache)
}

/// Reads the ANSI file of `key`'s variant `suffix`, panicking when it is missing.
fn ansi_reader<'a>(cache: &'a InstantPromptCache, key: &'a str) -> impl Fn(&str) -> String + 'a {
    move |suffix| {
        std::fs::read_to_string(cache.cache_file_path(key, suffix, PromptDialect::Ansi))
            .unwrap_or_else(|_| panic!("read {suffix}"))
    }
}

impl InstantPromptCache {
    /// Cache-file writes so far, unchanged rewrites included (the recency tick).
    #[cfg(unix)]
    pub(crate) fn write_call_count(&self) -> u64 {
        self.last_written.lock_or_recover().tick
    }

    /// Get the cache file path for a given cache key, suffix and dialect
    /// (the writer needs the directory and name separately).
    fn cache_file_path(&self, key: &str, suffix: &str, dialect: PromptDialect) -> PathBuf {
        let ext = dialect.cache_ext();
        let (dir, file_name) = cache_file_parts(&self.cache_dir, key, &format!("{suffix}.{ext}"));
        dir.join(file_name)
    }

    /// [`Self::write_cache_file`] for `variant_token` such as `git_last.blue`.
    fn write_entry(
        &self,
        key: &str,
        variant_token: &str,
        dialect: PromptDialect,
        content: &str,
    ) -> Result<bool> {
        let file_name = format!("{key}.{variant_token}.{}", dialect.cache_ext());
        let name = parse_cache_file_name(&file_name).expect("a valid cache file name");
        self.write_cache_file(&name, content, None)
    }
}

pub(super) fn set_mtime(path: &Path, when: SystemTime) {
    std::fs::set_times(path, std::fs::FileTimes::new().set_modified(when)).expect("set mtime");
}

fn clean_status(branch: &str) -> RepositoryStatus {
    use crate::git::RepositoryState;
    RepositoryStatus {
        branch: branch.to_owned(),
        ahead: 0,
        behind: 0,
        ahead_capped: false,
        behind_capped: false,
        staged: 0,
        unstaged: 0,
        untracked: 0,
        conflicts: 0,
        state: RepositoryState::Clean,
        stash_count: 0,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    }
}

mod contexts;
mod git_rendering;
mod names;
mod storage;
mod sweep_tests;
mod variants;

/// Direct tests of [`write_atomic`].
mod write_atomic_tests {
    use super::*;

    #[test]
    fn writes_new_content() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        write_atomic(temp_dir.path(), "target.txt", "hello").expect("write");

        let content = std::fs::read_to_string(temp_dir.path().join("target.txt")).expect("read");
        assert_eq!(content, "hello");
    }

    #[test]
    fn write_atomic_succeeds_for_names_near_name_max() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let name = format!("{}.ansi", "a".repeat(245));

        write_atomic(temp_dir.path(), &name, "x").expect("write");

        assert_eq!(
            std::fs::read_to_string(temp_dir.path().join(&name)).expect("read"),
            "x"
        );
    }

    /// The target is the only file left: the temp file was renamed, not copied.
    #[test]
    fn leaves_only_the_target_file_no_tmp_residue() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        write_atomic(temp_dir.path(), "target.txt", "hello").expect("write");

        let entries: Vec<String> = std::fs::read_dir(temp_dir.path())
            .expect("read dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries,
            vec!["target.txt".to_owned()],
            "only the target file should remain -- no .tmp- leftover"
        );
    }

    /// A stray `.tmp-` file from an earlier crash must not interfere.
    #[test]
    fn ignores_a_stray_leftover_tmp_file_from_a_prior_crash() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        std::fs::write(
            temp_dir.path().join("target.txt.tmp-99999-1"),
            "stale garbage from a crashed writer",
        )
        .expect("seed stray tmp file");

        write_atomic(temp_dir.path(), "target.txt", "real content").expect("write");

        let content =
            std::fs::read_to_string(temp_dir.path().join("target.txt")).expect("read target");
        assert_eq!(
            content, "real content",
            "a stray leftover tmp file must not corrupt a fresh atomic write"
        );
    }

    /// Writing into a missing directory fails and never creates the target.
    #[test]
    fn fails_and_creates_no_target_when_dir_is_missing() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let missing_dir = temp_dir.path().join("does-not-exist");

        let result = write_atomic(&missing_dir, "target.txt", "content");

        assert!(result.is_err(), "write into a missing directory must fail");
        assert!(
            !missing_dir.join("target.txt").exists(),
            "target must not be created on a failed write"
        );
    }
}
