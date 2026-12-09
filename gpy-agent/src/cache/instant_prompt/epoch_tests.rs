//! Render epochs and status order: a write whose inputs predate a reload's
//! re-render, or whose status the status cache has replaced.

use super::git_bg_tests::{cache_with_repo, clean_status};
use super::*;
use crate::config::types::ColorSpec;
use crate::git::RepositoryState;
use crate::ipc::LanguageInfo;
use crate::theme::ThemeManager;
use std::cell::Cell;
use std::sync::Arc;

/// A refresh that read the theme just before a reload swapped it, and
/// writes just after the reload re-rendered, must leave the reload's
/// rendering on disk, not its own.
#[test]
fn a_write_rendered_before_a_reload_does_not_replace_its_rerender() {
    let (_dir, cache, repo) = cache_with_repo();
    let status = clean_status();
    let config = Config::default();
    let palette = Palette::default();
    let builtin = |name| ThemeManager::builtin(name).expect("builtin theme").get();
    let (old_theme, new_theme) = (builtin("default"), builtin("text"));
    let read_before = cache.render_epoch();

    cache.begin_render_epoch();
    cache
        .write_git(&repo, &status, &config, &new_theme, None, &palette)
        .expect("re-render");
    let stale = GitRendering {
        generation: Some(read_before.generation),
        newest: None,
        config: &config,
        theme: &old_theme,
        palette: &palette,
    };
    cache
        .write_git_as(&repo, &status, &stale, None)
        .expect("stale write");

    let write_with = |theme: &ThemeConfig| {
        cache
            .write_git(&repo, &status, &config, theme, None, &palette)
            .expect("write git")
    };
    assert!(
        !write_with(&new_theme),
        "the reload's rendering must still be on disk"
    );
    assert!(
        write_with(&old_theme),
        "control: the two themes render differently"
    );
}

/// A reload that begins while a refresh is between taking its epoch and
/// writing re-renders the older cached status with its new config. The
/// refresh's refused attempt must be rendered again, not dropped: its newer
/// status ends up on disk, rendered with the reload's config.
#[test]
fn a_refresh_overtaken_by_a_reload_publishes_its_status_with_the_reload_config() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let before = Config::default();
    let mut after = before.clone();
    after.ui.show_icons = !before.ui.show_icons;
    let cached = clean_status();
    let refreshed = RepositoryStatus {
        untracked: 1,
        state: RepositoryState::Dirty,
        ..clean_status()
    };
    let reloaded = Cell::new(false);
    let read_inputs = || {
        if !reloaded.replace(true) {
            // The reload: adopt its config, begin its epoch, re-render.
            cache.adopt_render_config(&after);
            cache.begin_render_epoch();
            cache
                .write_git(&repo, &cached, &after, &theme, None, &palette)
                .expect("re-render");
        }
        (Arc::clone(&theme), palette.clone())
    };

    let newest = || Some(refreshed.clone());
    let refresh = CachedStatus {
        status: &refreshed,
        newest: &newest,
    };
    cache
        .publish_git_reading(&repo, refresh, &before, None, read_inputs)
        .expect("publish");

    let write_with = |config: &Config| {
        cache
            .write_git(&repo, &refreshed, config, &theme, None, &palette)
            .expect("write git")
    };
    assert!(
        !write_with(&after),
        "the refreshed status must be on disk, rendered with the reload's config"
    );
    assert!(
        write_with(&before),
        "control: the two configs render differently"
    );
}

/// One language entry; drawn with its icon or its name per `ui.show_icons`.
fn rust_entry() -> Vec<LanguageInfo> {
    vec![LanguageInfo {
        name: "rust".to_owned(),
        version: Some("1.80.0".to_owned()),
        color: ColorSpec::white(),
    }]
}

/// A language writer whose epoch ends before it writes (a reload adopted a
/// new config and began its epoch meanwhile) must compute its entries and
/// render them again with the reload's config, not land the old rendering
/// after the reload.
#[test]
fn a_language_write_overtaken_by_a_reload_renders_with_the_reload_config() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let before = Config::default();
    let mut after = before.clone();
    after.ui.show_icons = !before.ui.show_icons;
    let reloaded = Cell::new(false);
    let read_inputs = || {
        if !reloaded.replace(true) {
            // The reload, after the writer took its epoch.
            cache.adopt_render_config(&after);
            cache.begin_render_epoch();
        }
        (Arc::clone(&theme), palette.clone())
    };
    let computed_for = std::cell::RefCell::new(Vec::new());
    let render = |config: &Config, _theme: &ThemeConfig| {
        computed_for.borrow_mut().push(config.ui.show_icons);
        rust_entry()
    };

    cache
        .publish_language_reading(&repo, &[None], &before, read_inputs, render)
        .expect("publish");

    assert_eq!(
        computed_for.into_inner().last(),
        Some(&after.ui.show_icons),
        "the entries must be computed again for the reload's config"
    );
    let write_with = |config: &Config| {
        cache
            .write_language_variants(&repo, &rust_entry(), config, &theme, None, &palette)
            .expect("write language")
    };
    assert!(
        !write_with(&after),
        "the entries must be on disk rendered with the reload's config"
    );
    assert!(
        write_with(&before),
        "control: the two configs render differently"
    );
}

/// A language write refused for its epoch leaves no presence marker: the
/// marker would tell the prompt an entry exists that was never written.
#[test]
fn a_language_write_refused_for_its_epoch_writes_no_presence_marker() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let key = path_to_cache_key(&find_project_root(&repo));
    let read_before = cache.render_epoch();
    cache.begin_render_epoch();

    let stale = WriteGate {
        generation: Some(read_before.generation),
        status: None,
    };
    let response = Response::Language {
        languages: rust_entry(),
    };
    cache
        .write_variants(
            &key,
            CacheKind::Lang,
            None,
            Some(&stale),
            |position, color| {
                render_all_dialects(&response, &config, &theme, &palette, position, color)
            },
        )
        .expect("refused write");

    for dialect in PromptDialect::ALL {
        let (dir, file_name) =
            cache_file_parts(&cache.cache_dir, &key, &lang_marker(&key, dialect).tail());
        assert!(
            !dir.join(file_name).exists(),
            "a refused write must not mark the language present ({dialect:?})"
        );
    }
}

/// A refresh can publish between a reload's re-render and its cleanup. The
/// cleanup must keep what the refresh wrote, or confirmed unchanged, in the
/// reload's epoch, and still delete every git file rendered before it: other
/// repositories', and one an earlier agent left for the refreshed one.
#[test]
fn the_reload_cleanup_keeps_what_a_refresh_published_in_its_epoch() {
    let (dir, cache, written) = cache_with_repo();
    let repo_in = |name: &str| {
        let repo = dir.path().join(name);
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
        repo
    };
    let (confirmed, untouched) = (repo_in("confirmed"), repo_in("untouched"));
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let clean = clean_status();
    let dirty = RepositoryStatus {
        untracked: 1,
        state: RepositoryState::Dirty,
        ..clean_status()
    };
    let write = |repo: &Path, status: &RepositoryStatus| {
        cache
            .write_git(repo, status, &config, &theme, None, &palette)
            .expect("write git")
    };
    for repo in [&written, &confirmed, &untouched] {
        write(repo, &clean);
    }
    let key = path_to_cache_key(&find_project_root(&written));
    let (stale_dir, stale_name) = cache_file_parts(&cache.cache_dir, &key, "git.oldbg.ansi");
    let earlier_agents = stale_dir.join(stale_name);
    std::fs::write(&earlier_agents, "old").expect("an earlier agent's entry");

    cache.begin_render_epoch();
    // Refreshes after the re-render: one status changed, one did not.
    let publish = |repo: &Path, status: &RepositoryStatus| {
        let newest = || Some(status.clone());
        let cached = CachedStatus {
            status,
            newest: &newest,
        };
        cache
            .publish_git_reading(repo, cached, &config, None, || {
                (Arc::clone(&theme), palette.clone())
            })
            .expect("publish")
    };
    assert!(publish(&written, &dirty), "control: the refresh writes");
    assert!(
        !publish(&confirmed, &clean),
        "control: the refresh confirms"
    );
    cache.remove_git_rendered_before_epoch();

    assert!(
        !write(&written, &dirty),
        "what the refresh wrote in the epoch must stay"
    );
    assert!(
        !write(&confirmed, &clean),
        "what the refresh confirmed in the epoch must stay"
    );
    assert!(
        !earlier_agents.exists(),
        "a file no write record names was rendered before the epoch"
    );
    assert!(
        write(&untouched, &clean),
        "a repository nothing wrote in the epoch must lose its entries"
    );
}
