//! The watches and reload registrations behind theme hot reload: the user
//! themes directory and what the active theme's files need beyond it.

use crate::debug_log;
use crate::theme::overlay::ThemeChain;
use crate::watcher::dir_identity::DirState;
use crate::watcher::{ReloadKind, WatchCoordinator, WatchRegistry};
use std::path::{Path, PathBuf};

/// A path to watch for the active chain.
#[derive(Debug, PartialEq, Eq)]
struct SourceWatch {
    /// Its directory's links are resolved, so a moved directory gives another
    /// path and the watch on the old one can still be named.
    path: PathBuf,
    /// The directory to register as a theme source: one outside the config
    /// root, which nothing else registers.
    register: Option<PathBuf>,
}

/// A [`SourceWatch`] in place, with the reload spellings registered for it.
#[derive(Debug)]
struct ArmedSource {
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
fn wanted_watches(chain: &ThemeChain, config_root: Option<&Path>) -> Vec<SourceWatch> {
    let user_themes_dir = config_root.map(|root| root.join("themes"));
    let mut wanted: Vec<SourceWatch> = Vec::new();
    let mut want = |path: PathBuf, register: Option<PathBuf>| {
        if !wanted.iter().any(|known| known.path == path) {
            wanted.push(SourceWatch { path, register });
        }
    };
    for link in chain.iter() {
        let Some((dir, name)) = link.path.parent().zip(link.path.file_name()) else {
            continue;
        };
        let real_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let file = real_dir.join(name);
        if Some(dir) != user_themes_dir.as_deref() {
            let register = is_outside(dir, config_root).then(|| dir.to_path_buf());
            want(real_dir, register);
        }
        if link.on_disk {
            want(file, None);
        }
    }
    wanted
}

/// Every watch and registration behind theme hot reload.
#[derive(Debug, Default)]
pub(super) struct SourceWatches {
    /// The user themes directory the recursive watch is on, if any.
    themes_dir: Option<DirState>,
    sources: Vec<ArmedSource>,
}

impl SourceWatches {
    /// Whether the user themes directory is being watched.
    pub(super) const fn has_themes_dir(&self) -> bool {
        self.themes_dir.is_some()
    }

    /// Bring the watches in line with the user themes directory now there and
    /// with `chain`, touching only what changed. A watch that fails is logged
    /// and retried on the next call.
    pub(super) fn follow(&mut self, coordinator: &mut WatchCoordinator, chain: &ThemeChain) {
        let config_root = crate::paths::config_root().ok();
        self.follow_themes_dir(coordinator, config_root.as_deref());
        self.follow_chain(coordinator, wanted_watches(chain, config_root.as_deref()));
    }

    /// Point the recursive watch at the user themes directory now there.
    fn follow_themes_dir(
        &mut self,
        coordinator: &mut WatchCoordinator,
        config_root: Option<&Path>,
    ) {
        let now = config_root.and_then(|root| DirState::read(&root.join("themes")));
        if !DirState::moved(self.themes_dir.as_ref(), now.as_ref()) {
            return;
        }
        // The watches of files below a replaced directory are stale too, even
        // where their paths are unchanged.
        self.follow_chain(coordinator, Vec::new());
        if let Some(old) = self.themes_dir.take() {
            unwatch(coordinator, &old.canonical);
        }
        if let Some(state) = now
            && watch(coordinator, &state.canonical)
        {
            self.themes_dir = Some(state);
        }
    }

    /// Make the source watches match `wanted`, releasing stale ones first.
    fn follow_chain(&mut self, coordinator: &mut WatchCoordinator, wanted: Vec<SourceWatch>) {
        for stale in self
            .sources
            .extract_if(.., |source| !wanted.contains(&source.watch))
        {
            unwatch(coordinator, &stale.watch.path);
            unregister(coordinator.registry(), &stale);
        }
        for source in wanted {
            if self.sources.iter().any(|armed| armed.watch == source)
                || !watch(coordinator, &source.path)
            {
                continue;
            }
            let spellings = source.register.as_ref().map_or_else(Vec::new, |dir| {
                coordinator
                    .registry()
                    .register_reload_path(dir, ReloadKind::Theme)
            });
            self.sources.push(ArmedSource {
                watch: source,
                spellings,
            });
        }
    }

    /// Drop every registration; the watches go with their coordinator.
    pub(super) fn unregister(self, registry: &WatchRegistry) {
        for source in &self.sources {
            unregister(registry, source);
        }
    }
}

fn unregister(registry: &WatchRegistry, source: &ArmedSource) {
    for spelling in &source.spellings {
        registry.unregister_reload_path(spelling);
    }
}

/// Watch `path` recursively; whether that worked.
fn watch(coordinator: &mut WatchCoordinator, path: &Path) -> bool {
    coordinator
        .watch_directory(path)
        .inspect_err(|e| debug_log!("theme", "Failed to watch {}: {e}", path.display()))
        .is_ok()
}

fn unwatch(coordinator: &mut WatchCoordinator, path: &Path) {
    if let Err(e) = coordinator.unwatch_directory(path) {
        debug_log!("theme", "Failed to unwatch {}: {e}", path.display());
    }
}
