//! Render epochs: a git write whose inputs predate a reload's re-render.

use super::git_bg_tests::{cache_with_repo, clean_status};
use super::*;
use crate::git::RepositoryState;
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

    cache
        .publish_git_reading(&repo, &refreshed, &before, None, read_inputs)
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
