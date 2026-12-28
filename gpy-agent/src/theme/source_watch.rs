//! The watches and reload registrations behind theme hot reload: the user
//! themes directory and what the active theme's files need beyond it.

use crate::debug_log;
use crate::theme::overlay::ThemeChain;
use crate::watcher::dir_identity::DirState;
use crate::watcher::hot_reload::{CanonicalTarget, is_dangling};
use crate::watcher::{FileEvent, ReloadKind, WatchCoordinator, WatchRegistry};
use std::path::{Path, PathBuf};

/// A path to watch for the active chain.
#[derive(Debug, PartialEq, Eq)]
struct SourceWatch {
    /// Its directory's links are resolved, so a moved directory gives another
    /// path and the watch on the old one can still be named.
    path: PathBuf,
    /// Whether `path` is a directory watched only for the link target in it,
    /// so shallowly.
    target_dir: bool,
    /// The path to register as a theme source, where nothing else does: a
    /// directory outside the config root, or a link's target file.
    register: Option<PathBuf>,
}

/// A [`SourceWatch`] in place, with the reload spellings registered for it.
#[derive(Debug)]
struct ArmedSource {
    watch: SourceWatch,
    /// The directory the watch is on; `None` for a file. A file needs none:
    /// where a watch stays with a replaced file (inotify), its directory's
    /// watch reports the new one.
    dir: Option<DirState>,
    spellings: Vec<PathBuf>,
}

impl ArmedSource {
    /// Whether another directory is now where the watched one was. A missing
    /// one does not count: a watch by path still sees it return.
    fn is_replaced(&self) -> bool {
        self.dir.is_some()
            && DirState::read(&self.watch.path)
                .is_some_and(|now| DirState::moved(self.dir.as_ref(), Some(&now)))
    }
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
/// truncate/write saves only on a file watch. For a symlink to another
/// directory, that directory instead: a save that replaces the target, or
/// another target, would leave a watch on the link behind.
fn wanted_watches(chain: &ThemeChain, config_root: Option<&Path>) -> Vec<SourceWatch> {
    let user_themes_dir = config_root.map(|root| root.join("themes"));
    let mut wanted: Vec<SourceWatch> = Vec::new();
    let mut want = |path: PathBuf, target_dir: bool, register: Option<PathBuf>| {
        let source = SourceWatch {
            path,
            target_dir,
            register,
        };
        if !wanted.contains(&source) {
            wanted.push(source);
        }
    };
    for link in chain.iter() {
        let Some((dir, name)) = link.path.parent().zip(link.path.file_name()) else {
            continue;
        };
        let real_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let entry = real_dir.join(name);
        if Some(dir) != user_themes_dir.as_deref() {
            let register = is_outside(dir, config_root).then(|| dir.to_path_buf());
            want(real_dir, false, register);
        }
        if link.on_disk {
            match CanonicalTarget::resolve(&link.path) {
                Some(CanonicalTarget {
                    file,
                    watch_dir: Some(target_dir),
                }) => want(target_dir, true, Some(file)),
                _ => want(entry, false, None),
            }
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
    /// and retried on the next call. While a link of the chain dangles,
    /// nothing is released, so its target is seen to return.
    pub(super) fn follow(&mut self, coordinator: &mut WatchCoordinator, chain: &ThemeChain) {
        let config_root = crate::paths::config_root().ok();
        self.follow_below(coordinator, chain, config_root.as_deref());
    }

    /// [`follow`](Self::follow) with the config root given.
    fn follow_below(
        &mut self,
        coordinator: &mut WatchCoordinator,
        chain: &ThemeChain,
        config_root: Option<&Path>,
    ) {
        self.follow_themes_dir(coordinator, config_root);
        let wanted = wanted_watches(chain, config_root);
        if !chain.iter().any(|link| is_dangling(&link.path)) {
            self.release_except(coordinator, &wanted);
        }
        // Even one not wanted while a link dangles: its target returns there.
        let replaced = self.release(coordinator, ArmedSource::is_replaced);
        self.acquire(coordinator, replaced);
        self.acquire(coordinator, wanted);
    }

    /// Whether `event` is only about other files beside a link's target,
    /// whose directory (perhaps the home directory) is busy with them.
    pub(super) fn is_unrelated(&self, event: &FileEvent) -> bool {
        let paths = match event {
            FileEvent::Git { paths } => paths.as_slice().unwrap_or_default(),
            FileEvent::Language { path } => std::slice::from_ref(path),
            FileEvent::Config { .. } | FileEvent::Theme { .. } => &[],
        };
        let beside_a_target = |path: &PathBuf| {
            self.sources.iter().any(|source| {
                source.watch.target_dir && path.parent() == Some(source.watch.path.as_path())
            })
        };
        let below_a_source = |path: &PathBuf| {
            let themes_dir = self.themes_dir.iter().map(|dir| &dir.canonical);
            self.sources
                .iter()
                .filter(|source| !source.watch.target_dir)
                .map(|source| &source.watch.path)
                .chain(themes_dir)
                .any(|watched| path.starts_with(watched))
        };
        !paths.is_empty()
            && paths
                .iter()
                .all(|path| beside_a_target(path) && !below_a_source(path))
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
        self.release_except(coordinator, &[]);
        if let Some(old) = self.themes_dir.take() {
            unwatch(coordinator, &old.canonical, false);
        }
        if let Some(state) = now
            && watch(coordinator, &state.canonical, false)
        {
            self.themes_dir = Some(state);
        }
    }

    /// Release every source watch not in `wanted`.
    fn release_except(&mut self, coordinator: &mut WatchCoordinator, wanted: &[SourceWatch]) {
        self.release(coordinator, |source| !wanted.contains(&source.watch));
    }

    /// Release every source watch that `is_stale`; returns what they were.
    /// All go before any is armed again: two may share one OS watch.
    fn release(
        &mut self,
        coordinator: &mut WatchCoordinator,
        is_stale: impl Fn(&ArmedSource) -> bool,
    ) -> Vec<SourceWatch> {
        let released: Vec<ArmedSource> = self
            .sources
            .extract_if(.., |source| is_stale(source))
            .collect();
        for stale in &released {
            unwatch(coordinator, &stale.watch.path, stale.watch.target_dir);
            self.unregister_unused(coordinator.registry(), &stale.spellings);
        }
        released.into_iter().map(|source| source.watch).collect()
    }

    /// Register and watch whatever of `wanted` is not armed yet. Registered
    /// first: the polling backend decides while arming which directories below
    /// a source to leave out as ignored.
    fn acquire(&mut self, coordinator: &mut WatchCoordinator, wanted: Vec<SourceWatch>) {
        for source in wanted {
            if self.sources.iter().any(|armed| armed.watch == source) {
                continue;
            }
            let spellings = source.register.as_ref().map_or_default(|path| {
                coordinator
                    .registry()
                    .register_reload_path(path, ReloadKind::Theme)
            });
            // Read before arming: a directory replaced in between then
            // counts as moved, and the next call arms it again.
            let dir = DirState::read(&source.path);
            if !watch(coordinator, &source.path, source.target_dir) {
                self.unregister_unused(coordinator.registry(), &spellings);
                continue;
            }
            self.sources.push(ArmedSource {
                watch: source,
                dir,
                spellings,
            });
        }
    }

    /// Drop the reload spellings among `stale` that no source holds now; two
    /// sources may lead to one directory.
    fn unregister_unused(&self, registry: &WatchRegistry, stale: &[PathBuf]) {
        for spelling in stale {
            if !self
                .sources
                .iter()
                .any(|source| source.spellings.contains(spelling))
            {
                registry.unregister_reload_path(spelling);
            }
        }
    }

    /// Drop every registration; the watches go with their coordinator.
    pub(super) fn unregister(self, registry: &WatchRegistry) {
        for spelling in self.sources.iter().flat_map(|source| &source.spellings) {
            registry.unregister_reload_path(spelling);
        }
    }
}

/// Watch `path`, recursively unless `shallow`; whether that worked.
fn watch(coordinator: &mut WatchCoordinator, path: &Path, shallow: bool) -> bool {
    let watched = if shallow {
        coordinator.watch_directory_shallow(path)
    } else {
        coordinator.watch_directory(path)
    };
    watched
        .inspect_err(|e| debug_log!("theme", "Failed to watch {}: {e}", path.display()))
        .is_ok()
}

/// Undo one [`watch`] of `path` in the same mode.
fn unwatch(coordinator: &mut WatchCoordinator, path: &Path, shallow: bool) {
    let released = if shallow {
        coordinator.unwatch_directory_shallow(path)
    } else {
        coordinator.unwatch_directory(path)
    };
    if let Err(e) = released {
        debug_log!("theme", "Failed to unwatch {}: {e}", path.display());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::{SourceWatch, SourceWatches, wanted_watches};
    use crate::theme::overlay::load_path;
    use crate::theme::user_copy::builtin_content;
    use crate::watcher::dir_identity::DirState;
    use crate::watcher::{ReloadKind, WatchCoordinator};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn polling_coordinator() -> WatchCoordinator {
        WatchCoordinator::new_polling(
            Duration::from_millis(50),
            Box::new(|_event| {}),
            Duration::from_secs(60),
        )
        .expect("coordinator")
    }

    /// The source a plugin's `themes` directory at `path`, reached as `named`, is.
    fn themes_dir(path: &Path, named: &Path) -> SourceWatch {
        SourceWatch {
            path: path.to_path_buf(),
            target_dir: false,
            register: Some(named.to_path_buf()),
        }
    }

    /// Put a new directory at `dir`, as a plugin reinstall does.
    fn replace_dir(dir: &Path) {
        std::fs::rename(dir, dir.with_extension("bak")).expect("move the directory aside");
        std::fs::create_dir_all(dir).expect("create the new directory");
    }

    /// A source directory replaced at the same path is re-armed on the new
    /// one: a plugin's `themes`, and a linked theme's target directory, even
    /// while the link dangles because its target is not back yet.
    #[test]
    fn a_replaced_source_directory_is_armed_again() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let base = std::fs::canonicalize(temp_dir.path()).expect("canonical temp dir");
        let config_root = base.join("config/gpy");
        let themes = base.join("plugin/themes");
        let target = base.join("target");
        for dir in [&config_root, &themes, &target] {
            std::fs::create_dir_all(dir).expect("create dir");
        }
        let file = target.join("t.toml");
        std::fs::write(&file, builtin_content("default").expect("builtin")).expect("write theme");
        let link = themes.join("mine.toml");
        std::os::unix::fs::symlink(&file, &link).expect("link theme");
        let chain = load_path(&link).expect("load theme").chain;
        let mut coordinator = polling_coordinator();
        let mut watches = SourceWatches::default();
        watches.follow_below(&mut coordinator, &chain, Some(&config_root));

        replace_dir(&themes);
        replace_dir(&target);
        std::os::unix::fs::symlink(&file, &link).expect("link theme again");
        watches.follow_below(&mut coordinator, &chain, Some(&config_root));

        for dir in [&themes, &target] {
            let source = watches
                .sources
                .iter()
                .find(|source| source.watch.path == *dir)
                .expect("still a source");
            assert!(
                !DirState::moved(source.dir.as_ref(), DirState::read(dir).as_ref()),
                "{} is watched as it was before",
                dir.display()
            );
        }
        let registry = coordinator.registry();
        assert_eq!(registry.reload_kind(&themes), Some(ReloadKind::Theme));
        assert_eq!(registry.reload_kind(&file), Some(ReloadKind::Theme));
    }

    /// inotify watches stay with the directory they were armed on.
    #[cfg(target_os = "linux")]
    #[test]
    fn edits_in_a_replaced_plugin_directory_are_reported() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let base = std::fs::canonicalize(temp_dir.path()).expect("canonical temp dir");
        let config_root = base.join("config/gpy");
        let themes = base.join("plugin/themes");
        let theme = themes.join("mine.toml");
        let content = builtin_content("default").expect("builtin");
        std::fs::create_dir_all(&config_root).expect("config root");
        std::fs::create_dir_all(&themes).expect("themes dir");
        std::fs::write(&theme, content).expect("write theme");
        let chain = load_path(&theme).expect("load theme").chain;
        let (sender, events) = std::sync::mpsc::channel();
        let mut coordinator = WatchCoordinator::new(
            Duration::from_millis(50),
            Box::new(move |event| drop(sender.send(event))),
            None,
        )
        .expect("coordinator");
        let mut watches = SourceWatches::default();
        watches.follow_below(&mut coordinator, &chain, Some(&config_root));

        replace_dir(&base.join("plugin"));
        std::fs::create_dir_all(&themes).expect("new themes dir");
        std::fs::write(&theme, content).expect("write the new theme");
        watches.follow_below(&mut coordinator, &chain, Some(&config_root));
        std::fs::write(&theme, content).expect("edit the new theme");

        let event = events.recv_timeout(Duration::from_secs(10));
        assert!(event.is_ok(), "the edit was not reported");
    }

    /// The polling backend arms each directory on its own and leaves out the
    /// ignored ones, but none below a theme source.
    #[test]
    fn polled_theme_source_keeps_its_ignored_subdirectories() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let base = std::fs::canonicalize(temp_dir.path()).expect("canonical temp dir");
        let themes = base.join("plugin/themes");
        let ignored = themes.join("drafts");
        std::fs::create_dir_all(&ignored).expect("themes dir");
        std::fs::write(themes.join(".gitignore"), "drafts/\n").expect("write .gitignore");
        let theme = themes.join("mine.toml");
        std::fs::write(&theme, builtin_content("default").expect("builtin")).expect("write theme");
        let chain = load_path(&theme).expect("load theme").chain;
        let mut coordinator = polling_coordinator();

        SourceWatches::default().acquire(
            &mut coordinator,
            wanted_watches(&chain, Some(&base.join("config/gpy"))),
        );

        let polled = coordinator.held_watches().1;
        assert!(polled.contains_key(&themes), "polled: {polled:?}");
        assert!(polled.contains_key(&ignored), "polled: {polled:?}");
    }

    /// A source that cannot be watched is not left registered, and does not
    /// take a registration another source holds with it.
    #[test]
    fn failed_watch_undoes_its_own_registration_only() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let base = std::fs::canonicalize(temp_dir.path()).expect("canonical temp dir");
        let themes = base.join("themes");
        std::fs::create_dir_all(&themes).expect("themes dir");
        let missing = base.join("missing");
        let mut coordinator = polling_coordinator();
        let mut watches = SourceWatches::default();

        watches.acquire(
            &mut coordinator,
            vec![
                themes_dir(&themes, &themes),
                themes_dir(&missing, &missing),
                themes_dir(&missing, &themes),
            ],
        );

        let armed: Vec<&PathBuf> = watches.sources.iter().map(|s| &s.watch.path).collect();
        assert_eq!(armed, [&themes], "only the directory there is watched");
        let registry = coordinator.registry();
        assert_eq!(registry.reload_kind(&missing), None);
        assert_eq!(registry.reload_kind(&themes), Some(ReloadKind::Theme));
    }

    /// Two sources reached by different names share the canonical spelling;
    /// releasing one keeps it for the other.
    #[test]
    fn releasing_a_source_keeps_a_spelling_another_one_holds() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let base = std::fs::canonicalize(temp_dir.path()).expect("canonical temp dir");
        let themes = base.join("themes");
        let link = base.join("link");
        std::fs::create_dir_all(&themes).expect("themes dir");
        std::os::unix::fs::symlink(&themes, &link).expect("link themes");
        let mut coordinator = polling_coordinator();
        let mut watches = SourceWatches::default();
        watches.acquire(
            &mut coordinator,
            vec![themes_dir(&themes, &themes), themes_dir(&themes, &link)],
        );

        watches.release_except(&mut coordinator, &[themes_dir(&themes, &themes)]);

        let registry = coordinator.registry();
        assert_eq!(registry.reload_kind(&link), None);
        assert_eq!(registry.reload_kind(&themes), Some(ReloadKind::Theme));
    }
}
