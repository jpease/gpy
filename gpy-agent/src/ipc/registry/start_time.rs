//! Process start times, to tell a live shell from a recycled PID.

/// Reads process start times (epoch seconds).
///
/// On Linux the start time is the boot time plus the process's start ticks,
/// and the boot time moves with the wall clock. A table reads the boot time
/// once and keeps it, so two reads through one table agree across a clock
/// step; a new table reads in the wall-clock scale of now.
#[derive(Default)]
pub(super) struct ProcessTable {
    #[cfg(target_os = "linux")]
    boot_secs: Option<u64>,
}

impl ProcessTable {
    /// Start time (epoch seconds) of the process occupying `pid`, if
    /// determinable.
    #[cfg(target_os = "linux")]
    pub(super) fn start_time_secs(&mut self, pid: u32) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // Field 22, `starttime`, in clock ticks since boot. The command name
        // (field 2) may hold spaces and parentheses, so count from its last
        // `)`: the next token is field 3.
        let ticks: u64 = stat
            .rsplit_once(')')?
            .1
            .split_ascii_whitespace()
            .nth(19)?
            .parse()
            .ok()?;
        let hz = nix::unistd::sysconf(nix::unistd::SysconfVar::CLK_TCK)
            .ok()
            .flatten()
            .and_then(|hz| u64::try_from(hz).ok())?;
        if self.boot_secs.is_none() {
            self.boot_secs = linux_boot_secs();
        }
        let boot = self.boot_secs?;
        boot.checked_add(ticks.checked_div(hz)?)
    }

    /// Start time (epoch seconds) of the process occupying `pid`, if
    /// determinable.
    #[cfg(target_os = "macos")]
    #[expect(
        clippy::unused_self,
        reason = "the macOS start time is absolute; Linux keeps a boot time in the table"
    )]
    #[allow(unsafe_code, reason = "proc_pidinfo(2) has no safe wrapper")]
    pub(super) fn start_time_secs(&mut self, pid: u32) -> Option<u64> {
        let c_pid = libc::c_int::try_from(pid).ok()?;
        let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        // SAFETY: `info` is a zeroed `proc_bsdinfo` of exactly `size` bytes,
        // and `proc_pidinfo` writes at most `size` bytes into it.
        let written = unsafe {
            libc::proc_pidinfo(
                c_pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // SAFETY: `proc_bsdinfo` is plain integers and byte arrays, valid
        // zeroed and here fully written by the kernel.
        Some(unsafe { info.assume_init() }.pbi_start_tvsec)
    }

    /// Start times are unknown here; callers treat that as uncertain.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[expect(clippy::unused_self, reason = "no start-time source on this platform")]
    pub(super) const fn start_time_secs(&mut self, _pid: u32) -> Option<u64> {
        None
    }
}

/// The boot time (epoch seconds), from `btime` in `/proc/stat`.
#[cfg(target_os = "linux")]
fn linux_boot_secs() -> Option<u64> {
    std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

// Only where a start time can be read: elsewhere it is `None` by design.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::ProcessTable;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// This process started before now and not long before the test ran.
    #[test]
    fn reads_own_start_time() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let started = ProcessTable::default()
            .start_time_secs(std::process::id())
            .expect("own start time");
        assert!(started <= now.saturating_add(1), "{started} after {now}");
        assert!(
            started + 3600 > now,
            "{started} more than an hour before {now}"
        );
    }

    /// A child spawned now starts no earlier than this process, and an
    /// exited, reaped child has no start time.
    #[test]
    fn a_reaped_child_has_no_start_time() {
        let mut table = ProcessTable::default();
        let own = table.start_time_secs(std::process::id()).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let child_start = table.start_time_secs(pid).expect("child start time");
        assert!(child_start >= own);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(table.start_time_secs(pid), None);
    }
}
