//! Configuration management with hot-reload: `ConfigManager` holds the live
//! `Arc<Config>` and swaps it atomically when a valid edit lands; invalid
//! edits keep the old config.

use crate::config::location::{get_config_paths, resolve_active_config};
use crate::config::watches::ConfigWatches;
use crate::config::{Config, loader::load_config_from_file};
use crate::sync_ext::{MutexExt, RwLockExt};
use crate::watcher::hot_reload::{HotReloadSlot, PollTarget};
use crate::watcher::{FileEvent, WatchCoordinator, WatchRegistry};
use crate::{Error, Result, debug_log};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Runs before a reload commits; an error aborts it and keeps the old config.
pub type ConfigReloadCallback = Arc<dyn Fn(&Config, &Config) -> Result<()> + Send + Sync>;

/// Thread-safe configuration with optional hot-reload.
pub struct ConfigManager {
    /// Candidates, highest priority first; re-resolved on every reload.
    candidates: Arc<[PathBuf]>,
    /// Where user palettes, themes and plugins live, watched even when no
    /// candidate is in it (`GPY_CONFIG_PATH`). `None` for a manager built from
    /// explicit paths, which must not touch the user's config.
    config_root: Option<PathBuf>,
    config: Arc<RwLock<Arc<Config>>>,
    hot_reload: HotReloadSlot,
    /// Invoked before committing a reload as (old, new).
    on_reload: Arc<Mutex<Option<ConfigReloadCallback>>>,
    /// What is watched and registered while watching.
    watches: Arc<Mutex<Option<ConfigWatches>>>,
    /// Serializes reloads across read-old/callback/store-new. The CLI write
    /// and its IPC reload both fire; without this both run the callback against
    /// the same stale old config. `()` so a callback panic is recoverable.
    reload_gate: Arc<Mutex<()>>,
}

impl ConfigManager {
    /// Start on built-in defaults (no file read) but reload from the standard
    /// candidates; fallback when the startup config is invalid.
    ///
    /// # Errors
    /// Returns an error if no config path can be determined.
    pub fn with_defaults() -> Result<Self> {
        Self::from_config(Config::default())
    }

    /// Start on `config` (no file read) but reload from the standard candidates.
    ///
    /// # Errors
    /// Returns an error if no config path can be determined.
    pub fn from_config(config: Config) -> Result<Self> {
        let candidates = get_config_paths();
        Self::ensure_candidates(&candidates)?;
        Ok(Self::from_parts(candidates, config).in_standard_locations())
    }

    /// Create a new `ConfigManager` for a specific config file path.
    ///
    /// # Errors
    /// Returns an error if the file fails to parse.
    pub fn from_path<P: AsRef<Path>>(path: P) -> Result<Self> {
        Self::from_candidates(vec![path.as_ref().to_path_buf()])
    }

    /// Load the highest-priority existing candidate (or defaults).
    ///
    /// # Errors
    /// Returns an error if `candidates` is empty or the active file fails to load.
    pub fn from_candidates(candidates: Vec<PathBuf>) -> Result<Self> {
        Self::ensure_candidates(&candidates)?;
        let config = Self::load_resolved(&candidates)?;
        Ok(Self::from_parts(candidates, config))
    }

    /// Like [`from_candidates`](Self::from_candidates) but starts on defaults.
    ///
    /// # Errors
    /// Returns an error if `candidates` is empty.
    pub fn from_candidates_with_defaults(candidates: Vec<PathBuf>) -> Result<Self> {
        Self::ensure_candidates(&candidates)?;
        Ok(Self::from_parts(candidates, Config::default()))
    }

    /// Load from the standard locations (`GPY_CONFIG_PATH`, XDG, `~/.config`).
    ///
    /// # Errors
    /// Returns an error if a config file exists but is invalid.
    pub fn new() -> Result<Self> {
        Ok(Self::from_candidates(get_config_paths())?.in_standard_locations())
    }

    /// Also watch the user's config root.
    fn in_standard_locations(mut self) -> Self {
        self.config_root = crate::paths::config_root().ok();
        self
    }

    fn ensure_candidates(candidates: &[PathBuf]) -> Result<()> {
        if candidates.is_empty() {
            return Err(Error::config("No config paths available".to_owned()));
        }
        Ok(())
    }

    fn from_parts(candidates: Vec<PathBuf>, config: Config) -> Self {
        Self {
            candidates: Arc::from(candidates),
            config_root: None,
            config: Arc::new(RwLock::new(Arc::new(config))),
            // No candidate left means defaults, so the poller must see deletions.
            hot_reload: HotReloadSlot::new().reloading_on_missing(),
            on_reload: Arc::new(Mutex::new(None)),
            watches: Arc::new(Mutex::new(None)),
            reload_gate: Arc::new(Mutex::new(())),
        }
    }

    /// Set the callback run before each reload commits.
    pub fn set_reload_callback(&self, callback: ConfigReloadCallback) {
        *self.on_reload.lock_or_recover() = Some(callback);
    }

    /// Current config (cheap `Arc` clone).
    #[must_use]
    pub fn get(&self) -> Arc<Config> {
        Arc::clone(&self.config.read_or_recover())
    }

    /// Watch the config candidates with a private registry.
    ///
    /// # Errors
    /// Returns an error if the file watcher cannot be started.
    pub fn start_watching(&self, debounce_duration: Duration) -> Result<()> {
        self.start_watching_with(debounce_duration, &Arc::new(WatchRegistry::new()))
    }

    /// Watch the config candidates on a shared registry, so the repo watcher
    /// also classifies custom-named config files as config changes.
    ///
    /// # Errors
    /// Returns an error if the file watcher cannot be started.
    pub fn start_watching_with(
        &self,
        debounce_duration: Duration,
        registry: &Arc<WatchRegistry>,
    ) -> Result<()> {
        let started = self.hot_reload.start_watcher(|| {
            let on_reload_option = self.on_reload.lock_or_recover().clone();
            let follow: Box<dyn Fn() + Send + Sync + 'static> = {
                let slot = self.hot_reload.watcher_handle();
                let watches = Arc::clone(&self.watches);
                let config = Arc::clone(&self.config);
                Box::new(move || {
                    let active = Arc::clone(&config.read_or_recover());
                    ConfigWatches::follow(&watches, &slot, active.ui.palette.as_str());
                })
            };

            let reload_callback = Self::create_reload_callback(
                Arc::clone(&self.config),
                Arc::clone(&self.reload_gate),
                Arc::clone(&self.candidates),
                on_reload_option,
                follow,
            );

            // Never registers a repo itself; attribution uses the shared
            // registry's roots or the `.git` stat-walk fallback.
            let mut coordinator = WatchCoordinator::new(
                debounce_duration,
                reload_callback,
                Some(Arc::clone(registry)),
            )?;

            let watches = ConfigWatches::arm(
                &mut coordinator,
                &self.candidates,
                self.config_root.as_deref(),
                self.get().ui.palette.as_str(),
            )?;
            *self.watches.lock_or_recover() = Some(watches);
            Ok(coordinator)
        })?;

        if !started {
            debug_log!(
                "config",
                "ConfigManager already watching, ignoring start_watching call"
            );
            return Ok(());
        }

        debug_log!(
            "config",
            "Started watching config candidates: {:?}",
            self.candidates
        );

        self.start_poll_fallback(debounce_duration);

        Ok(())
    }

    /// Highest-priority existing file, else highest-priority candidate.
    fn active_path(candidates: &[PathBuf]) -> Option<PathBuf> {
        resolve_active_config(candidates).map(|(path, _existing)| path)
    }

    /// Load the active file, or defaults only when no file exists; a broken
    /// file errors so a reload keeps the last good config.
    ///
    /// # Errors
    /// Returns an error if the active file cannot be read, parsed, or validated.
    fn load_resolved(candidates: &[PathBuf]) -> Result<Config> {
        let Some((_, Some(existing))) = resolve_active_config(candidates) else {
            return Ok(Config::default());
        };
        load_config_from_file(&existing)
    }

    /// Load the active config and run `on_reload` against `old`; no shared state.
    ///
    /// # Errors
    /// Returns an error if loading fails or `on_reload` rejects the change.
    fn try_reload(
        candidates: &[PathBuf],
        on_reload: Option<&ConfigReloadCallback>,
        old: &Config,
    ) -> Result<Config> {
        let new_config = Self::load_resolved(candidates)?;

        if let Some(callback) = on_reload {
            callback(old, &new_config)?;
        }

        Ok(new_config)
    }

    /// Reload and apply if valid, else log; shared by watcher and poller.
    fn reload_and_apply(
        config: &Arc<RwLock<Arc<Config>>>,
        reload_gate: &Mutex<()>,
        candidates: &[PathBuf],
        on_reload: Option<&ConfigReloadCallback>,
    ) {
        debug_log!("config", "Config file changed, reloading...");

        let _serialized = reload_gate.lock_or_recover();
        let old_config = config.read_or_recover().clone();

        match Self::try_reload(candidates, on_reload, &old_config) {
            Ok(new_config) => {
                *config.write_or_recover() = Arc::new(new_config);
                debug_log!("config", "Config reloaded successfully");
            }
            Err(e) => {
                crate::warn_log!("config", "Config edit rejected, keeping old config: {e}");
            }
        }
    }

    fn create_reload_callback(
        config: Arc<RwLock<Arc<Config>>>,
        reload_gate: Arc<Mutex<()>>,
        candidates: Arc<[PathBuf]>,
        on_reload: Option<ConfigReloadCallback>,
        follow: Box<dyn Fn() + Send + Sync + 'static>,
    ) -> Box<dyn Fn(crate::watcher::DebouncedEvent) + Send + Sync + 'static> {
        Box::new(move |event| {
            // Theme files belong to the theme watcher; reloading here too races
            // it into a second doorbell. The rest is an unrelated file in a
            // shallowly watched directory.
            if !matches!(event.event, FileEvent::Config { .. }) {
                return;
            }
            // A moved directory or a retargeted link: follow it first, so an
            // edit made meanwhile is still read by this reload.
            follow();
            Self::reload_and_apply(&config, &reload_gate, &candidates, on_reload.as_ref());
            // The new config may select another palette.
            follow();
        })
    }

    fn poll_target(&self) -> PollTarget {
        let candidates_for_poll = Arc::clone(&self.candidates);
        let candidates_for_reload = Arc::clone(&self.candidates);
        let config_arc = Arc::clone(&self.config);
        let reload_gate = Arc::clone(&self.reload_gate);
        let on_reload_option = self.on_reload.lock_or_recover().clone();

        PollTarget {
            // A list of one, the active file; no candidate ends the loop.
            path_of: Box::new(move || {
                Self::active_path(&candidates_for_poll)
                    .into_iter()
                    .collect()
            }),
            reload: Box::new(move || {
                Self::reload_and_apply(
                    &config_arc,
                    &reload_gate,
                    &candidates_for_reload,
                    on_reload_option.as_ref(),
                );
            }),
        }
    }

    /// Poll fallback when `GPY_CONFIG_WATCH_POLL_MS` > 0, for when `FSEvents`
    /// never arrive.
    fn start_poll_fallback(&self, debounce_duration: Duration) {
        self.hot_reload.start_poll_fallback(
            &crate::env_config::CONFIG_WATCH_POLL_MS,
            debounce_duration,
            self.poll_target(),
        );
    }

    /// Stop watching; idempotent.
    pub fn stop_watching(&self) {
        if self.hot_reload.stop() {
            debug_log!("config", "Stopped watching config file");
        }
        // The registry may be the agent's shared one.
        let watches = self.watches.lock_or_recover().take();
        if let Some(armed) = watches {
            armed.unregister();
        }
    }

    /// Re-resolve and reload now, serialized with watcher/poll reloads.
    ///
    /// # Errors
    /// Returns an error if the active file fails to load.
    pub fn reload_now(&self) -> Result<()> {
        let _serialized = self.reload_gate.lock_or_recover();
        let old_config = self.config.read_or_recover().clone();

        let on_reload_option = self.on_reload.lock_or_recover().clone();
        let new_config =
            Self::try_reload(&self.candidates, on_reload_option.as_ref(), &old_config)?;

        *self.config.write_or_recover() = Arc::new(new_config);

        Ok(())
    }
}

impl Drop for ConfigManager {
    fn drop(&mut self) {
        self.stop_watching();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl ConfigManager {
        /// Start the poll fallback directly: enabling it through
        /// `GPY_CONFIG_WATCH_POLL_MS` needs `set_var`, which is `unsafe`.
        fn spawn_poll_thread(&self, poll_interval: Duration, debounce_duration: Duration) {
            self.hot_reload
                .spawn_poll_thread(poll_interval, debounce_duration, self.poll_target());
        }
    }

    #[test]
    fn test_config_manager_new_with_default() {
        // Hermetic: `new()` would read the developer's real config.
        let temp = tempfile::TempDir::new().expect("tempdir");
        let missing_config = temp.path().join("config.toml");
        let manager =
            ConfigManager::from_path(&missing_config).expect("manager from missing config");
        let config = manager.get();

        assert_eq!(config.agent.timeout_seconds.get(), 5);
        assert_eq!(config.ui.theme.as_str(), "default");
    }

    #[test]
    fn test_config_manager_get_returns_config() {
        // `new` would parse the developer's real config.toml.
        let manager = ConfigManager::with_defaults().unwrap();
        let config = manager.get();

        assert_ne!(config.ui.theme.as_str(), "");
        assert!(config.agent.timeout_seconds.get() > 0);
    }

    #[test]
    fn test_config_manager_start_stop_watching() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let config_path = temp.path().join("config.toml");
        std::fs::write(&config_path, "[git]\nshow_upstream = true\n").expect("write config");
        let manager = ConfigManager::from_path(&config_path).expect("manager");

        manager
            .start_watching(Duration::from_millis(100))
            .expect("watching a real config path must start");

        manager
            .start_watching(Duration::from_millis(100))
            .expect("start_watching must be idempotent");

        manager.stop_watching();

        manager.stop_watching();
    }

    /// The config dir is watched recursively, yet an edit under `gpy/themes`
    /// belongs to the theme watcher and must not reload config; a config edit
    /// still does, which also proves the watcher was live for the theme edit.
    #[test]
    fn config_watcher_leaves_theme_edits_to_the_theme_watcher() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let temp = tempfile::TempDir::new().expect("tempdir");
        let themes = temp.path().join("gpy").join("themes");
        std::fs::create_dir_all(&themes).expect("create themes dir");
        let theme_path = themes.join("mine.toml");
        std::fs::write(&theme_path, "[ui]\n").expect("write theme");
        let config_path = temp.path().join("gpy").join("config.toml");
        std::fs::write(&config_path, "[git]\nshow_upstream = true\n").expect("write config");

        let manager = ConfigManager::from_path(&config_path).expect("manager");
        let reloads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reloads);
        // FSEvents may replay the fixture writes made just before the stream
        // started, firing reloads of unchanged content. Count only reloads that
        // change `git.show_upstream`: the config edit does, a theme edit never could.
        manager.set_reload_callback(Arc::new(move |old: &Config, new: &Config| {
            if old.git.show_upstream != new.git.show_upstream {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }));
        manager
            .start_watching(Duration::from_millis(100))
            .expect("start watching");
        std::thread::sleep(Duration::from_millis(500));

        std::fs::write(&theme_path, "[ui]\n# edited\n").expect("edit theme");
        // Several flushes of the 100ms debounce, so a theme reload would land.
        std::thread::sleep(Duration::from_millis(1500));
        std::fs::write(&config_path, "[git]\nshow_upstream = false\n").expect("edit config");
        let mut applied = false;
        for _ in 0_i32..500_i32 {
            if !manager.get().git.show_upstream {
                applied = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        manager.stop_watching();

        assert!(applied, "the config edit must reload");
        assert_eq!(
            reloads.load(Ordering::SeqCst),
            1,
            "only the config edit may reload config"
        );
    }

    #[test]
    fn poll_fallback_detects_a_same_length_rewrite() {
        // Same length, written within one mtime tick (Windows), so only a
        // content check catches it.
        fn write_file_atomically(path: &std::path::Path, contents: &str) {
            let tmp = path.with_extension("toml.tmp");
            std::fs::write(&tmp, contents).expect("write temp config");
            std::fs::rename(&tmp, path).expect("rename temp config");
        }

        let temp = tempfile::TempDir::new().expect("tempdir");
        let config_path = temp.path().join("config.toml");
        std::fs::write(&config_path, "[git]\nshow_upstream = true \n").expect("write config");

        let manager = ConfigManager::from_path(&config_path).expect("manager");
        assert!(
            manager.get().git.show_upstream,
            "git should be enabled initially"
        );

        let (tx, rx) = std::sync::mpsc::channel();
        manager.set_reload_callback(Arc::new(move |_old: &Config, new: &Config| {
            let _ = tx.send(new.git.show_upstream);
            Ok(())
        }));
        manager.spawn_poll_thread(Duration::from_millis(10), Duration::from_millis(10));
        write_file_atomically(&config_path, "[git]\nshow_upstream = false\n");

        let mut reloaded = false;
        while let Ok(enabled) = rx.recv_timeout(Duration::from_secs(30)) {
            if !enabled {
                reloaded = true;
                break;
            }
        }
        manager.stop_watching();

        assert!(
            reloaded,
            "poll fallback must detect a rewrite that changes content but not length"
        );
        assert!(!manager.get().git.show_upstream);
    }

    #[test]
    fn test_reload_now_keeps_old_config_when_callback_rejects() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let config_path = temp.path().join("config.toml");
        std::fs::write(
            &config_path,
            r#"
[ui]
theme = "default"
"#,
        )
        .expect("write config");

        let manager = ConfigManager::from_path(&config_path).expect("manager");
        manager.set_reload_callback(Arc::new(|_old, _new| {
            Err(Error::config("reject reload".to_owned()))
        }));

        std::fs::write(
            &config_path,
            r#"
[ui]
theme = "other"
"#,
        )
        .expect("write updated config");

        let err = manager.reload_now().expect_err("reload should fail");
        assert!(err.to_string().contains("reject reload"));
        assert_eq!(manager.get().ui.theme.as_str(), "default");
    }

    #[test]
    fn with_defaults_exposes_the_default_config() {
        let manager = ConfigManager::with_defaults().expect("default manager");
        let config = manager.get();

        assert_eq!(config.agent.timeout_seconds.get(), 5);
        assert_eq!(config.ui.theme.as_str(), "default");
        assert_eq!(config.git.skip_paths, Vec::<String>::new());
    }

    #[test]
    fn poll_fallback_reloads_without_any_watcher_running() {
        fn write_file_atomically(path: &std::path::Path, contents: &str) {
            let tmp = path.with_extension("toml.tmp");
            std::fs::write(&tmp, contents).expect("write temp config");
            std::fs::rename(&tmp, path).expect("rename temp config");
        }

        let temp = tempfile::TempDir::new().expect("tempdir");
        let config_path = temp.path().join("config.toml");
        std::fs::write(&config_path, "[git]\nshow_upstream = true\n").expect("write config");

        let manager = ConfigManager::from_path(&config_path).expect("manager");
        assert!(
            manager.get().git.show_upstream,
            "git should be enabled initially"
        );

        let (tx, rx) = std::sync::mpsc::channel();
        manager.set_reload_callback(Arc::new(move |_old: &Config, new: &Config| {
            let _ = tx.send(new.git.show_upstream);
            Ok(())
        }));
        // Poll thread only: deterministic regardless of FSEvents.
        manager.spawn_poll_thread(Duration::from_millis(10), Duration::from_millis(10));

        write_file_atomically(&config_path, "[git]\nshow_upstream = false\n");

        let mut reloaded = false;
        while let Ok(enabled) = rx.recv_timeout(Duration::from_secs(30)) {
            if !enabled {
                reloaded = true;
                break;
            }
        }
        manager.stop_watching();

        assert!(
            reloaded,
            "poll fallback should reload the config with no watcher running"
        );
        assert!(!manager.get().git.show_upstream);
    }

    /// The CLI's `reload_now` and the watcher's reload both fire per change;
    /// the second must see the applied config, not re-run against stale `old`.
    #[test]
    fn concurrent_reloads_run_the_callback_once_per_change() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let config_path = temp.path().join("config.toml");
        std::fs::write(&config_path, "[ui]\ntheme = \"default\"\n").expect("write config");
        let manager = Arc::new(ConfigManager::from_path(&config_path).expect("manager"));

        let transitions = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let recorded = Arc::clone(&transitions);
        manager.set_reload_callback(Arc::new(move |old: &Config, new: &Config| {
            recorded
                .lock()
                .expect("transitions lock")
                .push((old.ui.theme.to_string(), new.ui.theme.to_string()));
            // Long enough that the second reload starts mid-callback.
            std::thread::sleep(Duration::from_millis(300));
            Ok(())
        }));

        std::fs::write(&config_path, "[ui]\ntheme = \"text\"\n").expect("write updated config");

        let explicit_manager = Arc::clone(&manager);
        let explicit = std::thread::spawn(move || explicit_manager.reload_now());
        // The delay only makes the race window certain; the gate orders them.
        std::thread::sleep(Duration::from_millis(100));
        (manager.poll_target().reload)();
        explicit
            .join()
            .expect("reload thread")
            .expect("explicit reload succeeds");

        let seen = transitions.lock().expect("transitions lock").clone();
        assert_eq!(
            seen,
            vec![
                ("default".to_owned(), "text".to_owned()),
                ("text".to_owned(), "text".to_owned()),
            ],
            "the second reload must observe the config the first one applied, \
             so the change is applied exactly once"
        );
        assert_eq!(manager.get().ui.theme.as_str(), "text");
    }

    /// Deleting the active config reverts to defaults.
    #[test]
    fn reload_after_delete_reverts_to_defaults() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "[ui]\ntheme = \"text\"\n").expect("write config");
        let manager = ConfigManager::from_candidates(vec![path.clone()]).expect("manager");
        assert_eq!(manager.get().ui.theme.as_str(), "text");

        std::fs::remove_file(&path).expect("delete config");

        manager
            .reload_now()
            .expect("reload with no file is defaults");
        assert_eq!(manager.get().ui.theme.as_str(), "default");
    }

    #[test]
    fn reload_picks_highest_priority_existing_candidate() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let higher = temp.path().join("a.toml");
        let lower = temp.path().join("b.toml");
        std::fs::write(&lower, "[ui]\ntheme = \"text\"\n").expect("write lower");
        let manager = ConfigManager::from_candidates(vec![higher.clone(), lower]).expect("manager");
        assert_eq!(manager.get().ui.theme.as_str(), "text");

        std::fs::write(&higher, "[ui]\ntheme = \"starship\"\n").expect("write higher");
        manager.reload_now().expect("reload");
        assert_eq!(manager.get().ui.theme.as_str(), "starship");

        std::fs::remove_file(&higher).expect("delete higher");
        manager.reload_now().expect("reload");
        assert_eq!(manager.get().ui.theme.as_str(), "text");
    }

    #[test]
    fn fallback_manager_reloads_the_file_that_failed() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let first = temp.path().join("a.toml");
        let failing = temp.path().join("b.toml");
        std::fs::write(
            &failing,
            "[ui]\ntheme = \"text\"\n[git]\ntimeout_seconds = 0\n",
        )
        .expect("write invalid config");
        assert!(
            ConfigManager::from_candidates(vec![first.clone(), failing.clone()]).is_err(),
            "startup on an invalid active file fails"
        );
        let manager = ConfigManager::from_candidates_with_defaults(vec![first, failing.clone()])
            .expect("fallback manager");
        assert_eq!(manager.get().ui.theme.as_str(), "default");

        std::fs::write(&failing, "[ui]\ntheme = \"text\"\n").expect("fix config");
        manager.reload_now().expect("reload");
        assert_eq!(manager.get().ui.theme.as_str(), "text");
    }

    /// Only "no file at all" means defaults; an invalid file keeps the last good config.
    #[test]
    fn reload_keeps_last_good_config_when_the_active_file_turns_invalid() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "[ui]\ntheme = \"text\"\n").expect("write config");
        let manager = ConfigManager::from_candidates(vec![path.clone()]).expect("manager");

        std::fs::write(&path, "[git]\ntimeout_seconds = 0\n").expect("break config");

        manager
            .reload_now()
            .expect_err("invalid file fails the reload");
        assert_eq!(manager.get().ui.theme.as_str(), "text");
    }

    #[test]
    fn poll_fallback_reverts_to_defaults_after_delete() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "[ui]\ntheme = \"text\"\n").expect("write config");
        let manager = ConfigManager::from_candidates(vec![path.clone()]).expect("manager");
        assert_eq!(manager.get().ui.theme.as_str(), "text");

        manager.spawn_poll_thread(Duration::from_millis(10), Duration::from_millis(10));
        std::fs::remove_file(&path).expect("delete config");

        let mut reverted = false;
        for _ in 0_i32..300_i32 {
            std::thread::sleep(Duration::from_millis(20));
            if manager.get().ui.theme.as_str() == "default" {
                reverted = true;
                break;
            }
        }
        manager.stop_watching();

        assert!(reverted, "poll fallback must revert to defaults on delete");
    }

    /// Includes a not-yet-existing candidate; unregistered on stop.
    #[test]
    fn every_candidate_is_registered_while_watching() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let missing = temp.path().join("a.toml");
        let existing = temp.path().join("b.toml");
        std::fs::write(&existing, "[ui]\ntheme = \"text\"\n").expect("write config");
        // Spelled the way the OS reports it once created (macOS: /private/var).
        let reported = std::fs::canonicalize(temp.path())
            .expect("canonical dir")
            .join("a.toml");
        let manager = ConfigManager::from_candidates(vec![missing.clone(), existing.clone()])
            .expect("manager");
        let registry = Arc::new(WatchRegistry::new());

        manager
            .start_watching_with(Duration::from_millis(100), &registry)
            .expect("start watching");
        assert!(registry.is_registered_config_path(&missing));
        assert!(registry.is_registered_config_path(&reported));
        assert!(registry.is_registered_config_path(&existing));

        manager.stop_watching();
        assert!(!registry.is_registered_config_path(&missing));
        assert!(!registry.is_registered_config_path(&reported));
        assert!(!registry.is_registered_config_path(&existing));
    }

    /// Dropped events may have been config edits, so an overflow reloads the
    /// config. A burst of ordinary Git events, which ends up covering the
    /// whole repository too, does not.
    #[test]
    fn dropped_events_reload_the_config_but_git_bursts_do_not() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let temp = tempfile::TempDir::new().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical base");
        let gpy_dir = base.join("gpy");
        std::fs::create_dir_all(&gpy_dir).expect("create config dir");
        let manager = ConfigManager::from_path(gpy_dir.join("config.toml")).expect("manager");
        let reloads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reloads);
        manager.set_reload_callback(Arc::new(move |_old, _new| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }));
        let registry = Arc::new(WatchRegistry::new());
        registry.insert_root(base.join("watched-repo"));
        manager
            .start_watching_with(Duration::from_millis(50), &registry)
            .expect("start watching");
        // Lets events of the fixture's own writes pass.
        std::thread::sleep(Duration::from_millis(1500));

        let settled = reloads.load(Ordering::SeqCst);
        for index in 0_u32..50_u32 {
            std::fs::write(base.join(format!("neighbour-{index}")), "x").expect("write");
        }
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(reloads.load(Ordering::SeqCst), settled, "a Git burst");

        if let Some(coordinator) = manager
            .hot_reload
            .watcher_handle()
            .lock_or_recover()
            .as_ref()
        {
            coordinator.report_dropped_events();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while reloads.load(Ordering::SeqCst) == settled && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        manager.stop_watching();
        assert!(reloads.load(Ordering::SeqCst) > settled, "dropped events");
    }

    /// Linked config and palette files are followed to their targets.
    /// Switching the palette or a link releases the old target, unless the
    /// link dangles, when it stays tracked for the target's return.
    #[cfg(unix)]
    #[test]
    fn link_targets_are_registered_only_while_in_use() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::TempDir::new().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical base");
        let root = base.join("gpy");
        std::fs::create_dir_all(root.join("palettes")).expect("create palettes");
        // One directory for every target: the watches there are shared.
        let dot = base.join("dot");
        std::fs::create_dir_all(&dot).expect("create dot");
        for name in ["c.toml", "p.toml", "q.toml", "r.toml"] {
            std::fs::write(dot.join(name), "").expect("write target");
        }
        let link = |name: &str, target: &str| {
            let _ = std::fs::remove_file(root.join(name));
            symlink(dot.join(target), root.join(name)).expect("link");
        };
        link("config.toml", "c.toml");
        link("palettes/p.toml", "p.toml");
        link("palettes/q.toml", "q.toml");
        let mut manager = ConfigManager::from_path(root.join("config.toml")).expect("manager");
        manager.config_root = Some(root.clone());
        let registry = Arc::new(WatchRegistry::new());
        manager
            .start_watching_with(Duration::from_millis(100), &registry)
            .expect("start watching");
        let follow = |palette: &str| {
            ConfigWatches::follow(
                &manager.watches,
                &manager.hot_reload.watcher_handle(),
                palette,
            );
            ["c.toml", "p.toml", "q.toml", "r.toml"]
                .into_iter()
                .filter(|name| registry.reload_kind(&dot.join(name)).is_some())
                .collect::<Vec<_>>()
        };

        assert_eq!(follow("p"), ["c.toml", "p.toml"]);
        assert_eq!(follow("q"), ["c.toml", "q.toml"], "palette switched");
        link("palettes/q.toml", "r.toml");
        assert_eq!(follow("q"), ["c.toml", "r.toml"], "link switched");
        std::fs::remove_file(dot.join("r.toml")).expect("delete the target");
        assert_eq!(follow("q"), ["c.toml", "r.toml"], "dangling");
        assert_eq!(follow("default"), ["c.toml"], "no user palette");

        manager.stop_watching();
        assert_eq!(registry.registered_reload_count(), 0);
    }

    /// Nothing stays registered after the config directory moved: the stored
    /// spellings are dropped, not ones derived from where it is now.
    #[cfg(unix)]
    #[test]
    fn nothing_stays_registered_after_a_move() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical base");
        let (first, second, link) = (base.join("one"), base.join("two"), base.join("gpy"));
        for tree in [&first, &second] {
            std::fs::create_dir_all(tree).expect("create tree");
            std::fs::write(tree.join("config.toml"), "").expect("write config");
        }
        std::os::unix::fs::symlink(&first, &link).expect("link");
        let manager = ConfigManager::from_path(link.join("config.toml")).expect("manager");
        let registry = Arc::new(WatchRegistry::new());
        manager
            .start_watching_with(Duration::from_millis(100), &registry)
            .expect("start watching");
        let edited = first.join("palettes/p.toml");
        assert!(registry.reload_kind(&edited).is_some());

        std::fs::remove_file(&link).expect("unlink");
        std::os::unix::fs::symlink(&second, &link).expect("relink");
        ConfigWatches::follow(
            &manager.watches,
            &manager.hot_reload.watcher_handle(),
            "default",
        );
        assert_eq!(registry.reload_kind(&edited), None, "the old tree");
        assert!(
            registry
                .reload_kind(&second.join("palettes/p.toml"))
                .is_some()
        );

        manager.stop_watching();
        assert_eq!(registry.registered_reload_count(), 0);
    }
}
