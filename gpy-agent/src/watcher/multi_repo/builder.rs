//! Builder for [`MultiRepoWatcher`].

use super::{MultiRepoWatcher, WatchCoordinator};
use crate::watcher::{EventCallback, WatchRegistry, WatcherConfig};
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Builder for [`MultiRepoWatcher`]; the callback is required.
pub struct MultiRepoWatcherBuilder {
    config: Option<WatcherConfig>,
    callback: Option<EventCallback>,
    registry: Option<Arc<WatchRegistry>>,
    teardown_grace: Duration,
}

impl MultiRepoWatcherBuilder {
    /// Create a new builder with default values.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            config: None,
            callback: None,
            registry: None,
            teardown_grace: Duration::ZERO,
        }
    }

    /// Set the watcher configuration (default: [`WatcherConfig::default()`]).
    #[must_use]
    pub const fn config(mut self, config: WatcherConfig) -> Self {
        self.config = Some(config);
        self
    }

    /// Set the event callback (required).
    #[must_use]
    pub fn callback(mut self, callback: EventCallback) -> Self {
        self.callback = Some(callback);
        self
    }

    /// Share an existing [`WatchRegistry`] (default: a private one).
    #[must_use]
    pub fn registry(mut self, registry: Arc<WatchRegistry>) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Keep a repository armed for `grace` after its last client leaves
    /// (default: zero, tear down at once). With a grace, call
    /// [`MultiRepoWatcher::release_idle_repos`] periodically; see
    /// [`super::DEFAULT_TEARDOWN_GRACE`].
    #[must_use]
    pub const fn teardown_grace(mut self, grace: Duration) -> Self {
        self.teardown_grace = grace;
        self
    }

    /// Build the [`MultiRepoWatcher`].
    ///
    /// # Errors
    /// Returns an error if no callback was set or the OS watcher cannot be created.
    pub fn build(self) -> Result<MultiRepoWatcher> {
        let callback = self.callback.ok_or_else(|| {
            Error::watcher("MultiRepoWatcher requires a callback function".to_owned())
        })?;

        let config = self.config.unwrap_or_default();

        let registry = self
            .registry
            .unwrap_or_else(|| Arc::new(WatchRegistry::new()));
        let watcher = WatchCoordinator::new(
            config.debounce_duration(),
            callback,
            Some(Arc::clone(&registry)),
        )?;

        Ok(MultiRepoWatcher {
            watcher: Arc::new(Mutex::new(Some(watcher))),
            watched_repos: Arc::new(Mutex::new(HashMap::new())),
            registry,
            common_watches: Mutex::new(HashMap::new()),
            ops_lock: Mutex::new(()),
            teardown_grace: self.teardown_grace,
        })
    }
}

impl Default for MultiRepoWatcherBuilder {
    fn default() -> Self {
        Self::new()
    }
}
