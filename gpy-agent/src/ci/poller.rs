//! Running the due queries, off every request and prompt path, and publishing
//! what they change.

use super::cli::CiSource;
use crate::debug_log;
use crate::git::cache::GitStatusCache;
use crate::ipc::handlers::{RenderDeps, git_handler::publish_and_repaint};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the agent looks for due queries. A look that finds none reads one
/// map; the waits themselves are the board's.
pub(crate) const POLL_TICK: Duration = Duration::from_secs(5);

/// Starts CI queries for repositories a shell is in and republishes the git
/// segment when an answer changes what it shows.
#[derive(Clone)]
pub(crate) struct CiPoller {
    /// What a publish needs; its instant cache holds the board.
    pub(crate) render: RenderDeps,
    /// The status republished beside a new result.
    pub(crate) git_cache: Arc<GitStatusCache>,
    /// Who is asked.
    pub(crate) source: Arc<dyn CiSource>,
}

impl CiPoller {
    /// Start the queries due in every repository a shell is in.
    pub(crate) fn poll_due(&self) {
        if !self.render.config_manager.get().git.ci_enabled {
            return;
        }
        for root in self.render.instant_cache.ci().due(Instant::now()) {
            self.poll(&root);
        }
    }

    /// A prompt asked about `root`: recheck an old finished result.
    pub(crate) fn looked(&self, root: &Path) {
        self.render.instant_cache.ci().looked(root, Instant::now());
        self.poll(root);
    }

    /// Start the query for the commit checked out at `root` on a thread of its
    /// own, if one is due and a shell is there to see it. Its own thread, not
    /// the blocking pool, so a hung client never holds up a request.
    pub(crate) fn poll(&self, root: &Path) {
        let config = self.config();
        if !config.git.ci_enabled
            || !config.git_enabled_for(root)
            || !self.render.client_registry.has_subscriber(root)
        {
            return;
        }
        let Some(claim) = self.render.instant_cache.ci().claim(root, Instant::now()) else {
            return;
        };
        let poller = self.clone();
        let spawned = std::thread::Builder::new()
            .name("gpy-ci".to_owned())
            .spawn(move || {
                let asked = claim.root().to_path_buf();
                poller.run(claim);
                // A push during the query makes the next one due already.
                poller.poll(&asked);
            });
        if let Err(error) = spawned {
            debug_log!("ci", "Could not start a CI query thread: {error}");
        }
    }

    /// The config in force, a reload's included before its manager stores it.
    fn config(&self) -> Arc<crate::config::Config> {
        self.render
            .instant_cache
            .render_config(self.render.config_manager.get())
    }

    /// Run one query to its end and publish the segment if it changed.
    pub(crate) fn run(&self, claim: super::board::Claim) {
        let outcome = self.source.state(&claim, &self.config().git);
        if let Err(error) = &outcome {
            debug_log!("ci", "No CI state for {}: {error}", claim.root().display());
        }
        let root = claim.root().to_path_buf();
        if claim.finish(outcome, Instant::now())
            && let Some(status) = self.git_cache.get_any_canonical(&root)
        {
            publish_and_repaint(&self.render, &self.git_cache, &root, &status, None);
        }
    }
}
