//! Spawn-and-wait with a hard timeout and process-group termination.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::mpsc;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

/// Grace period after `SIGTERM` before escalating to `SIGKILL` on timeout.
const TIMEOUT_KILL_GRACE: Duration = Duration::from_millis(250);

/// How often a timed-out group is checked once its leader has exited.
#[cfg(unix)]
const GROUP_POLL: Duration = Duration::from_millis(5);

/// The program `name` in the first of `dirs` that holds it, so that a caller
/// searching absolute entries only never runs one from its working directory.
pub(crate) fn find_program(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| {
            let mut candidate = dir.join(name).into_os_string();
            candidate.push(std::env::consts::EXE_SUFFIX);
            PathBuf::from(candidate)
        })
        .find(|candidate| is_executable(candidate))
}

/// Whether `path` is a file this user could run.
fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Why a timed-waited child process didn't produce output.
#[derive(Debug)]
pub enum WaitError {
    /// The child's I/O failed.
    Io(std::io::Error),
    /// The wait exceeded `timeout`.
    TimedOut(Duration),
    /// The wait thread exited without sending a result.
    WorkerDisconnected,
}

impl std::fmt::Display for WaitError {
    #[allow(
        clippy::use_debug,
        reason = "Duration has no Display impl; `{:?}` gives the existing readable form (e.g. 2s) in this error text"
    )]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::TimedOut(timeout) => write!(f, "timed out after {timeout:?}"),
            Self::WorkerDisconnected => write!(f, "worker exited without a result"),
        }
    }
}

impl std::error::Error for WaitError {}

/// A running child that leads its own process group, to be collected by
/// [`wait_with_timeout`] or one of its variants.
#[derive(Debug)]
pub struct BoundedChild {
    child: Child,
    /// Its entry among the children an interrupt ends.
    #[cfg(unix)]
    listed: Option<crate::interrupt::Listed>,
}

impl BoundedChild {
    /// Read the child's output until every writer has closed it, then
    /// collect the child.
    ///
    /// # Errors
    /// If reading or waiting fails.
    fn wait_with_output(self) -> std::io::Result<Output> {
        let output = self.child.wait_with_output();
        // Only now: the PID is the child's until it is collected.
        #[cfg(unix)]
        drop(self.listed);
        output
    }
}

/// Spawn `command` in its own process group. In a process that called
/// `interrupt::end_children_on_interrupt`, a signal that ends the process
/// ends the child too.
///
/// # Errors
/// If the program cannot be started.
pub fn spawn_bounded(command: &mut Command) -> std::io::Result<BoundedChild> {
    spawn_in_own_process_group(command);
    #[cfg(unix)]
    {
        let (child, listed) = crate::interrupt::spawn(command)?;
        Ok(BoundedChild { child, listed })
    }
    #[cfg(not(unix))]
    {
        command.spawn().map(|child| BoundedChild { child })
    }
}

/// Put the child in its own process group so `killpg` also reaches
/// descendants holding its pipes open, and a Ctrl-C does not reach it. For a
/// child nothing waits for; see [`spawn_bounded`] for the others. No-op off
/// Unix.
pub fn spawn_in_own_process_group(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    {
        let _ = command;
    }
}

/// Wait for a child with a hard timeout, then `SIGTERM`/`SIGKILL` its group.
///
/// The wait runs on a side thread: `wait_with_output` blocks until every pipe
/// writer closes, which a `SIGTERM`-ignoring grandchild could delay forever.
/// Requires piped stdout/stderr.
///
/// # Errors
/// Returns [`WaitError`] if the child's I/O fails or the timeout expires.
pub fn wait_with_timeout(child: BoundedChild, timeout: Duration) -> Result<Output, WaitError> {
    wait_with_timeout_and_grace(child, timeout, TIMEOUT_KILL_GRACE)
}

/// [`wait_with_timeout`] with `grace` between `SIGTERM` and `SIGKILL`, for a
/// child that holds `SIGTERM` off while it does something that must not be cut
/// short. Returns as soon as the child and all it started in its group exit.
///
/// # Errors
/// Returns [`WaitError`] if the child's I/O fails or the timeout expires.
pub fn wait_with_timeout_and_grace(
    child: BoundedChild,
    timeout: Duration,
    grace: Duration,
) -> Result<Output, WaitError> {
    wait_with_timeout_and_reap(child, timeout, grace, Duration::ZERO)
}

/// [`wait_with_timeout_and_grace`] that waits up to `reap` after `SIGKILL`
/// for the child to be gone, for a caller about to exit: nothing would be
/// left to collect it.
///
/// # Errors
/// Returns [`WaitError`] if the child's I/O fails or the timeout expires.
pub fn wait_with_timeout_and_reap(
    child: BoundedChild,
    timeout: Duration,
    grace: Duration,
    reap: Duration,
) -> Result<Output, WaitError> {
    let raw_pid = child.child.id();

    // If the child somehow survives SIGKILL this thread leaks, but never blocks the caller.
    let (result_tx, result_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = result_tx.send(child.wait_with_output());
    });

    match result_rx.recv_timeout(timeout) {
        Ok(outcome) => outcome.map_err(WaitError::Io),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            terminate_timed_out_child(raw_pid, &result_rx, grace, reap);
            Err(WaitError::TimedOut(timeout))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(WaitError::WorkerDisconnected),
    }
}

/// `SIGTERM` the group, give it up to `grace` to end, then `SIGKILL` what is
/// left and wait up to `reap` for the child. No-op off Unix.
fn terminate_timed_out_child(
    raw_pid: u32,
    result_rx: &mpsc::Receiver<std::io::Result<Output>>,
    grace: Duration,
    reap: Duration,
) {
    #[cfg(unix)]
    {
        let Ok(leader) = i32::try_from(raw_pid).map(nix::unistd::Pid::from_raw) else {
            return;
        };
        let asked = Instant::now();
        let _ = nix::sys::signal::killpg(leader, nix::sys::signal::Signal::SIGTERM);
        // Once the waiting thread has collected the child, a process that
        // held none of its pipes can still be in the group.
        if result_rx.recv_timeout(grace).is_ok() && group_empties(leader, asked, grace) {
            return;
        }
        let killed = Instant::now();
        // The waiting thread collects the child.
        crate::interrupt::kill_until_empty(&mut [Some(leader)], |_| {});
        let _ = result_rx.recv_timeout(reap.saturating_sub(killed.elapsed()));
    }
    #[cfg(not(unix))]
    {
        let _ = (raw_pid, result_rx, grace, reap);
    }
}

/// Whether the group of `leader` is empty before `grace` has passed since
/// `asked`. No process gets the ID of a group that has a member, so what each
/// check finds is the same group.
#[cfg(unix)]
fn group_empties(leader: nix::unistd::Pid, asked: Instant, grace: Duration) -> bool {
    loop {
        if nix::sys::signal::killpg(leader, None).is_err() {
            return true;
        }
        if asked.elapsed() >= grace {
            return false;
        }
        std::thread::sleep(GROUP_POLL);
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::process::Stdio;
    #[cfg(not(unix))]
    use std::time::Instant;

    #[test]
    fn wait_with_timeout_times_out_on_hung_process() {
        #[cfg(unix)]
        let mut command = {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        #[cfg(not(unix))]
        let mut command = {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]);
            c
        };
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = spawn_bounded(&mut command).expect("spawn sleep");

        let start = Instant::now();
        let result = wait_with_timeout(child, Duration::from_millis(200));
        let elapsed = start.elapsed();

        assert!(result.is_err(), "hung command should time out");
        assert!(
            elapsed < Duration::from_secs(5),
            "watchdog should return promptly after timeout, took {elapsed:?}"
        );
    }

    /// Only process-group `SIGKILL` can reap a `TERM`-trapping shell's `sleep` child.
    #[cfg(unix)]
    #[test]
    fn wait_with_timeout_times_out_when_sigterm_is_ignored() {
        let mut command = Command::new("sh");
        command.args(["-c", "trap '' TERM; sleep 30"]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = spawn_bounded(&mut command).expect("spawn sh");

        let start = Instant::now();
        let result = wait_with_timeout(child, Duration::from_millis(200));
        let elapsed = start.elapsed();

        assert!(result.is_err(), "SIGTERM-ignoring command should time out");
        assert!(
            elapsed < Duration::from_secs(3),
            "wait must return promptly after SIGKILL escalation, took {elapsed:?}"
        );
    }

    /// Run `script` with `args` in a group of its own, time it out after
    /// `timeout`, and return whether that left the group empty; a member left
    /// is killed.
    #[cfg(unix)]
    fn timeout_empties_group(
        script: &str,
        args: &[&std::path::Path],
        timeout: Duration,
        grace: Duration,
    ) -> bool {
        let mut command = Command::new("sh");
        command.args(["-c", script, "sh"]).args(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = spawn_bounded(&mut command).expect("spawn sh");
        let group = nix::unistd::Pid::from_raw(i32::try_from(child.child.id()).expect("a PID"));

        let result = wait_with_timeout_and_grace(child, timeout, grace);
        assert!(matches!(result, Err(WaitError::TimedOut(_))), "{result:?}");

        // A dead member counts until it is collected.
        let empty = group_empties(group, Instant::now(), Duration::from_secs(2));
        crate::interrupt::kill_until_empty(&mut [Some(group)], |_| {});
        empty
    }

    /// On macOS a process being forked can miss the group's `SIGKILL` (#351).
    /// Whether one does is up to the kernel: a single kill left a member in 9
    /// of 12 runs of this script, so it passes four with a chance of about
    /// 1 in 250.
    #[cfg(unix)]
    #[test]
    fn a_timeout_leaves_nothing_of_a_group_that_keeps_forking() {
        for _ in 0_u8..4_u8 {
            assert!(
                timeout_empties_group(
                    "trap '' TERM; while :; do sleep 20 >/dev/null 2>&1 & done",
                    &[],
                    Duration::from_millis(40),
                    Duration::from_millis(20),
                ),
                "a member of the group outlived the timeout"
            );
        }
    }

    /// The child ends at `SIGTERM`; what it started ignores that and holds
    /// none of its pipes.
    #[cfg(unix)]
    #[test]
    fn a_timeout_ends_what_outlives_the_child() {
        assert!(
            timeout_empties_group(
                "trap '' TERM; sleep 30 >/dev/null 2>&1 & trap - TERM; wait",
                &[],
                Duration::from_millis(300),
                Duration::from_millis(50),
            ),
            "a member of the group outlived the timeout"
        );
    }

    /// The grace is the whole group's, also when the child ends at once.
    #[cfg(unix)]
    #[test]
    fn a_timeout_gives_what_outlives_the_child_its_grace() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let saved = dir.path().join("saved");
        let empty = timeout_empties_group(
            "(trap 'sleep 0.2; echo >\"$1\"; exit' TERM; while :; do sleep 0.02; done) \
             >/dev/null 2>&1 & wait",
            &[&saved],
            Duration::from_millis(500),
            Duration::from_secs(10),
        );
        assert!(saved.exists(), "killed before its grace was over");
        assert!(empty, "a member of the group outlived the timeout");
    }
}
