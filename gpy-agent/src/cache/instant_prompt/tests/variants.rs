use super::super::*;
use super::{ansi_reader, clean_status, rust_languages, temp_cache, temp_cache_in};

#[test]
fn test_find_project_root_finds_git_root() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let repo_root = temp_dir.path().join("repo");
    let subdir = repo_root.join("subdir/nested");
    std::fs::create_dir_all(&subdir).unwrap();
    std::fs::create_dir_all(repo_root.join(".git")).unwrap();

    let found = find_project_root(&subdir);
    let expected = std::fs::canonicalize(&repo_root).unwrap();
    assert_eq!(found, expected);
}

#[test]
fn test_write_language_uses_git_root_for_key() {
    let (temp_dir, cache) = temp_cache_in("cache");

    let repo_root = temp_dir.path().join("repo");
    let subdir = repo_root.join("subdir");
    std::fs::create_dir_all(&subdir).unwrap();
    std::fs::create_dir_all(repo_root.join(".git")).unwrap();

    let config = Config::default();
    let theme = ThemeConfig::default();
    let languages = rust_languages();

    cache
        .write_language_variants(
            &subdir,
            &languages,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .unwrap();

    let expected_key = path_to_cache_key(&std::fs::canonicalize(&repo_root).unwrap());
    let expected_path = temp_dir
        .path()
        .join("cache/")
        .join(format!("{expected_key}.lang.none.ansi"));
    assert!(
        expected_path.exists(),
        "Cache file should exist at git root key path"
    );
}

#[test]
fn test_write_language_variants_rewrites_missing_files() {
    let (temp_dir, cache) = temp_cache_in("instant-prompts");
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(&repo_root).expect("repo root");

    let config = Config::default();
    let theme = ThemeConfig::default();
    let languages = rust_languages();

    cache
        .write_language_variants(
            &repo_root,
            &languages,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write variants");

    let key = path_to_cache_key(&repo_root);
    let lang_path = cache.cache_file_path(&key, "lang.none", PromptDialect::Ansi);
    let lang_last_path = cache.cache_file_path(&key, "lang_last.none", PromptDialect::Ansi);

    std::fs::remove_file(&lang_path).expect("remove lang cache");
    std::fs::remove_file(&lang_last_path).expect("remove lang_last cache");

    cache
        .write_language_variants(
            &repo_root,
            &languages,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("rewrite variants");

    assert!(lang_path.exists(), "lang cache should be rewritten");
    assert!(
        lang_last_path.exists(),
        "lang_last cache should be rewritten"
    );
}

#[test]
fn test_clear_unrefreshable_files_keeps_only_context_free_git_cache() {
    let (_temp_dir, cache) = temp_cache_in("instant-prompts");

    // Real `{base}.{token}.{ext}` names in every dialect.
    for dialect in PromptDialect::ALL {
        cache
            .write_entry("repo", "git.none", dialect, "git status")
            .expect("write git cache");
        cache
            .write_entry("repo", "git_last.blue", dialect, "git status")
            .expect("write context-specific git cache");
        cache
            .write_entry("repo", "lang.none", dialect, "ruby 4.0.5")
            .expect("write lang cache");
        cache
            .write_entry("repo", "lang_last.blue", dialect, "ruby 4.0.5")
            .expect("write lang_last cache");
        cache
            .write_entry("repo", "lang_first.none", dialect, "ruby 4.0.5")
            .expect("write lang_first cache");
        cache
            .write_entry("repo", "lang_first_last.blue", dialect, "ruby 4.0.5")
            .expect("write lang_first_last cache");
    }

    cache.clear_unrefreshable_files();

    for dialect in PromptDialect::ALL {
        assert!(cache.cache_file_path("repo", "git.none", dialect).exists());
        assert!(
            !cache
                .cache_file_path("repo", "git_last.blue", dialect)
                .exists(),
            "a context-specific git file would never be refreshed after a restart"
        );
        assert!(!cache.cache_file_path("repo", "lang.none", dialect).exists());
        assert!(
            !cache
                .cache_file_path("repo", "lang_last.blue", dialect)
                .exists()
        );
        for name in ["lang_first.none", "lang_first_last.blue"] {
            assert!(
                !cache.cache_file_path("repo", name, dialect).exists(),
                "{name} must be cleared like lang/lang_last"
            );
        }
    }
}

#[test]
fn clear_unrefreshable_files_skips_unremovable_entries() {
    let temp_dir = tempfile::TempDir::new().expect("temp cache dir");
    let cache_dir = temp_dir.path().join("instant-prompts");
    let cache = InstantPromptCache::new_in_dir(cache_dir.clone()).expect("cache");

    // A directory whose name matches the language-cache pattern cannot be
    // removed with `remove_file`; it must not abort the sweep.
    let blocker = cache_dir.join("x.lang.none.ansi");
    std::fs::create_dir_all(&blocker).expect("create blocking dir");
    cache
        .write_entry("repo", "lang.none", PromptDialect::Ansi, "ruby 4.0.5")
        .expect("write lang cache");

    cache.clear_unrefreshable_files();

    assert!(
        !cache
            .cache_file_path("repo", "lang.none", PromptDialect::Ansi)
            .exists(),
        "the regular language cache file is removed"
    );
    assert!(blocker.is_dir(), "the unremovable entry is left in place");
}

/// `clear_unrefreshable_files` reaches chunked entries and removes the chunk
/// directories it empties, but keeps git caches and their dirs.
#[cfg(unix)]
#[test]
fn clear_unrefreshable_files_clears_chunked_entries() {
    let temp_dir = tempfile::TempDir::new().expect("temp cache dir");
    let cache_dir = temp_dir.path().join("instant-prompts");
    let cache = InstantPromptCache::new_in_dir(cache_dir.clone()).expect("cache");
    let lang_only = "l".repeat(300);
    let both = "b".repeat(300);
    for (key, suffix) in [
        (&lang_only, "lang_first_last.none"),
        (&both, "lang.none"),
        (&both, "git.none"),
    ] {
        cache
            .write_entry(key, suffix, PromptDialect::Ansi, "x")
            .expect("write");
    }

    cache.clear_unrefreshable_files();

    assert!(
        !cache_dir.join("l".repeat(50)).exists(),
        "emptied chunk directories are removed"
    );
    assert!(
        !cache
            .cache_file_path(&both, "lang.none", PromptDialect::Ansi)
            .exists()
    );
    assert!(
        cache
            .cache_file_path(&both, "git.none", PromptDialect::Ansi)
            .is_file()
    );
}

#[test]
fn test_write_git_creates_both_is_last_variants() {
    use crate::git::RepositoryStatus;
    let (temp_dir, cache) = temp_cache();

    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let status = RepositoryStatus {
        branch: "main".to_owned(),
        ahead: 0,
        behind: 0,
        ahead_capped: false,
        behind_capped: false,
        staged: 0,
        unstaged: 0,
        untracked: 0,
        conflicts: 0,
        state: crate::git::RepositoryState::Clean,
        stash_count: 0,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    };
    let config = Config::default();
    let theme = ThemeConfig::default();

    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canonicalize"));
    let git_path = cache.cache_file_path(&key, "git.none", PromptDialect::Ansi);
    let git_last_path = cache.cache_file_path(&key, "git_last.none", PromptDialect::Ansi);

    assert!(git_path.exists(), "git.none.ansi must exist");
    assert!(git_last_path.exists(), "git_last.none.ansi must exist");

    let normal = std::fs::read_to_string(&git_path).expect("read git");
    let last = std::fs::read_to_string(&git_last_path).expect("read git_last");
    assert!(
        normal.is_empty() == last.is_empty(),
        "both should be consistently empty or non-empty: normal={}, last={}",
        normal.len(),
        last.len()
    );
}

/// `write_git` writes `is_first` variants, and only those drop `$sep_open`.
#[test]
fn write_git_creates_is_first_variants_and_suppresses_opening_cap() {
    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let status = clean_status("main");
    let config = Config::default();
    // Embedded builtin default theme -- its git format includes $sep_open,
    // unlike ThemeConfig::default() (hermetic, bypasses ~/.config).
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme = theme_mgr.get();

    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canonicalize"));
    let read = ansi_reader(&cache, &key);

    for suffix in [
        "git.none",
        "git_last.none",
        "git_first.none",
        "git_first_last.none",
    ] {
        assert!(
            cache
                .cache_file_path(&key, suffix, PromptDialect::Ansi)
                .exists(),
            "{suffix}.ansi must exist"
        );
    }

    let sep_open = '\u{e0ba}';
    assert!(
        read("git.none").contains(sep_open),
        "non-first variant must render the opening powerline cap"
    );
    assert!(
        read("git_last.none").contains(sep_open),
        "last-but-not-first variant must render the opening powerline cap"
    );
    assert!(
        !read("git_first.none").contains(sep_open),
        "is_first variant must suppress the opening powerline cap"
    );
    assert!(
        !read("git_first_last.none").contains(sep_open),
        "is_first+is_last variant must suppress the opening powerline cap"
    );
}

/// `write_language_variants` writes all four variants; only `is_first` ones drop the cap.
#[test]
fn write_language_variants_creates_is_first_variants_and_suppresses_opening_cap() {
    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme = theme_mgr.get();
    let languages = rust_languages();

    cache
        .write_language_variants(
            &repo_root,
            &languages,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write variants");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canonicalize"));
    let read = ansi_reader(&cache, &key);

    for suffix in [
        "lang.none",
        "lang_last.none",
        "lang_first.none",
        "lang_first_last.none",
    ] {
        assert!(
            cache
                .cache_file_path(&key, suffix, PromptDialect::Ansi)
                .exists(),
            "{suffix}.ansi must exist"
        );
    }

    let sep_open = '\u{e0ba}';
    assert!(
        read("lang.none").contains(sep_open),
        "non-first variant must render the opening powerline cap"
    );
    assert!(
        !read("lang_first.none").contains(sep_open),
        "is_first variant must suppress the opening powerline cap"
    );
    assert!(
        !read("lang_first_last.none").contains(sep_open),
        "is_first+is_last variant must suppress the opening powerline cap"
    );
}

/// Build a git repo whose longest variant name is exactly 250 bytes, so a
/// name-derived temp name would exceed `NAME_MAX`.
fn near_name_max_repo(root: &Path) -> (PathBuf, String) {
    let parent = std::fs::canonicalize(root).expect("canonicalize root");
    let fixed = path_to_cache_key(&parent)
        .len()
        .checked_add("_s".len())
        .and_then(|n| n.checked_add(".git_first_last.none.ansi".len()))
        .expect("length");
    let pad = 250_usize.checked_sub(fixed).expect("root fits");
    let repo = parent.join("a".repeat(pad));
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let key = path_to_cache_key(&repo);
    (repo, key)
}

const GIT_VARIANTS: [&str; 4] = [
    "git.none",
    "git_last.none",
    "git_first.none",
    "git_first_last.none",
];

#[test]
fn write_git_writes_every_variant_for_a_near_name_max_path() {
    let (temp_dir, cache) = temp_cache_in("ip");
    let (repo, key) = near_name_max_repo(temp_dir.path());
    let config = Config::default();

    let wrote = cache
        .write_git(
            &repo,
            &clean_status("main"),
            &config,
            &ThemeConfig::default(),
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git");

    assert!(wrote);
    for suffix in GIT_VARIANTS {
        assert!(
            cache
                .cache_file_path(&key, suffix, PromptDialect::Ansi)
                .exists(),
            "{suffix} must be written"
        );
    }
}

#[test]
fn write_language_variants_writes_every_variant_for_a_near_name_max_path() {
    let (temp_dir, cache) = temp_cache_in("ip");
    let (repo, key) = near_name_max_repo(temp_dir.path());
    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let languages = rust_languages();

    cache
        .write_language_variants(
            &repo,
            &languages,
            &config,
            &theme_mgr.get(),
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write variants");

    for suffix in [
        "lang.none",
        "lang_last.none",
        "lang_first.none",
        "lang_first_last.none",
    ] {
        assert!(
            cache
                .cache_file_path(&key, suffix, PromptDialect::Ansi)
                .exists(),
            "{suffix} must be written"
        );
    }
}

/// A ~300-byte key is written at the path `cache_file_for_dir` resolves.
#[test]
fn write_git_caches_repo_with_very_long_path() {
    let (temp_dir, cache) = temp_cache_in("ip");
    let repo = temp_dir
        .path()
        .join("a".repeat(80))
        .join("b".repeat(80))
        .join("c".repeat(80));
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let canonical = std::fs::canonicalize(&repo).expect("canonicalize");
    let key = path_to_cache_key(&canonical);
    // Unix chunks an over-long key into directories; native Windows caps
    // it by hardening instead, so it never exceeds NAME_MAX there.
    #[cfg(unix)]
    assert!(key.len() > 255, "the key alone must exceed NAME_MAX");
    #[cfg(windows)]
    assert!(
        key.chars().count() <= key::WINDOWS_CACHE_KEY_MAX_LEN + 18,
        "the Windows key is capped by hardening"
    );
    let config = Config::default();

    let wrote = cache
        .write_git(
            &repo,
            &clean_status("main"),
            &config,
            &ThemeConfig::default(),
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git");

    assert!(wrote);
    for suffix in ["git", "git_last", "git_first", "git_first_last"] {
        let written = cache.cache_file_path(&key, &format!("{suffix}.none"), PromptDialect::Ansi);
        assert!(written.is_file(), "{suffix} must be written");
        // `cache_file_for_dir` resolves the same path under the
        // environment's cache root.
        if let Ok(shell_path) =
            InstantPromptCache::cache_file_for_dir(&canonical, suffix, None, PromptDialect::Ansi)
        {
            let root = get_instant_cache_dir().expect("cache dir");
            assert_eq!(
                shell_path.strip_prefix(&root).expect("under root"),
                written.strip_prefix(&cache.cache_dir).expect("under root"),
            );
        }
    }
}
