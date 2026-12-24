//! The directories and files whose changes reload the config: what is
//! watched, what is registered for classification, and following both when a
//! directory or a link moves.

use crate::config::location::resolve_active_config;
use crate::sync_ext::MutexExt;
use crate::watcher::dir_identity::DirState;
use crate::watcher::hot_reload::{CanonicalTarget, is_dangling};
use crate::watcher::{ReloadKind, WatchCoordinator, WatchRegistry};
use crate::{Error, Result, debug_log};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// `path` with its directory's links resolved but not its own: how the OS
/// reports an entry that does not exist yet, or that is itself a link.
fn dir_canonical_spelling(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    Some(std::fs::canonicalize(path.parent()?).ok()?.join(name))
}

/// Register the `gpy` directory `dir` as a reload path, as spelled and with
/// its parent's links resolved; returns the spellings stored.
fn register_gpy_dir(registry: &WatchRegistry, dir: &Path) -> Vec<PathBuf> {
    [Some(dir.to_path_buf()), dir_canonical_spelling(dir)]
        .iter()
        .flatten()
        .flat_map(|path| registry.register_reload_path(path, ReloadKind::Config))
        .collect()
}

/// A dedicated `gpy` directory, watched recursively, and shallowly from its
/// parent, which alone reports that it was moved, relinked or replaced.
#[derive(Debug)]
struct GpyDir {
    path: PathBuf,
    /// The directory the recursive watch is on; `None` while it is missing.
    armed: Option<DirState>,
    /// Reload spellings registered for it, `path` itself included.
    spellings: Vec<PathBuf>,
}

/// Every watch and registration behind config hot reload. Registrations are
/// kept as the spellings stored, which a moved path no longer yields.
pub(super) struct ConfigWatches {
    registry: Arc<WatchRegistry>,
    candidates: Arc<[PathBuf]>,
    candidate_spellings: Vec<PathBuf>,
    /// Where the active palette file is looked up, if anywhere.
    config_root: Option<PathBuf>,
    gpy_dirs: Vec<GpyDir>,
    /// Targets of the active config and palette files that are symlinks; one
    /// whose directory could not be watched is not listed, so it is retried.
    targets: Vec<CanonicalTarget>,
}

impl ConfigWatches {
    /// Watch every candidate's parent (see [`Self::watch_dir`]), and
    /// `config_root` when it is none of them. The first is created if missing
    /// (`config set` writes there), others only if absolute and existing. One
    /// directory failing does not disable the rest. Then follow the links of
    /// the active config file and of `palette` below `config_root`.
    ///
    /// # Errors
    /// Returns the first failure only when no directory could be watched.
    pub(super) fn arm(
        coordinator: &mut WatchCoordinator,
        candidates: &Arc<[PathBuf]>,
        config_root: Option<&Path>,
        palette: &str,
    ) -> Result<Self> {
        let mut watches = Self {
            registry: Arc::clone(coordinator.registry()),
            candidates: Arc::clone(candidates),
            candidate_spellings: Vec::new(),
            config_root: config_root.map(Path::to_path_buf),
            gpy_dirs: Vec::new(),
            targets: Vec::new(),
        };
        let mut armed_dirs: Vec<&Path> = Vec::new();
        let mut first_error: Option<Error> = None;
        let parents = candidates.iter().map(|candidate| candidate.parent());
        for (index, dir) in parents.chain([config_root]).enumerate() {
            let Some(parent) = dir else {
                continue;
            };
            if armed_dirs.contains(&parent) {
                continue;
            }
            let armed = if index == 0 {
                ensure_config_directory_exists(parent)
                    .and_then(|()| watches.watch_dir(coordinator, parent))
            } else if parent.is_absolute() && parent.is_dir() {
                watches.watch_dir(coordinator, parent)
            } else {
                continue;
            };
            match armed {
                Ok(()) => armed_dirs.push(parent),
                Err(e) => {
                    crate::warn_log!(
                        "config",
                        "Cannot watch {} for config changes: {e}",
                        parent.display()
                    );
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
            }
        }
        if let Some(error) = first_error
            && armed_dirs.is_empty()
        {
            return Err(error);
        }
        watches.register_paths();
        watches.follow_targets(coordinator, palette);
        Ok(watches)
    }

    /// Watch `dir`: recursively when it is a dedicated `gpy` config root, so
    /// edits under `palettes/` and `themes/` reload too; shallowly otherwise,
    /// so a `GPY_CONFIG_PATH` in `$HOME` or `/tmp` never arms a recursive
    /// watch there. A recursively watched directory is registered as a reload
    /// path, so git ignore rules and `git.watch_worktree` never hide an edit.
    /// It is registered before it is armed: the polling backend decides while
    /// arming which directories below it to leave out as ignored.
    ///
    /// # Errors
    /// Returns an error if `dir` cannot be watched.
    fn watch_dir(&mut self, coordinator: &mut WatchCoordinator, dir: &Path) -> Result<()> {
        if dir.file_name().is_none_or(|name| name != "gpy") {
            return coordinator.watch_directory_shallow(dir);
        }
        let state = DirState::read(dir)
            .ok_or_else(|| Error::config(format!("{} is not a directory", dir.display())))?;
        let spellings = register_gpy_dir(&self.registry, dir);
        if let Err(e) = coordinator.watch_directory(&state.canonical) {
            self.unregister_unused(&spellings);
            return Err(e);
        }
        if let Some(parent) = dir.parent()
            && let Err(e) = coordinator.watch_directory_shallow(parent)
        {
            debug_log!(
                "config",
                "Cannot watch {}; moving {} will not be noticed: {e}",
                parent.display(),
                dir.display()
            );
        }
        self.gpy_dirs.push(GpyDir {
            path: dir.to_path_buf(),
            armed: Some(state),
            spellings,
        });
        Ok(())
    }

    /// Drop the reload spellings among `stale` that no `gpy` directory holds
    /// now; two directories may share a target.
    fn unregister_unused(&self, stale: &[PathBuf]) {
        for spelling in stale {
            if !self
                .gpy_dirs
                .iter()
                .any(|dir| dir.spellings.contains(spelling))
            {
                self.registry.unregister_reload_path(spelling);
            }
        }
    }

    /// Register the candidates and the `gpy` directories under the spellings
    /// they have now, dropping those they no longer have.
    fn register_paths(&mut self) {
        let mut candidate_spellings = Vec::new();
        for candidate in self.candidates.iter() {
            candidate_spellings.extend(self.registry.register_config_path(candidate));
            if let Some(canonical) = dir_canonical_spelling(candidate) {
                candidate_spellings.extend(self.registry.register_config_path(&canonical));
            }
        }
        let stale = std::mem::replace(&mut self.candidate_spellings, candidate_spellings);
        for spelling in &stale {
            if !self.candidate_spellings.contains(spelling) {
                self.registry.unregister_config_path(spelling);
            }
        }

        let mut dir_stale = Vec::new();
        for dir in &mut self.gpy_dirs {
            let spellings = register_gpy_dir(&self.registry, &dir.path);
            dir_stale.append(&mut std::mem::replace(&mut dir.spellings, spellings));
        }
        self.unregister_unused(&dir_stale);
    }

    /// Point the recursive watch of each `gpy` directory that was moved,
    /// relinked, replaced, deleted or created at the directory there now. A
    /// missing one stays unarmed; its parent reports its return. Nothing is
    /// re-armed without a change: each added path rebuilds the `FSEvents`
    /// stream on macOS.
    fn follow_dirs(&mut self, coordinator: &mut WatchCoordinator) {
        // Each moved directory, with what is there now.
        let mut moved: Vec<(usize, Option<DirState>)> = Vec::new();
        for (index, dir) in self.gpy_dirs.iter_mut().enumerate() {
            let now = DirState::read(&dir.path);
            if !DirState::moved(dir.armed.as_ref(), now.as_ref()) {
                continue;
            }
            if let Some(old) = dir.armed.take()
                && let Err(e) = coordinator.unwatch_directory(&old.canonical)
            {
                debug_log!(
                    "config",
                    "Failed to unwatch {}: {e}",
                    old.canonical.display()
                );
            }
            moved.push((index, now));
        }
        if moved.is_empty() {
            return;
        }
        // Before arming, as in `watch_dir`.
        self.register_paths();
        for (index, now) in moved {
            let Some(state) = now else {
                continue;
            };
            match coordinator.watch_directory(&state.canonical) {
                Ok(()) => {
                    if let Some(dir) = self.gpy_dirs.get_mut(index) {
                        dir.armed = Some(state);
                    }
                }
                Err(e) => {
                    crate::warn_log!(
                        "config",
                        "Cannot watch {} for config changes: {e}",
                        state.canonical.display()
                    );
                }
            }
        }
    }

    /// Track the symlink targets of the active config file and of `palette`:
    /// a write through a link lands in the target's directory, which the
    /// link's own never reports. Changes nothing unless a target moved, except
    /// that a target gone missing stays tracked, to see it return.
    fn follow_targets(&mut self, coordinator: &mut WatchCoordinator, palette: &str) {
        let config_file = resolve_active_config(&self.candidates).map(|(path, _existing)| path);
        let palette_file = self
            .config_root
            .as_ref()
            .map(|root| root.join("palettes").join(format!("{palette}.toml")));
        let links: Vec<PathBuf> = config_file.into_iter().chain(palette_file).collect();
        let wanted: Vec<CanonicalTarget> = links
            .iter()
            .filter_map(|link| CanonicalTarget::resolve(link))
            .collect();

        let mut changed = false;
        if !links.iter().any(|link| is_dangling(link)) {
            for old in self
                .targets
                .extract_if(.., |target| !wanted.contains(target))
            {
                changed = true;
                self.registry.unregister_reload_path(&old.file);
                if let Some(dir) = &old.watch_dir
                    && let Err(e) = coordinator.unwatch_directory_shallow(dir)
                {
                    debug_log!("config", "Failed to unwatch {}: {e}", dir.display());
                }
            }
        }
        for target in wanted {
            if self.targets.contains(&target) {
                continue;
            }
            if let Some(dir) = &target.watch_dir
                && let Err(e) = coordinator.watch_directory_shallow(dir)
            {
                debug_log!("config", "Failed to watch {}: {e}", dir.display());
                continue;
            }
            changed = true;
            // One spelling: the file is canonical.
            let _ = self
                .registry
                .register_reload_path(&target.file, ReloadKind::Config);
            self.targets.push(target);
        }
        if changed {
            // A candidate is also registered under what it resolved to.
            self.register_paths();
        }
    }

    /// Follow every directory and link that moved, from a reload callback;
    /// `palette` names the active palette.
    pub(super) fn follow(
        watches: &Mutex<Option<Self>>,
        slot: &Mutex<Option<WatchCoordinator>>,
        palette: &str,
    ) {
        // Taken first, so a concurrent callback waits instead of skipping.
        let mut guard = watches.lock_or_recover();
        let Some(current) = guard.as_mut() else {
            return;
        };
        // `stop` holds this lock while joining the thread we run on.
        let Ok(mut running) = slot.try_lock() else {
            return;
        };
        if let Some(coordinator) = running.as_mut() {
            current.follow_dirs(coordinator);
            current.follow_targets(coordinator, palette);
        }
    }

    /// Drop every registration; the watches go with their coordinator.
    pub(super) fn unregister(self) {
        for spelling in &self.candidate_spellings {
            self.registry.unregister_config_path(spelling);
        }
        for target in &self.targets {
            self.registry.unregister_reload_path(&target.file);
        }
        for spelling in self.gpy_dirs.iter().flat_map(|dir| &dir.spellings) {
            self.registry.unregister_reload_path(spelling);
        }
    }
}

/// # Errors
/// Returns an error if the directory cannot be created.
fn ensure_config_directory_exists(parent: &Path) -> Result<()> {
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|e| {
            Error::config(format!(
                "Failed to create config directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::ConfigWatches;
    use crate::watcher::WatchCoordinator;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    /// A `gpy` directory at `path` whose own `.gitignore` ignores everything
    /// in it; returns its `palettes` directory, canonical.
    fn ignored_gpy_dir(path: &Path) -> PathBuf {
        std::fs::create_dir_all(path.join("palettes")).expect("palettes dir");
        std::fs::write(path.join(".gitignore"), "*\n").expect("write .gitignore");
        std::fs::canonicalize(path.join("palettes")).expect("canonical palettes dir")
    }

    fn polling_coordinator() -> WatchCoordinator {
        WatchCoordinator::new_polling(
            Duration::from_millis(50),
            Box::new(|_event| {}),
            Duration::from_secs(60),
        )
        .expect("coordinator")
    }

    fn is_polled(coordinator: &WatchCoordinator, dir: &Path) -> bool {
        coordinator.held_watches().1.contains_key(dir)
    }

    /// The polling backend arms each directory on its own and leaves out the
    /// ignored ones, which must not cost the palettes their reload.
    #[test]
    fn polled_gpy_directory_keeps_its_ignored_subdirectories() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let gpy = temp_dir.path().join("gpy");
        let palettes = ignored_gpy_dir(&gpy);
        let mut coordinator = polling_coordinator();
        let candidates: Arc<[PathBuf]> = Arc::from([gpy.join("config.toml")]);

        let _watches = ConfigWatches::arm(&mut coordinator, &candidates, Some(&gpy), "mine")
            .expect("arm the config watches");

        assert!(is_polled(&coordinator, &palettes));
    }

    /// The same for the directory a relinked `gpy` leads to afterwards.
    #[test]
    fn polled_gpy_directory_keeps_its_ignored_subdirectories_after_a_relink() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let gpy = temp_dir.path().join("gpy");
        let first = temp_dir.path().join("first");
        let second = temp_dir.path().join("second");
        ignored_gpy_dir(&first);
        let palettes = ignored_gpy_dir(&second);
        std::os::unix::fs::symlink(&first, &gpy).expect("link gpy");
        let mut coordinator = polling_coordinator();
        let candidates: Arc<[PathBuf]> = Arc::from([gpy.join("config.toml")]);
        let mut watches = ConfigWatches::arm(&mut coordinator, &candidates, Some(&gpy), "mine")
            .expect("arm the config watches");

        std::fs::remove_file(&gpy).expect("unlink gpy");
        std::os::unix::fs::symlink(&second, &gpy).expect("relink gpy");
        watches.follow_dirs(&mut coordinator);

        assert!(is_polled(&coordinator, &palettes));
    }
}
