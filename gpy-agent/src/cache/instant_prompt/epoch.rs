//! Render epochs: git entries rendered with inputs read before a reload
//! re-rendered them never land after it.

use super::key::{find_project_root, path_to_cache_key};
use super::name::CacheKind;
use super::{InstantPromptCache, render_all_dialects};
use crate::Result;
use crate::config::Config;
use crate::git::RepositoryStatus;
use crate::ipc::Response;
use crate::palette::PaletteCache;
use crate::sync_ext::MutexExt;
use crate::template::Palette;
use crate::theme::{ThemeConfig, ThemeManager};
use std::path::Path;
use std::sync::Arc;

/// The render inputs of the git entries since the latest reload re-rendered
/// them.
///
/// Invariant: once a reload has begun an epoch
/// ([`InstantPromptCache::begin_render_epoch`]), no git entry is written with
/// render inputs read before it began. The reload begins its epoch after it
/// has swapped in its theme and palette and adopted its config, and before it
/// re-renders or deletes any entry. A refresh
/// ([`InstantPromptCache::publish_git`]) takes the epoch before it reads the
/// theme and palette, and each file it writes is checked against the epoch
/// under the `last_written` lock, which the reload's own writes and
/// deletions take too. A refresh whose epoch has ended renders again with
/// the new epoch's inputs instead of dropping its write, so its status is
/// still published.
///
/// The epoch holds the config because a config reload re-renders before the
/// [`ConfigManager`](crate::config::manager::ConfigManager) stores the new
/// config: until it does, the manager returns the old one, and a refresh
/// that took its config before the reload holds the old one for as long as
/// its scan runs. Every accepted config reload adopts its config
/// ([`InstantPromptCache::adopt_render_config`]), including one that changes
/// nothing rendered and so begins no epoch, so the epoch's config is never
/// older than the manager's.
#[derive(Clone, Default)]
pub(super) struct RenderEpoch {
    /// Advanced by each [`InstantPromptCache::begin_render_epoch`].
    pub(super) generation: u64,
    /// The config of the latest accepted config reload; `None` before the
    /// first, while each writer's own config is current.
    pub(super) config: Option<Arc<Config>>,
}

/// What a git write renders with. `generation` is the render epoch its
/// inputs were read in, checked by every file it writes; `None` writes
/// unchecked (see [`InstantPromptCache::write_git`]).
pub(super) struct GitRendering<'a> {
    pub(super) generation: Option<u64>,
    pub(super) config: &'a Config,
    pub(super) theme: &'a ThemeConfig,
    pub(super) palette: &'a Palette,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the render-epoch methods live in their own submodule of the instant cache"
)]
impl InstantPromptCache {
    /// Begin a render epoch for a reload about to re-render the git entries
    /// with the theme, palette and config now active; see [`RenderEpoch`].
    /// Call it after swapping those in and before re-rendering or deleting
    /// any entry, from one reload at a time.
    pub fn begin_render_epoch(&self) {
        let mut cache = self.last_written.lock_or_recover();
        cache.epoch.generation = cache.epoch.generation.wrapping_add(1);
    }

    /// Render git entries with `config` from now on, for a config reload the
    /// manager is about to store; see [`RenderEpoch`]. Begins no epoch: a
    /// reload that changes what is rendered also calls
    /// [`Self::begin_render_epoch`]. Call it for every accepted config
    /// reload, from one reload at a time.
    pub fn adopt_render_config(&self, config: &Config) {
        let adopted = Arc::new(config.clone());
        self.last_written.lock_or_recover().epoch.config = Some(adopted);
    }

    /// The config git entries are rendered with: the one the latest config
    /// reload adopted, else `fallback`.
    #[must_use]
    pub fn render_config(&self, fallback: Arc<Config>) -> Arc<Config> {
        self.render_epoch().config.unwrap_or(fallback)
    }

    /// The current render epoch.
    pub(super) fn render_epoch(&self) -> RenderEpoch {
        self.last_written.lock_or_recover().epoch.clone()
    }

    /// Write `status` as every git variant, dialect and known `prev_bg`
    /// context of the repository at `path`, rendered with the inputs current
    /// at write time: the active theme and palette, and the config of the
    /// latest config reload, else `config`. Returns `true` when any content
    /// changed. A reload that re-renders meanwhile makes it render again with
    /// that reload's inputs; see [`RenderEpoch`].
    ///
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub fn publish_git(
        &self,
        path: &Path,
        status: &RepositoryStatus,
        config: &Config,
        theme_manager: &ThemeManager,
        palette_cache: &PaletteCache,
        prev_bg: Option<&str>,
    ) -> Result<bool> {
        self.publish_git_reading(path, status, config, prev_bg, || {
            (theme_manager.get(), palette_cache.get())
        })
    }

    /// [`Self::publish_git`] with the theme and palette from `read_inputs`,
    /// called once per attempt after the attempt has taken its epoch.
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub(super) fn publish_git_reading(
        &self,
        path: &Path,
        status: &RepositoryStatus,
        config: &Config,
        prev_bg: Option<&str>,
        mut read_inputs: impl FnMut() -> (Arc<ThemeConfig>, Palette),
    ) -> Result<bool> {
        loop {
            let epoch = self.render_epoch();
            let (theme, palette) = read_inputs();
            let rendering = GitRendering {
                generation: Some(epoch.generation),
                config: epoch.config.as_deref().unwrap_or(config),
                theme: &theme,
                palette: &palette,
            };
            let changed = self.write_git_as(path, status, &rendering, prev_bg)?;
            // Unchanged: no file was refused. Moved: a reload began meanwhile,
            // so render again with its inputs.
            if self.last_written.lock_or_recover().epoch.generation == epoch.generation {
                return Ok(changed);
            }
        }
    }

    /// [`Self::write_git`] with `rendering`, skipping each file write its
    /// generation no longer matches.
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub(super) fn write_git_as(
        &self,
        path: &Path,
        status: &RepositoryStatus,
        rendering: &GitRendering<'_>,
        prev_bg: Option<&str>,
    ) -> Result<bool> {
        let &GitRendering {
            generation,
            config,
            theme,
            palette,
        } = rendering;
        let key = path_to_cache_key(&find_project_root(path));
        let rendered = if config.git.show_upstream {
            status.clone()
        } else {
            status.clone().without_upstream()
        };
        // Before the variants: a shell woken by their write finds the colour.
        let bg_changed = self.write_git_bg(&key, &rendered, rendering);
        let response = Response::RepositoryStatus(rendered);
        let variants_changed = self.write_variants(
            &key,
            CacheKind::Git,
            prev_bg,
            generation,
            |position, prev_bg_color| {
                render_all_dialects(&response, config, theme, palette, position, prev_bg_color)
            },
        )?;
        Ok(bg_changed || variants_changed)
    }
}
