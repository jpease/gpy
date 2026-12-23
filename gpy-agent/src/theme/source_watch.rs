//! The watches and reload registrations the active theme's files need beyond
//! the always-watched user themes directory.

use crate::debug_log;
use crate::theme::overlay::ThemeChain;
use crate::watcher::{ReloadKind, WatchCoordinator, WatchRegistry};
use std::path::{Path, PathBuf};

/// A path to watch for the active chain.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SourceWatch {
    path: PathBuf,
    /// Whether changes below `path` must be registered as theme changes: a
    /// theme directory outside the config root, which nothing else registers.
    register: bool,
}

/// A [`SourceWatch`] in place, with the reload spellings registered for it.
#[derive(Debug)]
pub(super) struct ArmedSource {
    watch: SourceWatch,
    spellings: Vec<PathBuf>,
}

/// Whether `dir` lies outside `config_root`, as named or once links are
/// resolved (a plugin linked into the config root). Always, without a root.
fn is_outside(dir: &Path, config_root: Option<&Path>) -> bool {
    let Some(root) = config_root else {
        return true;
    };
    if !dir.starts_with(root) {
        return true;
    }
    match (std::fs::canonicalize(dir), std::fs::canonicalize(root)) {
        (Ok(real_dir), Ok(real_root)) => !real_dir.starts_with(real_root),
        _ => false,
    }
}

/// Watches `chain` needs beyond the always-watched user themes dir (none
/// without a config root): the directory of each file outside it (a plugin's
/// `themes/`), and each file on disk, since some notify backends report
/// truncate/write saves only on a file watch.
pub(super) fn wanted_watches(chain: &ThemeChain, config_root: Option<&Path>) -> Vec<SourceWatch> {
    let user_themes_dir = config_root.map(|root| root.join("themes"));
    let mut wanted: Vec<SourceWatch> = Vec::new();
    let mut want = |path: &Path, register: bool| {
        if !wanted.iter().any(|known| known.path == path) {
            wanted.push(SourceWatch {
                path: path.to_path_buf(),
                register,
            });
        }
    };
    for link in chain.iter() {
        if let Some(dir) = link.path.parent()
            && Some(dir) != user_themes_dir.as_deref()
        {
            want(dir, is_outside(dir, config_root));
        }
        if link.on_disk {
            want(&link.path, false);
        }
    }
    wanted
}

/// Make `armed` match `wanted` on `coordinator` and its registry, releasing
/// stale watches first. A watch that fails is logged and left out of `armed`.
pub(super) fn rearm(
    coordinator: &mut WatchCoordinator,
    armed: &mut Vec<ArmedSource>,
    wanted: Vec<SourceWatch>,
) {
    for stale in armed.extract_if(.., |source| !wanted.contains(&source.watch)) {
        if let Err(e) = coordinator.unwatch_directory(&stale.watch.path) {
            debug_log!(
                "theme",
                "Failed to unwatch {}: {e}",
                stale.watch.path.display()
            );
        }
        unregister(coordinator.registry(), [stale]);
    }
    for watch in wanted {
        if armed.iter().any(|source| source.watch == watch) {
            continue;
        }
        if let Err(e) = coordinator.watch_directory(&watch.path) {
            debug_log!("theme", "Failed to watch {}: {e}", watch.path.display());
            continue;
        }
        let spellings = if watch.register {
            coordinator
                .registry()
                .register_reload_path(&watch.path, ReloadKind::Theme)
        } else {
            Vec::new()
        };
        armed.push(ArmedSource { watch, spellings });
    }
}

/// Drop the reload registrations of `sources`.
pub(super) fn unregister(registry: &WatchRegistry, sources: impl IntoIterator<Item = ArmedSource>) {
    for spelling in sources.into_iter().flat_map(|source| source.spellings) {
        registry.unregister_reload_path(&spelling);
    }
}
