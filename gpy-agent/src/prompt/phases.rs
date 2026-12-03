//! Opt-in per-prompt phase timing for `gpy prompt` (`GPY_PROFILE`).
//!
//! One `key=value` line per prompt goes to `profile.log` in the cache root.
//! Phases are summed by name; nested phases (`git_cache`, `ipc_wait`,
//! `oneshot`, `refresh`, `lang_*`) are part of `compose`. `startup_us` is the
//! time from the shell wrapper's `--hook-start-us` stamp to this process
//! entering `render` (fork, exec, dynamic loading, argument parsing);
//! `total_us` runs from there to the end of `render`. Disabled, every call is
//! a branch on `None`: no clock read, no allocation.

use crate::profiling::is_profile_enabled;
use std::cell::RefCell;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Phase timings of one `gpy prompt` run, or nothing when profiling is off.
pub(super) struct Phases {
    run: Option<Run>,
}

struct Run {
    origin: Instant,
    started_us: u64,
    startup_us: Option<u64>,
    spans: RefCell<Vec<(&'static str, Duration)>>,
    tags: RefCell<Vec<(&'static str, &'static str)>>,
}

/// A running phase; see [`Phases::start`].
#[derive(Clone, Copy)]
pub(super) struct Lap(Option<Instant>);

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

impl Run {
    fn new(hook_start_us: Option<u64>) -> Self {
        let started_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, micros);
        Self {
            origin: Instant::now(),
            started_us,
            startup_us: hook_start_us.map(|hook| started_us.saturating_sub(hook)),
            spans: RefCell::new(Vec::new()),
            tags: RefCell::new(Vec::new()),
        }
    }

    fn line(&self, shell: &str, pid: u32) -> String {
        let mut parts = vec![
            format!("ts_us={}", self.started_us),
            format!("shell={shell}"),
            format!("pid={pid}"),
            format!("total_us={}", micros(self.origin.elapsed())),
        ];
        if let Some(startup) = self.startup_us {
            parts.push(format!("startup_us={startup}"));
        }
        let mut summed: Vec<(&str, Duration)> = Vec::new();
        for &(name, elapsed) in self.spans.borrow().iter() {
            match summed.iter_mut().find(|entry| entry.0 == name) {
                Some(entry) => entry.1 = entry.1.saturating_add(elapsed),
                None => summed.push((name, elapsed)),
            }
        }
        parts.extend(
            summed
                .iter()
                .map(|(name, elapsed)| format!("{name}_us={}", micros(*elapsed))),
        );
        parts.extend(
            self.tags
                .borrow()
                .iter()
                .map(|(key, value)| format!("{key}={value}")),
        );
        parts.join(" ")
    }
}

impl Phases {
    /// Timing off: every method is a no-op.
    pub(super) const fn off() -> Self {
        Self { run: None }
    }

    /// Start timing this prompt when `GPY_PROFILE` is on; `hook_start_us` is
    /// the shell's epoch-microsecond stamp from just before it ran `gpy`.
    pub(super) fn begin(hook_start_us: Option<u64>) -> Self {
        if is_profile_enabled() {
            Self {
                run: Some(Run::new(hook_start_us)),
            }
        } else {
            Self::off()
        }
    }

    /// Start a phase; hand the lap to [`Phases::stop`].
    pub(super) fn start(&self) -> Lap {
        Lap(self.run.as_ref().map(|_| Instant::now()))
    }

    /// End the phase `lap` started and add its time to `name`.
    pub(super) fn stop(&self, name: &'static str, lap: Lap) {
        if let (Some(run), Some(began)) = (&self.run, lap.0) {
            run.spans.borrow_mut().push((name, began.elapsed()));
        }
    }

    /// Run `work`, timing it as `name`.
    pub(super) fn time<T>(&self, name: &'static str, work: impl FnOnce() -> T) -> T {
        let lap = self.start();
        let out = work();
        self.stop(name, lap);
        out
    }

    /// Record an outcome (`git=hit`) beside the timings.
    pub(super) fn tag(&self, key: &'static str, value: &'static str) {
        if let Some(run) = &self.run {
            run.tags.borrow_mut().push((key, value));
        }
    }

    /// Write this prompt's line to the profile log.
    pub(super) fn finish(&self, shell: &str, pid: u32) {
        if let Some(run) = &self.run {
            crate::debug::append_profile_line(&run.line(shell, pid));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
        line.split(' ')
            .find_map(|part| part.strip_prefix(key)?.strip_prefix('='))
    }

    #[test]
    fn repeated_phases_sum_and_tags_follow() {
        let run = Run::new(None);
        run.spans
            .borrow_mut()
            .extend([("ipc_wait", Duration::from_micros(700))]);
        run.spans.borrow_mut().extend([
            ("render", Duration::from_micros(10)),
            ("ipc_wait", Duration::from_micros(300)),
        ]);
        run.tags.borrow_mut().push(("git", "stale"));

        let line = run.line("zsh", 42);

        assert_eq!(field(&line, "ipc_wait_us"), Some("1000"));
        assert_eq!(field(&line, "render_us"), Some("10"));
        assert_eq!(field(&line, "git"), Some("stale"));
        assert_eq!(field(&line, "shell"), Some("zsh"));
        assert_eq!(field(&line, "pid"), Some("42"));
        assert_eq!(field(&line, "startup_us"), None);
    }

    #[test]
    fn startup_is_now_minus_the_hook_stamp_and_never_negative() {
        let past = Run::new(Some(1));
        assert!(past.startup_us.is_some_and(|us| us > 1_000_000));
        let future = Run::new(Some(u64::MAX));
        assert_eq!(future.startup_us, Some(0));
    }

    #[test]
    fn off_records_nothing() {
        let phases = Phases::off();
        let lap = phases.start();
        phases.stop("x", lap);
        phases.tag("git", "hit");
        assert!(phases.run.is_none());
        assert_eq!(phases.time("y", || 7_u8), 7_u8);
    }
}
