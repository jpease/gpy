use super::super::*;
use super::{clean_status, temp_cache, temp_cache_in};

/// `remove_git` deletes a repo's git caches in every variant, context and
/// dialect, for flat and chunked keys alike, but keeps its language cache and
/// the caches of a repo whose key merely extends it.
#[test]
fn remove_git_deletes_only_that_repos_git_caches() {
    let (temp_dir, cache) = temp_cache_in("ip");
    let config = Config::default();
    let palette = crate::palette::active_palette(&config);
    let write = |repo: &Path, prev_bg: Option<&str>| {
        cache
            .write_git(
                repo,
                &clean_status("main"),
                &config,
                &ThemeConfig::default(),
                prev_bg,
                &palette,
            )
            .expect("write git");
    };
    let git_files = |key: &str| {
        let mut files = Vec::new();
        for base in ["git", "git_last", "git_first", "git_first_last"] {
            for token in ["none", "_112233"] {
                for dialect in PromptDialect::ALL {
                    files.push(cache.cache_file_path(key, &format!("{base}.{token}"), dialect));
                }
            }
        }
        files
    };

    for parent in [
        temp_dir.path().join("flat"),
        temp_dir.path().join("d".repeat(160)),
    ] {
        let repo = parent.join("repo");
        let extended = parent.join("repo.x");
        for root in [&repo, &extended] {
            std::fs::create_dir_all(root.join(".git")).expect("git dir");
            write(root, None);
            write(root, Some("#112233"));
        }
        let key = path_to_cache_key(&std::fs::canonicalize(&repo).expect("canonicalize"));
        let extended_key =
            path_to_cache_key(&std::fs::canonicalize(&extended).expect("canonicalize"));
        let lang = cache.cache_file_path(&key, "lang.none", PromptDialect::Ansi);
        std::fs::write(&lang, "lang").expect("write language cache");
        assert!(
            git_files(&key).iter().all(|file| file.is_file()),
            "control: every git cache of {} is written",
            repo.display()
        );

        cache.remove_git(&repo);

        let left: Vec<_> = git_files(&key).into_iter().filter(|f| f.exists()).collect();
        assert!(
            left.is_empty(),
            "git caches must be deleted, left: {left:?}"
        );
        assert!(lang.is_file(), "the repo's language cache must be kept");
        assert!(
            git_files(&extended_key).iter().all(|file| file.is_file()),
            "a repo whose key extends the removed one must keep its git caches"
        );

        // A write already in flight when the repo was excluded must not
        // republish it; only releasing the suppression lets writes through.
        write(&repo, None);
        assert!(
            git_files(&key).iter().all(|file| !file.exists()),
            "a git write after removal must be skipped while suppressed"
        );
        let lang_before = std::fs::read_to_string(&lang).expect("read language cache");
        cache.release_git_suppression(|root| root != repo.canonicalize().expect("canonicalize"));
        write(&repo, None);
        assert!(
            git_files(&key).iter().all(|file| !file.exists()),
            "a release that still excludes the repo keeps suppressing it"
        );
        cache.release_git_suppression(|_root| true);
        write(&repo, None);
        assert!(
            git_files(&key).first().is_some_and(|file| file.is_file()),
            "a write after the suppression is released must recreate the cache"
        );
        assert_eq!(
            std::fs::read_to_string(&lang).expect("read language cache"),
            lang_before,
            "suppression never touches the language cache"
        );
    }
}

#[test]
fn write_git_writes_every_variant_when_one_fails() {
    let (temp_dir, cache) = temp_cache_in("ip");
    let repo = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("git dir");
    let key = path_to_cache_key(&std::fs::canonicalize(&repo).expect("canonicalize"));
    // A directory at the target: the rename onto it fails.
    std::fs::create_dir_all(cache.cache_file_path(&key, "git_first.none", PromptDialect::Ansi))
        .expect("blocking dir");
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
        .expect("one failing variant must not fail the call");

    assert!(wrote, "the other variants changed, so the caller must ring");
    for suffix in ["git.none", "git_last.none", "git_first_last.none"] {
        assert!(
            cache
                .cache_file_path(&key, suffix, PromptDialect::Ansi)
                .is_file(),
            "{suffix} must be written despite git_first failing"
        );
    }
}

/// The cache contains the branch name styled with ANSI escapes from the palette.
#[test]
fn git_cache_reflects_active_palette() {
    use crate::git::{RepositoryState, RepositoryStatus};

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
        state: RepositoryState::Clean,
        stash_count: 0,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    };
    let config = Config::default();
    // Use the embedded builtin default theme — hermetic, bypasses ~/.config.
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme_arc = theme_mgr.get();

    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme_arc,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    let rendered =
        std::fs::read_to_string(cache.cache_file_path(&key, "git.none", PromptDialect::Ansi))
            .expect("read cache");

    assert!(
        rendered.contains("main"),
        "cached git prompt must contain branch name: {rendered:?}"
    );
    assert!(
        rendered.contains('\u{1b}'),
        "cached git prompt must contain ANSI escape: {rendered:?}"
    );
}

/// Each dialect's cache file escapes the branch for
/// its own shell, so an instant-cache hit is as safe as a fresh render.
#[test]
fn write_git_writes_each_dialect_escaped_for_its_shell() {
    use crate::git::{RepositoryState, RepositoryStatus};

    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let status = RepositoryStatus {
        branch: "feat/$HOME-100%_x".to_owned(),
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
    };
    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme_arc = theme_mgr.get();

    cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme_arc,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    let read = |dialect| {
        std::fs::read_to_string(cache.cache_file_path(&key, "git.none", dialect))
            .expect("read cache")
    };
    assert!(read(PromptDialect::Ansi).contains("feat/$HOME-100%_x"));
    assert!(read(PromptDialect::BashPrompt).contains("feat/\\\\$HOME-100%_x"));
    assert!(read(PromptDialect::ZshPrompt).contains("feat/\\$HOME-100%%_x"));
}

/// A watcher write (`prev_bg = None`) still produces non-empty ANSI output.
#[test]
fn write_git_with_none_prev_bg_produces_valid_output() {
    use crate::git::{RepositoryState, RepositoryStatus};

    let (temp_dir, cache) = temp_cache();
    let repo_root = temp_dir.path().join("repo");
    std::fs::create_dir_all(repo_root.join(".git")).expect("git dir");

    let status = RepositoryStatus {
        branch: "watcher-branch".to_owned(),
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
    };
    let config = Config::default();
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme_arc = theme_mgr.get();

    let changed = cache
        .write_git(
            &repo_root,
            &status,
            &config,
            &theme_arc,
            None,
            &crate::palette::active_palette(&config),
        )
        .expect("write git with no prev_bg");
    assert!(changed, "first write should report a change");

    let key = path_to_cache_key(&std::fs::canonicalize(&repo_root).expect("canon"));
    let rendered =
        std::fs::read_to_string(cache.cache_file_path(&key, "git.none", PromptDialect::Ansi))
            .expect("read cache");

    assert!(
        !rendered.is_empty(),
        "cache file must not be empty when prev_bg is None (graceful fallback)"
    );
    assert!(
        rendered.contains("watcher-branch"),
        "cached prompt must contain branch name: {rendered:?}"
    );
    assert!(
        rendered.contains('\u{1b}'),
        "cached prompt must contain ANSI escape even with no prev_bg: {rendered:?}"
    );
}

/// Remapping a color used by the default git format changes the ANSI bytes.
#[test]
fn git_cache_changes_when_palette_redefines_used_color() {
    use crate::formatter::{Format, RenderContext, SegmentPosition, create_formatter};
    use crate::git::{RepositoryState, RepositoryStatus};
    use crate::template::{Color, Palette};
    use std::collections::HashMap;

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
        state: RepositoryState::Clean,
        stash_count: 0,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    };
    let config = Config::default();
    // Hermetic: embedded builtin default theme, no ~/.config read.
    let theme_mgr = crate::theme::ThemeManager::builtin("default").expect("builtin default theme");
    let theme_arc = theme_mgr.get();

    // Palette A: empty — "green" falls back to Color::Named("green") → ANSI code 42.
    let palette_a = Palette::default();

    // Palette B: remaps "green" to a specific RGB value.
    let mut map_b: HashMap<String, Color> = HashMap::new();
    map_b.insert(
        "green".to_owned(),
        Color::Rgb {
            r: 0_u8,
            g: 200_u8,
            b: 0_u8,
        },
    );
    let palette_b = Palette::new(map_b);

    let formatter = create_formatter(Format::Ansi);

    let ctx_a =
        RenderContext::new(&config, &theme_arc, SegmentPosition::MIDDLE).with_palette(palette_a);
    let ctx_b =
        RenderContext::new(&config, &theme_arc, SegmentPosition::MIDDLE).with_palette(palette_b);

    let response_a = Response::RepositoryStatus(status.clone());
    let response_b = Response::RepositoryStatus(status);

    let output_a = formatter
        .render(&response_a, &ctx_a)
        .expect("render palette A");
    let output_b = formatter
        .render(&response_b, &ctx_b)
        .expect("render palette B");

    assert!(
        !output_a.is_empty(),
        "palette A render must be non-empty (check builtin default theme has git format)"
    );
    assert_ne!(
        output_a, output_b,
        "remapping 'green' in the palette must alter ANSI output: \
         palette_a={output_a:?}, palette_b={output_b:?}"
    );
}
