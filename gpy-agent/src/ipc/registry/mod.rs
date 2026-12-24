//! Registry of shells that want live updates: the clients registered over IPC
//! and the broadcast that reaches them.
//!
//! Shells are notified only by the doorbell (`SIGURG`, ignored by default, so a
//! handler-less shell survives it); any payload is a flag file written first.
//! The tracking files, flag files and doorbell are the `shell_tracking` module.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::debug_log;
use crate::sync_ext::MutexExt;

#[cfg(unix)]
use nix::sys::signal::kill;
#[cfg(unix)]
use nix::unistd::Pid;

mod shell_tracking;
#[cfg(unix)]
mod start_time;

pub(crate) use shell_tracking::ShellFlag;
#[cfg(unix)]
pub(crate) use shell_tracking::{
    ShellRenudger, announce_start_in, default_shell_dir, renudge_unregistered_shells,
};
#[cfg(unix)]
use shell_tracking::{ring_doorbell, write_shell_flag};
#[cfg(unix)]
use start_time::ProcessTable;

/// How long a start-time match stays trusted without another lookup. The
/// kernel hands PIDs out in sequence, so a PID is reused only after every
/// other one has been allocated (at least 32768 on Linux, 99999 on macOS),
/// which no system does within this window: a client verified this recently
/// is still the process that registered. A plain exit is caught by the ring's
/// `ESRCH` regardless.
const IDENTITY_TRUST: Duration = Duration::from_secs(2);

/// Whether a registered PID still belongs to the process that registered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PidIdentity {
    /// Start time unrecorded or equal to the recorded one.
    Matches,
    /// Recorded, but the current lookup failed. Keep the client; skip signaling.
    Unverified,
    /// Both start times known and different: the PID was reused. Prune.
    Recycled,
}

/// [`ClientInfo`] fields needed after releasing the registry lock.
struct ClientSnapshot {
    pid: u32,
    started_at: Option<u64>,
    verified_at: Option<Instant>,
}

/// Shared registry of client PIDs.
pub struct ClientDirectory {
    inner: Mutex<HashMap<u32, ClientInfo>>,
    /// `None` resolves `default_shell_dir` at write time.
    #[cfg_attr(
        not(unix),
        expect(
            dead_code,
            reason = "flag files accompany the Unix-only doorbell signal"
        )
    )]
    shell_dir: Option<PathBuf>,
    /// One table for every registration, so recorded and current start
    /// times share one boot-time scale (see [`ProcessTable`]).
    #[cfg(unix)]
    start_times: Mutex<ProcessTable>,
    /// Rings one shell: [`ring_doorbell`]; tests count rings instead.
    #[cfg(unix)]
    doorbell: Doorbell,
}

/// Delivers the doorbell to one PID.
#[cfg(unix)]
type Doorbell = Box<dyn Fn(u32) -> nix::Result<()> + Send + Sync>;

impl Default for ClientDirectory {
    fn default() -> Self {
        Self::new()
    }
}

/// The directory a client is in and the repository it belongs to.
#[derive(Clone, Debug)]
struct Workspace {
    /// Canonical, unless the directory was already gone.
    cwd: PathBuf,
    /// The nearest enclosing worktree root as last resolved, by the walk the
    /// watcher and the shells' cache keys use; `None` outside a worktree,
    /// bare repositories included. Resolved when the client registers or
    /// reports its directory, which a shell's prompt does again once its
    /// repository changed; never per event.
    root: Option<PathBuf>,
}

impl Workspace {
    fn resolve(cwd: PathBuf) -> Self {
        let canonical = std::fs::canonicalize(&cwd).unwrap_or(cwd);
        let root = crate::git::find_worktree_root(&canonical);
        Self {
            cwd: canonical,
            root,
        }
    }

    /// Whether a change published for canonical `target` can alter the prompt
    /// drawn here. `target` is a repository root or, outside a repository, the
    /// directory its language entries are keyed by.
    ///
    /// Without a known root any `target` at or above the directory counts: a
    /// project root, a bare repository, or a repository created since `root`
    /// was resolved. With one, the client's own repository counts, and so
    /// does a `target` between it and the directory: it can only be a
    /// repository created since, and nearer than `root`. A repository above
    /// or below the client's own never does.
    fn sees(&self, target: &Path) -> bool {
        self.root.as_deref() == Some(target)
            || (self.cwd.starts_with(target)
                && self
                    .root
                    .as_deref()
                    .is_none_or(|root| target.starts_with(root)))
    }
}

#[derive(Clone, Debug)]
struct ClientInfo {
    /// `None` for a client registered without a directory.
    workspace: Option<Workspace>,
    /// Start time at registration, re-checked before a signal so a recycled
    /// PID is never signaled. `None` means "nothing to compare", not a mismatch.
    started_at: Option<u64>,
    /// When `started_at` last matched the PID's current start time
    /// (registration counts); trusted for [`IDENTITY_TRUST`]. `None` forces a
    /// lookup. Dropped with the entry when the PID leaves the registry.
    verified_at: Option<Instant>,
}

impl ClientInfo {
    /// Whether a change of `target` concerns this client; `None` concerns
    /// everyone, and a client without a directory hears of every change. The
    /// one rule behind both delivery and [`ClientDirectory::has_subscriber`].
    fn subscribes_to(&self, target: Option<&Path>) -> bool {
        match (target, &self.workspace) {
            (Some(changed), Some(workspace)) => workspace.sees(changed),
            _ => true,
        }
    }

    const fn snapshot(&self, pid: u32) -> ClientSnapshot {
        ClientSnapshot {
            pid,
            started_at: self.started_at,
            verified_at: self.verified_at,
        }
    }
}

impl ClientDirectory {
    /// Get all registered repositories and their associated client PIDs.
    #[must_use]
    pub fn get_registered_repos(&self) -> Vec<(u32, PathBuf)> {
        self.inner
            .lock_or_recover()
            .iter()
            .filter_map(|(pid, info)| {
                let workspace = info.workspace.as_ref()?;
                Some((*pid, workspace.cwd.clone()))
            })
            .collect()
    }

    /// Create a new, empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            shell_dir: None,
            #[cfg(unix)]
            start_times: Mutex::new(ProcessTable::default()),
            #[cfg(unix)]
            doorbell: Box::new(ring_doorbell),
        }
    }

    /// Create a registry writing flag files into `shell_dir`.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_shell_dir(shell_dir: PathBuf) -> Self {
        Self {
            shell_dir: Some(shell_dir),
            ..Self::new()
        }
    }

    /// Register a client PID for future updates.
    pub fn register(&self, pid: u32, cwd: Option<PathBuf>) {
        let started_at = self.process_start_time(pid);
        let workspace = cwd.map(Workspace::resolve);
        self.inner.lock_or_recover().insert(
            pid,
            ClientInfo {
                workspace,
                started_at,
                verified_at: started_at.map(|_| Instant::now()),
            },
        );
    }

    /// Start time of the process occupying `pid`, if determinable.
    #[cfg(unix)]
    fn process_start_time(&self, pid: u32) -> Option<u64> {
        self.start_times.lock_or_recover().start_time_secs(pid)
    }

    #[cfg(not(unix))]
    fn process_start_time(&self, _pid: u32) -> Option<u64> {
        None
    }

    /// Compare the start time recorded at registration with the PID's current one.
    /// An unrecorded start time matches anything.
    const fn classify_identity(recorded: Option<u64>, current: Option<u64>) -> PidIdentity {
        match (recorded, current) {
            (None, _) => PidIdentity::Matches,
            (Some(_), None) => PidIdentity::Unverified,
            (Some(then), Some(now)) if then == now => PidIdentity::Matches,
            (Some(_), Some(_)) => PidIdentity::Recycled,
        }
    }

    /// Whether `client` still belongs to the process that registered it. Looks
    /// the start time up only when the last match is older than
    /// [`IDENTITY_TRUST`], and records a fresh match.
    fn pid_identity(&self, client: &ClientSnapshot) -> PidIdentity {
        let Some(recorded) = client.started_at else {
            return PidIdentity::Matches;
        };
        if client
            .verified_at
            .is_some_and(|at| at.elapsed() < IDENTITY_TRUST)
        {
            return PidIdentity::Matches;
        }
        let identity = Self::classify_identity(Some(recorded), self.process_start_time(client.pid));
        if identity == PidIdentity::Matches {
            self.mark_verified(client.pid, recorded);
        }
        identity
    }

    /// Note that `pid` still started at `started_at`, unless its entry was
    /// meanwhile replaced by a registration with another start time.
    fn mark_verified(&self, pid: u32, started_at: u64) {
        if let Some(info) = self.inner.lock_or_recover().get_mut(&pid)
            && info.started_at == Some(started_at)
        {
            info.verified_at = Some(Instant::now());
        }
    }

    /// Whether `pid` is currently in the registry.
    #[must_use]
    pub fn is_registered(&self, pid: u32) -> bool {
        self.inner.lock_or_recover().contains_key(&pid)
    }

    /// Remove a client PID from the registry.
    pub fn unregister(&self, pid: u32) {
        self.inner.lock_or_recover().remove(&pid);
    }

    /// Update the tracked workspace; returns `false` if `pid` is not registered.
    #[must_use]
    pub fn update_workspace(&self, pid: u32, cwd: &Path) -> bool {
        let workspace = Workspace::resolve(cwd.to_path_buf());
        let mut updated = false;
        self.inner.lock_or_recover().entry(pid).and_modify(|info| {
            info.workspace = Some(workspace);
            updated = true;
        });
        updated
    }

    /// Whether `pid` exists, via `kill(pid, 0)`; EPERM counts as alive.
    #[cfg(unix)]
    #[must_use]
    pub fn is_client_alive(pid: u32) -> bool {
        let Ok(pid_i32) = i32::try_from(pid) else {
            return false;
        };

        match kill(Pid::from_raw(pid_i32), None) {
            Ok(()) | Err(nix::errno::Errno::EPERM) => true,
            Err(_) => false,
        }
    }

    /// Always `true` on non-Unix: there is no way to verify, so never prune.
    #[cfg(not(unix))]
    #[must_use]
    pub fn is_client_alive(_pid: u32) -> bool {
        true
    }

    /// Prune dead clients from the registry.
    ///
    /// Removes dead or confirmed-recycled PIDs and returns them for watcher cleanup.
    #[must_use]
    pub fn prune_dead_clients(&self) -> Vec<u32> {
        let mut dead_pids = Vec::new();

        for client in self.client_snapshots(None) {
            if !Self::is_client_alive(client.pid)
                || self.pid_identity(&client) == PidIdentity::Recycled
            {
                dead_pids.push(client.pid);
            }
        }

        if !dead_pids.is_empty() {
            let mut guard = self.inner.lock_or_recover();
            for pid in &dead_pids {
                guard.remove(pid);
            }
            drop(guard);
            debug_log!(
                "agent",
                "Pruned {} dead clients from registry",
                dead_pids.len()
            );
        }

        dead_pids
    }

    /// Ring the repaint doorbell for all clients, or those whose own repository
    /// (outside one, directory) is `target`, pruning dead PIDs. `target` must
    /// already be canonical.
    pub fn notify_repaint(&self, target: Option<&Path>) {
        self.ring_clients(self.client_snapshots(target), None);
    }

    /// Ask every client to reload: write `<pid>.reload`, then ring.
    pub fn notify_reload(&self) {
        debug_log!("agent", "Notifying clients to reload via SIGURG");
        self.ring_clients(self.client_snapshots(None), Some(ShellFlag::Reload));
    }

    /// Copy the clients `target` concerns out (all for `None`), so the
    /// broadcast loop never holds the lock during syscalls.
    fn client_snapshots(&self, target: Option<&Path>) -> Vec<ClientSnapshot> {
        self.inner
            .lock_or_recover()
            .iter()
            .filter(|(_, info)| info.subscribes_to(target))
            .map(|(pid, info)| info.snapshot(*pid))
            .collect()
    }

    fn ring_clients(&self, clients: Vec<ClientSnapshot>, flag: Option<ShellFlag>) {
        #[cfg(not(unix))]
        {
            let _ = (clients, flag);
        }
        #[cfg(unix)]
        {
            let _ring = crate::profiling::Timer::new("doorbell_broadcast");
            let shell_dir = flag.and_then(|_| self.shell_dir.clone().or_else(default_shell_dir));

            let mut stale: Vec<u32> = Vec::new();
            let mut rung = 0_usize;

            for client in clients {
                match self.pid_identity(&client) {
                    PidIdentity::Matches => {}
                    PidIdentity::Recycled => {
                        stale.push(client.pid);
                        continue;
                    }
                    PidIdentity::Unverified => continue,
                }

                if self.deliver(client.pid, flag.zip(shell_dir.as_deref())) {
                    rung = rung.saturating_add(1);
                } else {
                    stale.push(client.pid);
                }
            }
            crate::profiling::gauge("doorbell_rung", rung);

            if !stale.is_empty() {
                let mut guard = self.inner.lock_or_recover();
                for pid in stale {
                    guard.remove(&pid);
                }
            }
        }
    }

    /// Write `flag` (if any), then ring; `false` means the PID is gone. The flag
    /// must exist before the doorbell, and dead PIDs get no orphan flag.
    #[cfg(unix)]
    fn deliver(&self, pid: u32, flag: Option<(ShellFlag, &Path)>) -> bool {
        if let Some((flag_kind, dir)) = flag {
            if !Self::is_client_alive(pid) {
                return false;
            }
            if let Err(e) = write_shell_flag(dir, pid, flag_kind) {
                debug_log!(
                    "agent",
                    "Failed to write {} flag for {pid}: {e}",
                    flag_kind.suffix()
                );
            }
        }

        // EPERM: the process exists but we lack permission -- keep it.
        !matches!((self.doorbell)(pid), Err(nix::errno::Errno::ESRCH))
    }

    /// Create a shared reference suitable for passing between subsystems.
    #[must_use]
    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Whether [`Self::notify_repaint`] for canonical `repo` would ring anyone.
    #[must_use]
    pub fn has_subscriber(&self, repo: &Path) -> bool {
        self.inner
            .lock_or_recover()
            .values()
            .any(|info| info.subscribes_to(Some(repo)))
    }

    /// Number of registered clients.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.lock_or_recover().len()
    }

    /// Whether the registry is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod doorbell_tests;

#[cfg(all(test, unix))]
mod subscription_tests;
