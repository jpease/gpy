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
