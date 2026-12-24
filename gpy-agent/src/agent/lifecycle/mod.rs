//! Agent daemon lifecycle: runtime paths, socket discovery, compatibility
//! checks, and Unix daemon startup.
//!
//! This module wires the concerns together; each has its own file: `outcome`
//! (result types every platform shares), `client` (requests to a running
//! agent), `liveness` (is it alive, and what to do about it), `start` (the
//! daemon fork), `launcher_fds` (what the daemon must not keep open) and, off
//! Unix, `unsupported`.

#[cfg(unix)]
mod client;
#[cfg(unix)]
mod launcher_fds;
#[cfg(unix)]
mod liveness;
mod outcome;
#[cfg(unix)]
mod start;
#[cfg(not(unix))]
mod unsupported;

#[cfg(unix)]
pub use client::AgentClient;
#[cfg(unix)]
pub use launcher_fds::LauncherFds;
#[cfg(unix)]
pub use liveness::inspect_socket;
#[cfg(unix)]
pub(crate) use liveness::remove_socket_if_unchanged;
pub use outcome::{
    ProtocolMismatch, SocketCheck, StartNotice, StartOutcome, StatusProbe, protocol_mismatch,
};
#[cfg(unix)]
pub(crate) use start::StartupHandoff;
#[cfg(unix)]
pub use start::start_background_agent;
#[cfg(not(unix))]
pub use unsupported::{AgentClient, LauncherFds, start_background_agent};

use crate::Result;
use crate::paths::SocketPath;

/// Create the default runtime directory when `socket` lives there (no
/// `--socket`/`GPY_AGENT_SOCKET_PATH` override). Only the start path calls this.
///
/// # Errors
/// Returns an error when there is no runtime directory (no usable
/// `XDG_RUNTIME_DIR`, `XDG_CACHE_HOME` or `HOME`) or it cannot be created.
pub fn ensure_runtime_dir(socket: &SocketPath) -> Result<()> {
    if socket.is_override() {
        return Ok(());
    }
    let path = crate::paths::runtime_dir()?;
    std::fs::create_dir_all(&path).map_err(|e| crate::Error::Agent {
        message: format!("cannot create runtime directory {}", path.display()),
        source: Some(Box::new(e)),
    })
}

/// How the directory of `socket` may be repaired, by where [`SocketPath`] took
/// the path from: GPY's own runtime directory is tightened, while a
/// user-chosen `--socket` or `GPY_AGENT_SOCKET_PATH` directory is never chmod'ed.
#[cfg(unix)]
#[must_use]
pub const fn socket_dir_repair(socket: &SocketPath) -> crate::ipc::server::DirRepair {
    if socket.is_override() {
        crate::ipc::server::DirRepair::Refuse
    } else {
        crate::ipc::server::DirRepair::Tighten
    }
}

/// What became of a config reload request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigReload {
    /// The agent loaded and applied the configuration.
    Applied,
    /// No agent is listening, so the configuration applies at the next start.
    NotRunning,
    /// The agent refused the configuration and kept its previous one; holds
    /// the agent's reason.
    Rejected(String),
}
