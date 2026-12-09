use super::super::*;
use super::{ansi_reader, clean_status, rust_languages, temp_cache};

/// Each `prev_bg` context resolves to its own cache file, so themes that key
/// rendering on `prev_bg` never clobber another context's output.
#[test]
fn git_cache_writes_one_file_per_prev_bg_context() {
    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let status = clean_status("main");
    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme = theme_mgr.get();

    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme,
            Some("blue"),
            &crate::palette::active_palette(&config),
        )
        .expect("write blue");
    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme,
            Some("green"),
            &crate::palette::active_palette(&config),
        )
        .expect("write green");
    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write none");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    let path = |suffix: &str| cache.cache_file_path(&key, suffix, PromptDialect::Ansi);
    assert!(path("git.blue").exists());
    assert!(path("git.green").exists());
    assert!(path("git.none").exists());
}

/// A context-free (`None`) write goes to the `none` token file
/// and must NOT overwrite a previously written context-specific file.
#[test]
fn git_none_write_does_not_clobber_context_file() {
    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme = theme_mgr.get();

    cache
        .write_git(
            &repo_root,
            &clean_status("ctx"),
            &config,
            &theme,
            Some("blue"),
            &crate::palette::active_palette(&config),
        )
        .expect("write blue");
    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    let blue_before =
        std::fs::read_to_string(cache.cache_file_path(&key, "git.blue", PromptDialect::Ansi))
            .expect("read blue");

    // A watcher-style None write must land on `git.none`, leaving `git.blue` intact.
    cache
        .write_git(
            &repo_root,
            &clean_status("ctx"),
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write none");

    let blue_after =
        std::fs::read_to_string(cache.cache_file_path(&key, "git.blue", PromptDialect::Ansi))
            .expect("read blue");
    assert_eq!(
        blue_before, blue_after,
        "a None write must not clobber the context-specific cache file"
    );
    assert!(
        cache
            .cache_file_path(&key, "git.none", PromptDialect::Ansi)
            .exists(),
        "the None write must populate its own token file"
    );
}

/// Language cache writes resolve one file per `prev_bg` context, like git.
#[test]
fn language_cache_writes_one_file_per_prev_bg_context() {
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
            Some("blue"),
            &crate::palette::active_palette(&config),
        )
        .expect("write blue");
    cache
        .write_language_variants(
            &repo_root,
            &languages,
            &config,
            &theme,
            Some("green"),
            &crate::palette::active_palette(&config),
        )
        .expect("write green");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    assert!(
        cache
            .cache_file_path(&key, "lang.blue", PromptDialect::Ansi)
            .exists()
    );
    assert!(
        cache
            .cache_file_path(&key, "lang.green", PromptDialect::Ansi)
            .exists()
    );
}

/// A context-free (`None`) write refreshes every known context.
#[test]
fn none_write_refreshes_all_known_contexts() {
    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme = theme_mgr.get();
    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    let read = ansi_reader(&cache, &key);

    // Two live shells establish "blue" and "green" contexts on a clean repo.
    cache
        .write_git(
            &repo_root,
            &clean_status("main"),
            &config,
            &theme,
            Some("blue"),
            &crate::palette::active_palette(&config),
        )
        .expect("write blue");
    cache
        .write_git(
            &repo_root,
            &clean_status("main"),
            &config,
            &theme,
            Some("green"),
            &crate::palette::active_palette(&config),
        )
        .expect("write green");
    let blue_before = read("git.blue");
    let green_before = read("git.green");

    // A None write with a changed branch must refresh every context file.
    cache
        .write_git(
            &repo_root,
            &clean_status("feature"),
            &config,
            &theme,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write none");

    let blue_after = read("git.blue");
    let green_after = read("git.green");
    assert_ne!(
        blue_before, blue_after,
        "context-free write must refresh the blue context file"
    );
    assert_ne!(
        green_before, green_after,
        "context-free write must refresh the green context file"
    );
    assert!(
        blue_after.contains("feature") && green_after.contains("feature"),
        "refreshed context files must carry the new branch name"
    );
}
