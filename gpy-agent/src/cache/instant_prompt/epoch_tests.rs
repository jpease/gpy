//! Render epochs: a git write whose inputs predate a reload's re-render.

use super::git_bg_tests::{cache_with_repo, clean_status};
use super::*;
use crate::theme::ThemeManager;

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

    cache.begin_render_epoch(&config);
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
