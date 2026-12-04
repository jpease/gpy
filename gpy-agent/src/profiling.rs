//! Opt-in operation timing, enabled by setting `GPY_PROFILE` to a true flag
//! value (`1`, `true`, `yes`, `on`).

use crate::env_config::PROFILE;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static PROFILE_ENABLED: OnceLock<bool> = OnceLock::new();

/// Whether profiling is on (`GPY_PROFILE` set to a true flag value); read once and cached for the process.
#[must_use]
pub fn is_profile_enabled() -> bool {
    *PROFILE_ENABLED.get_or_init(|| PROFILE.flag())
}

static PROCESS_ENTRY_US: OnceLock<u64> = OnceLock::new();

/// Record the wall-clock time (epoch microseconds) at which `main` was
/// entered, when profiling is on. Call it first in `main`: everything before
/// it (fork, exec, dynamic loading, runtime init) is not ours to time, so the
/// stamp splits `startup_us` there ([`process_entry_us`]).
pub fn stamp_process_entry() {
    if is_profile_enabled() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
            });
        let _ = PROCESS_ENTRY_US.set(now);
    }
}

/// The epoch microseconds [`stamp_process_entry`] recorded, if it ran with profiling on.
#[must_use]
pub fn process_entry_us() -> Option<u64> {
    PROCESS_ENTRY_US.get().copied()
}

/// Scope guard: on drop, appends `name` and the elapsed microseconds to `profile.log` when profiling is enabled.
pub struct Timer {
    name: &'static str,
    /// `None` when profiling is off, so a disabled timer reads no clock.
    start: Option<Instant>,
}

impl Timer {
    /// Start timing an operation.
    #[must_use]
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            start: is_profile_enabled().then(Instant::now),
        }
    }
}

/// Append one `timer=<name> elapsed_us=<n>` line for an interval measured
/// elsewhere (a wait between two threads), when profiling is on.
pub fn record(name: &'static str, elapsed: Duration) {
    if is_profile_enabled() {
        let elapsed_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        crate::debug::append_profile_line(&format!(
            "pid={} timer={name} elapsed_us={elapsed_us}",
            std::process::id()
        ));
    }
}

/// Append one `counter=<name>` line for an event with no duration (a rescan,
/// a coalesced event), when profiling is on.
pub fn count(name: &'static str) {
    if is_profile_enabled() {
        crate::debug::append_profile_line(&format!("pid={} counter={name}", std::process::id()));
    }
}

/// Append one `gauge=<name> value=<n>` line for a level sampled at a point
/// (queue depth, clients rung), when profiling is on.
pub fn gauge(name: &'static str, value: usize) {
    if is_profile_enabled() {
        crate::debug::append_profile_line(&format!(
            "pid={} gauge={name} value={value}",
            std::process::id()
        ));
    }
}

/// Git subprocesses between spawn and exit, for the `git_inflight` gauge.
static GIT_INFLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Scope guard around one git subprocess. With profiling on it samples the
/// `git_inflight` gauge at start (this process included) and records
/// `git_subprocess`, the time from spawn to exit, on drop. Off, it does nothing.
pub struct GitSubprocess {
    /// `None` when profiling is off.
    start: Option<Instant>,
}

impl GitSubprocess {
    /// Mark a git subprocess as started.
    #[must_use]
    pub fn begin() -> Self {
        use std::sync::atomic::Ordering;
        let start = is_profile_enabled().then(|| {
            let inflight = GIT_INFLIGHT
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            gauge("git_inflight", inflight);
            Instant::now()
        });
        Self { start }
    }
}

impl Drop for GitSubprocess {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            record("git_subprocess", start.elapsed());
            GIT_INFLIGHT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Scope guard: on drop, records `gauge=<name> value=<n>` with the CPU time
/// (user + system, microseconds) this whole process used since it was
/// created, when profiling is on. It counts every thread, so overlapping work
/// (a scan on another thread) is included; compare it with the wall-clock
/// timer for the same span to see how CPU-bound the span was. Unix only.
pub struct CpuSpan {
    name: &'static str,
    /// `None` when profiling is off or the platform has no sampler.
    start_us: Option<u64>,
}

impl CpuSpan {
    /// Start sampling CPU time.
    #[must_use]
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            start_us: if is_profile_enabled() {
                process_cpu_us()
            } else {
                None
            },
        }
    }
}

impl Drop for CpuSpan {
    fn drop(&mut self) {
        if let Some(start) = self.start_us
            && let Some(end) = process_cpu_us()
        {
            let delta = usize::try_from(end.saturating_sub(start)).unwrap_or(usize::MAX);
            gauge(self.name, delta);
        }
    }
}

/// User plus system CPU time of this process in microseconds.
#[cfg(unix)]
fn process_cpu_us() -> Option<u64> {
    use nix::sys::resource::{UsageWho, getrusage};
    use nix::sys::time::TimeValLike;
    let usage = getrusage(UsageWho::RUSAGE_SELF).ok()?;
    let total = usage
        .user_time()
        .num_microseconds()
        .saturating_add(usage.system_time().num_microseconds());
    u64::try_from(total).ok()
}

#[cfg(not(unix))]
fn process_cpu_us() -> Option<u64> {
    None
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            record(self.name, start.elapsed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_constructs_and_drops_without_panic() {
        let timer = Timer::new("test_operation");
        drop(timer);
    }
}
