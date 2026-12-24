//! The descriptors `gpy-agent start` was launched with. The daemon runs in a
//! forked process and never calls `exec`, so close-on-exec does not apply: it
//! has to close them itself, or it would hold its launcher's locks, pipes and
//! files for as long as it runs.

use std::io::Result;
use std::os::fd::{AsRawFd as _, RawFd};

/// Lists the calling process's open descriptors, one entry per number.
const FD_DIR: &str = "/dev/fd";

/// The open descriptors above stderr at the time of [`Self::capture`].
///
/// Taken before GPY opens anything, because a list made in the daemon would
/// also hold descriptors GPY must keep and cannot name: Tokio keeps the
/// socket pair of its signal handling in a static from the first runtime on,
/// and the start lock and startup pipe are open too.
#[derive(Debug)]
pub struct LauncherFds(Result<Vec<RawFd>>);

impl LauncherFds {
    /// List the descriptors open now. Call it first, from a process with one
    /// thread and no runtime yet.
    #[must_use]
    pub fn capture() -> Self {
        Self(open_fds())
    }

    /// Close them, in the daemon only: the launching process keeps its own.
    pub(super) fn close(self) {
        match self.0 {
            Ok(fds) => {
                for fd in fds {
                    let _ = nix::unistd::close(fd);
                }
            }
            Err(e) => crate::warn_log!(
                "agent",
                "Cannot list {FD_DIR} ({e}); descriptors of the process that started the agent stay open"
            ),
        }
    }
}

/// The open descriptors above stderr.
///
/// # Errors
/// Returns an error if [`FD_DIR`] or `/dev/null` cannot be read.
fn open_fds() -> Result<Vec<RawFd>> {
    let mut fds = Vec::new();
    for entry in std::fs::read_dir(FD_DIR)? {
        if let Some(fd) = entry?.file_name().to_str().and_then(|n| n.parse().ok())
            && fd > libc::STDERR_FILENO
        {
            fds.push(fd);
        }
    }
    // The listing names its own descriptor, which is closed by now. An open
    // takes the lowest free number, so this one gets the same; left in, it
    // would close whatever GPY opens there next.
    let listing = std::fs::File::open("/dev/null")?.as_raw_fd();
    fds.retain(|&fd| fd != listing);
    Ok(fds)
}
