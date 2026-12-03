//! Opt-in operation timing, enabled by setting `GPY_PROFILE` to a true flag
//! value (`1`, `true`, `yes`, `on`).

use crate::env_config::PROFILE;
use std::sync::OnceLock;
use std::time::Instant;

static PROFILE_ENABLED: OnceLock<bool> = OnceLock::new();

/// Whether profiling is on (`GPY_PROFILE` set to a true flag value); read once and cached for the process.
#[must_use]
pub fn is_profile_enabled() -> bool {
    *PROFILE_ENABLED.get_or_init(|| PROFILE.flag())
}

/// Scope guard: on drop, appends `name` and the elapsed microseconds to `profile.log` when profiling is enabled.
pub struct Timer {
    name: &'static str,
    start: Instant,
}

impl Timer {
    /// Start timing an operation.
    #[must_use]
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            start: Instant::now(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if is_profile_enabled() {
            let elapsed_us = u64::try_from(self.start.elapsed().as_micros()).unwrap_or(u64::MAX);
            crate::debug::append_profile_line(&format!(
                "pid={} timer={} elapsed_us={elapsed_us}",
                std::process::id(),
                self.name
            ));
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
