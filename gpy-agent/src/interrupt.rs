//! Ends the children of a command with it: `gpy prompt`, `gpy doctor`,
//! `gpy uninstall` and `gpy-agent oneshot`.
//!
//! A child under a time limit leads its own process group, so the limit can
//! kill everything that child started ([`crate::process`]). A Ctrl-C or a
//! hang-up goes to the terminal's foreground group, though, and `kill` to one
//! process: each ended the command and left such a child running, with no one
//! to enforce its limit (#337).
//!
//! After [`end_children_on_interrupt`] the first such child installs a signal
//! handler. The handler kills the group of every child that still runs, then
//! ends this process by the same signal, so the shell sees what it saw
//! without one. The agent never opts in: it runs these children from many
//! threads and shuts down on its own terms.
//!
//! A signal can arrive between a child's start and the moment its PID is
//! known here. The handler then only records the signal, and the thread that
//! starts the child ends the process once the child is listed.

use nix::errno::Errno;
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, killpg, raise, sigaction};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;
use std::process::{Child, Command};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::SeqCst};

/// The signals a terminal, a session or a plain `kill` ends a process with.
const SIGNALS: [Signal; 4] = [
    Signal::SIGHUP,
    Signal::SIGINT,
    Signal::SIGQUIT,
    Signal::SIGTERM,
];

/// Whether this process opted in.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Installs the handler with the first child.
static HANDLER: Once = Once::new();

/// The signal that is ending this process; 0 while none is.
static RECEIVED: AtomicI32 = AtomicI32::new(0);

/// How many threads are starting a child that is not in [`GROUPS`] yet.
static STARTING: AtomicUsize = AtomicUsize::new(0);

/// The process groups of the running children; 0 marks a free slot. A prompt
/// runs at most one version probe per language it can probe (ten) at once,
/// or three git commands.
static GROUPS: [AtomicI32; 32] = [const { AtomicI32::new(0) }; 32];

/// Whether a thread is in [`end_process`].
static ENDING: AtomicBool = AtomicBool::new(false);

/// How often the groups are killed, a millisecond apart. One or two rounds
/// empty them; the rest is for a machine too busy to end a process at once,
/// and a bound for a process the kernel cannot end.
const KILL_ROUNDS: u32 = 50;

/// From now on, a signal that ends this process first kills every child
/// started by [`crate::process::spawn_bounded`], with all that child started.
/// Costs one store until there is such a child. A signal this process ignores
/// or handles stays that way.
pub fn end_children_on_interrupt() {
    ENABLED.store(true, SeqCst);
}

/// A child's entry in [`GROUPS`], from its start until it is collected.
#[derive(Debug)]
pub(crate) struct Listed(&'static AtomicI32);

impl Listed {
    fn new(child: &Child) -> Option<Self> {
        let group = i32::try_from(child.id()).ok()?;
        GROUPS
            .iter()
            .find(|slot| slot.compare_exchange(0, group, SeqCst, SeqCst).is_ok())
            .map(Self)
    }
}

impl Drop for Listed {
    /// Does not return when a signal is ending this process: a caller that
    /// went on would take the killed child for one that failed.
    fn drop(&mut self) {
        self.0.store(0, SeqCst);
        stop_if_interrupted();
    }
}

/// Spawn `command`, which must lead its own process group, and list it for
/// the handler if this process opted in. Keep the entry until the child has
/// been collected.
///
/// # Errors
/// If the program cannot be started.
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<(Child, Option<Listed>)> {
    if !ENABLED.load(SeqCst) {
        return command.spawn().map(|child| (child, None));
    }
    HANDLER.call_once(install_handler);
    // Counted before the check: either the handler sees this start and leaves
    // the end to it, or the check sees the signal and nothing is started.
    STARTING.fetch_add(1, SeqCst);
    if RECEIVED.load(SeqCst) != 0_i32 {
        finish_start();
    }
    let started = command.spawn().map(|child| {
        let listed = Listed::new(&child);
        (child, listed)
    });
    finish_start();
    started
}

/// Uncount a start whose child, if any, is listed. Does not return when a
/// signal is ending this process.
fn finish_start() {
    STARTING.fetch_sub(1, SeqCst);
    stop_if_interrupted();
}

/// Go no further when a signal is ending this process, and end it unless a
/// child is still being started: the thread that starts it does so then.
fn stop_if_interrupted() {
    let number = RECEIVED.load(SeqCst);
    if number == 0_i32 {
        return;
    }
    if STARTING.load(SeqCst) == 0 {
        end_process(number);
    }
    loop {
        std::thread::park();
    }
}

#[allow(unsafe_code, reason = "sigaction(2) has no safe wrapper")]
fn install_handler() {
    let blocked = SIGNALS.into_iter().collect::<SigSet>();
    let action = SigAction::new(SigHandler::Handler(on_signal), SaFlags::SA_RESTART, blocked);
    for signal in SIGNALS {
        if has_default_action(signal) {
            // SAFETY: `on_signal` only calls async-signal-safe functions and
            // touches no memory but lock-free atomics.
            let _ = unsafe { sigaction(signal, &action) };
        }
    }
}

/// Whether `signal` has its default action. It does not under `nohup` or in
/// a job a script put in the background, where it must stay ignored.
#[allow(
    unsafe_code,
    clippy::as_conversions,
    reason = "nix cannot query an action without replacing it; `Signal` is a C enum"
)]
fn has_default_action(signal: Signal) -> bool {
    let mut current = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    // SAFETY: without a new action, `sigaction` only writes the current one
    // to `current`, which is valid for that write.
    let queried = unsafe { libc::sigaction(signal as i32, std::ptr::null(), current.as_mut_ptr()) };
    // SAFETY: `sigaction` holds integers, a signal set and an optional
    // function pointer, all valid when zeroed, and the kernel filled it in.
    queried == 0 && unsafe { current.assume_init() }.sa_sigaction == libc::SIG_DFL
}

/// The handler. A second signal does not wait for a child being started: a
/// program on a file system that hangs can hold its start up for good.
extern "C" fn on_signal(number: i32) {
    let repeated = RECEIVED.swap(number, SeqCst) != 0_i32;
    if repeated || STARTING.load(SeqCst) == 0 {
        end_process(number);
    }
}

/// Kill every listed group and end this process by signal `number`. Returns
/// only when another call is doing that already. Async-signal-safe.
fn end_process(number: i32) {
    if ENDING.swap(true, SeqCst) {
        return;
    }
    kill_groups();
    die_by(number);
}

/// `SIGKILL` every listed group: these programs only answer a query, so there
/// is nothing to save, and nobody is left to follow a `SIGTERM` up.
fn kill_groups() {
    let mut leaders = GROUPS.each_ref().map(|slot| {
        let leader = Pid::from_raw(slot.load(SeqCst));
        // Its waiting thread may have collected the child without having
        // freed the slot yet, and then the PID may be another process's. A
        // PID that is still this process's child cannot be.
        let running = leader.as_raw() != 0_i32 && collect(leader) != Err(Errno::ECHILD);
        running.then_some(leader)
    });
    kill_until_empty(&mut leaders, |leader| {
        let _ = collect(leader);
    });
}

/// `SIGKILL` the group of each of `leaders` until it is empty, for at most
/// [`KILL_ROUNDS`]; an entry whose group is empty becomes `None`.
/// Async-signal-safe if `collect_leader` is.
///
/// Once is not enough on macOS, where a process being forked meanwhile can
/// miss the signal. Its parent is in the group until that fork is done, so
/// the signal is sent again until the group is empty.
///
/// `collect_leader` runs before each signal and collects the leader if it has
/// exited, unless another thread does: uncollected, a dead leader can still
/// count as a member.
///
/// A group must be the caller's at the first signal. No process gets the ID
/// of a group that has a member, so it still is a millisecond later.
pub(crate) fn kill_until_empty(leaders: &mut [Option<Pid>], mut collect_leader: impl FnMut(Pid)) {
    for _ in 0..KILL_ROUNDS {
        for entry in leaders.iter_mut() {
            if let Some(leader) = *entry {
                collect_leader(leader);
                if killpg(leader, Signal::SIGKILL).is_err() {
                    *entry = None;
                }
            }
        }
        if leaders.iter().all(Option::is_none) {
            return;
        }
        wait_for_exits();
    }
}

/// Collect the child `pid` if it has exited.
///
/// # Errors
/// `ECHILD` if it is not, or no longer, a child of this process.
fn collect(pid: Pid) -> nix::Result<WaitStatus> {
    waitpid(pid, Some(WaitPidFlag::WNOHANG))
}

/// Give killed processes a millisecond to be gone.
#[allow(
    unsafe_code,
    reason = "std's sleep does not promise to be async-signal-safe"
)]
fn wait_for_exits() {
    let millisecond = libc::timespec {
        tv_sec: 0,
        tv_nsec: 1_000_000,
    };
    // SAFETY: `nanosleep` only reads the valid timespec it is given, and a
    // null pointer asks for no remaining time.
    let _ = unsafe { libc::nanosleep(&raw const millisecond, std::ptr::null_mut()) };
}

/// End this process by signal `number`, as if there had been no handler.
#[allow(unsafe_code, reason = "sigaction(2) and _exit(2) have no safe wrapper")]
fn die_by(number: i32) -> ! {
    if let Ok(signal) = Signal::try_from(number) {
        let default = SigAction::new(SigHandler::SigDfl, SaFlags::empty(), SigSet::empty());
        // SAFETY: the default action runs no code of this process.
        let _ = unsafe { sigaction(signal, &default) };
        // It is blocked while its handler runs.
        let _ = SigSet::from(signal).thread_unblock();
        let _ = raise(signal);
    }
    // SAFETY: `_exit` takes any status, runs no exit handler and does not
    // return.
    unsafe { libc::_exit(number.saturating_add(128)) }
}

#[cfg(test)]
mod tests {
    use super::{Signal, end_children_on_interrupt, kill_until_empty};
    use std::io::Read as _;
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    /// A process that joins the group after the first signal stands in for
    /// one that missed it while being forked.
    #[test]
    fn a_process_that_missed_the_first_kill_is_killed_too() {
        let sleep_in = |group: i32| {
            Command::new("sleep")
                .arg("30")
                .process_group(group)
                .spawn()
                .expect("spawn sleep")
        };
        let mut leader = sleep_in(0_i32);
        let group = i32::try_from(leader.id()).expect("a PID");
        let mut leaders = [Some(nix::unistd::Pid::from_raw(group))];
        let mut late = None;
        let mut signals_sent = 0_u32;

        kill_until_empty(&mut leaders, |_| {
            if signals_sent == 1 {
                // The leader is not collected yet, so the group exists.
                late = Some(sleep_in(group));
            } else if let Some(child) = late.as_mut() {
                let _ = child.try_wait();
                let _ = leader.try_wait();
            }
            signals_sent = signals_sent.saturating_add(1);
        });

        let _ = leader.wait();
        let mut missed = late.expect("one signal is not enough");
        let ended = missed.try_wait().expect("query the late process");
        let _ = missed.kill();
        let _ = missed.wait();
        assert_eq!(
            ended.and_then(|status| status.signal()),
            Some(libc::SIGKILL),
            "the late process still runs"
        );
        assert_eq!(leaders, [None], "the group is not empty");
    }

    /// The signal arrives before the child has run `exec`, so before its PID
    /// is known here. The process it ends is a second one running this test;
    /// that process and the child share its standard output, which closes
    /// only when both are gone.
    #[test]
    #[allow(unsafe_code, reason = "`pre_exec` is an unsafe fn")]
    fn a_signal_during_a_start_ends_that_child_too() {
        const INTERRUPTED: &str = "GPY_TEST_INTERRUPTED_START";
        if std::env::var_os(INTERRUPTED).is_some() {
            end_children_on_interrupt();
            let mut command = Command::new("sleep");
            command.arg("30");
            let signal_parent = || {
                nix::sys::signal::kill(nix::unistd::getppid(), Signal::SIGINT)?;
                // `spawn` returns at `exec`: let the handler run before it.
                std::thread::sleep(Duration::from_millis(100));
                Ok(())
            };
            // SAFETY: the closure only calls `getppid`, `kill` and
            // `nanosleep`, which are safe between `fork` and `exec`.
            unsafe { command.pre_exec(signal_parent) };
            let child = crate::process::spawn_bounded(&mut command);
            panic!("went on after the signal with {child:?}");
        }

        let mut interrupted = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "interrupt::tests::a_signal_during_a_start_ends_that_child_too",
            ])
            .env(INTERRUPTED, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("run the interrupted process");
        let mut stdout = interrupted.stdout.take().expect("piped stdout");
        let (sender, closed) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(stdout.read_to_end(&mut Vec::new())));
        let status = interrupted.wait().expect("wait for it");

        assert_eq!(
            status
                .signal()
                .and_then(|number| Signal::try_from(number).ok()),
            Some(Signal::SIGINT),
            "{status:?}"
        );
        assert!(
            closed.recv_timeout(Duration::from_secs(10)).is_ok(),
            "the child outlived the process that started it"
        );
    }
}
