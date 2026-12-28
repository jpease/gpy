use super::incremental::incremental_relative_path;
use super::refresh::{
    agent_refresh_required, git_refresh_required, language_refresh_required, ui_refresh_required,
};
use super::*;
use crate::Result;
use crate::config::Config;
use crate::git::{CompleteStatus, FileStatus, RepositoryState, StatusAggregate};
use crate::ipc::ClientDirectory;
use crate::theme::ThemeManager;
use crate::watcher::{DebouncedEvent, FileEvent, WatcherConfig, multi_repo::MultiRepoWatcher};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use tempfile::tempdir;

mod cache_regen;
mod ci;
mod config_reload;
mod detection_mode;
#[cfg(unix)]
mod doorbell;
mod epoch_order;
mod git_hints;
mod git_routing;
mod git_subscribers;
mod incremental_oracle;
mod language_due;
mod reconcile_pace;
mod straddled_reload;

fn make_theme_manager() -> Arc<ThemeManager> {
    Arc::new(ThemeManager::builtin("default").expect("theme manager"))
}

fn make_client_registry() -> Arc<ClientDirectory> {
    ClientDirectory::new().shared()
}

fn make_git_cache() -> Arc<GitStatusCache> {
    Arc::new(GitStatusCache::new())
}

fn make_config_manager() -> Arc<crate::config::manager::ConfigManager> {
    Arc::new(crate::config::manager::ConfigManager::with_defaults().expect("config"))
}

fn make_instant_cache() -> Arc<InstantPromptCache> {
    Arc::new(InstantPromptCache::new_for_test())
}

impl AgentContext {
    /// A context over `config_manager` with fresh subsystems: no clients, an
    /// empty git cache, the builtin default theme and a test instant cache.
    /// A test replaces the ones it exercises.
    pub(in crate::agent) fn for_test(
        config_manager: Arc<crate::config::manager::ConfigManager>,
    ) -> Self {
        let config = config_manager.get();
        Self {
            registry: make_client_registry(),
            cache: make_git_cache(),
            config_manager,
            theme_manager: make_theme_manager(),
            instant_cache: make_instant_cache(),
            language_cache: crate::language::DetectionCache::new(),
            palette_cache: Arc::new(crate::palette::PaletteCache::from_config(&config)),
            dispatch_guard: Arc::new(RepoRefreshCoordinator::default()),
            watch_registry: Arc::new(crate::watcher::WatchRegistry::new()),
            announce_gate: Arc::new(Mutex::new(())),
            reconcile_pace: Arc::default(),
            rearm_timers: Arc::default(),
            ci_source: Arc::new(ci::Answers::default()),
        }
    }
}

fn make_agent_context() -> AgentContext {
    AgentContext::for_test(make_config_manager())
}

/// Swap `ctx`'s registry for one that counts doorbell rings (this process is
/// its one client, subscribed to every repository).
#[cfg(unix)]
fn count_rings(ctx: &mut AgentContext) -> Arc<std::sync::atomic::AtomicU64> {
    let (registry, rings) = ClientDirectory::counting_rings();
    ctx.registry = registry.shared();
    rings
}

/// Doorbell rings counted so far.
#[cfg(unix)]
fn rung(rings: &std::sync::atomic::AtomicU64) -> u64 {
    rings.load(std::sync::atomic::Ordering::SeqCst)
}

/// An empty repository at its canonical path, with `core.fsmonitor` off.
fn create_temp_repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempdir().expect("create temp dir");
    std::process::Command::new("git")
        .arg("init")
        .current_dir(dir.path())
        .output()
        .expect("git init");
    // A global `core.fsmonitor` makes every git command run here answer from
    // its daemon, whose events can lag the filesystem by seconds under load,
    // and starts one daemon per repository (#224). The agent's git never uses it.
    assert!(
        git_in(dir.path(), &["config", "core.fsmonitor", "false"]),
        "git config core.fsmonitor failed"
    );
    let canonical = fs::canonicalize(dir.path()).expect("canonical repo");
    (dir, canonical)
}

/// A `GitPaths::WholeRepo` event, as a rescan or path-bound overflow emits.
fn whole_repo_event(repo: &Path) -> DebouncedEvent {
    DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::WholeRepo,
        },
        repo: repo.to_path_buf(),
    }
}

fn commit_all(repo: &Path) {
    for args in [
        vec!["config", "user.email", "test@example.com"],
        vec!["config", "user.name", "Test"],
        vec!["add", "-A"],
        vec!["commit", "-m", "init"],
    ] {
        // Global `commit.gpgsign` makes gpg time out under parallel tests.
        let output = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(&args)
            .current_dir(repo)
            .output()
            .expect("git command");
        assert!(output.status.success(), "git {args:?} failed");
    }
}

/// Counts full scans and records each pathspec scan's paths.
struct CountingGitBackend {
    full_scans: Mutex<usize>,
    pathspec_scans: Mutex<Vec<Vec<PathBuf>>>,
}

impl CountingGitBackend {
    fn new() -> Self {
        Self {
            full_scans: Mutex::new(0),
            pathspec_scans: Mutex::new(Vec::new()),
        }
    }

    fn full_count(&self) -> usize {
        *self.full_scans.lock().expect("full scans lock")
    }

    fn pathspec_count(&self) -> usize {
        self.pathspec_scans
            .lock()
            .expect("pathspec scans lock")
            .len()
    }

    fn pathspec_paths(&self, index: usize) -> Option<Vec<PathBuf>> {
        self.pathspec_scans
            .lock()
            .expect("pathspec scans lock")
            .get(index)
            .cloned()
    }
}

impl GitBackend for CountingGitBackend {
    fn complete_status(
        &self,
        path: &Path,
        max_ahead_behind: usize,
        stash_enabled: bool,
        timeout: Duration,
    ) -> Result<Option<CompleteStatus>> {
        {
            let mut scans = self.full_scans.lock().expect("full scans lock");
            *scans = scans.saturating_add(1);
        }
        NativeGitBackend.complete_status(path, max_ahead_behind, stash_enabled, timeout)
    }

    fn pathspec_status(
        &self,
        repo_root: &Path,
        paths: &[PathBuf],
        timeout: Duration,
    ) -> Result<crate::git::PathspecScan> {
        self.pathspec_scans
            .lock()
            .expect("pathspec scans lock")
            .push(paths.to_vec());
        NativeGitBackend.pathspec_status(repo_root, paths, timeout)
    }
}

fn git_in(repo: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(repo)
        .output()
        .expect("spawn git")
        .status
        .success()
}

fn status(untracked: u32, state: crate::git::RepositoryState) -> RepositoryStatus {
    RepositoryStatus {
        branch: "main".to_owned(),
        ahead: 0,
        behind: 0,
        ahead_capped: false,
        behind_capped: false,
        staged: 0,
        unstaged: 0,
        untracked,
        conflicts: 0,
        state,
        stash_count: 0,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    }
}

/// Agent context with an instant cache in `cache_dir` and the builtin theme.
fn make_hermetic_ctx(cache_dir: &Path) -> AgentContext {
    AgentContext {
        instant_cache: Arc::new(
            InstantPromptCache::new_in_dir(cache_dir.to_path_buf()).expect("instant cache"),
        ),
        ..AgentContext::for_test(make_config_manager())
    }
}
