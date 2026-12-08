//! Opt-in operation timing, enabled by setting `GPY_PROFILE` to a true flag
//! value (`1`, `true`, `yes`, `on`).

use crate::env_config::PROFILE;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
        crate::debug::append_profile_line(&format!(
            "pid={} timer={name} elapsed_us={}",
            std::process::id(),
            micros(elapsed)
        ));
    }
}

/// `duration` in whole microseconds, saturating.
fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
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

/// A span summed over the whole process rather than logged per call: `gpy
/// prompt` runs one process per prompt and writes the sums into its phase
/// line as `<name>_us` and `<name>_calls` ([`tally`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tallied {
    /// `discover_plugins`: every plugin root listed and every manifest read.
    PluginDiscovery,
    /// Finding the file a theme name names (user, plugin or builtin).
    ThemeResolve,
    /// Reading and parsing that file and its `extends` chain, and merging it.
    ThemeParse,
}

impl Tallied {
    /// Every tallied span, in the order the phase line lists them.
    pub const ALL: [Self; 3] = [Self::PluginDiscovery, Self::ThemeResolve, Self::ThemeParse];

    /// The field-name stem in the phase line.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::PluginDiscovery => "plugin_discovery",
            Self::ThemeResolve => "theme_resolve",
            Self::ThemeParse => "theme_parse",
        }
    }

    const fn slot(self) -> &'static TallySlot {
        match self {
            Self::PluginDiscovery => &PLUGIN_DISCOVERY,
            Self::ThemeResolve => &THEME_RESOLVE,
            Self::ThemeParse => &THEME_PARSE,
        }
    }
}

/// The running sums of one [`Tallied`] span.
struct TallySlot {
    elapsed_us: AtomicU64,
    calls: AtomicU64,
}

impl TallySlot {
    const fn new() -> Self {
        Self {
            elapsed_us: AtomicU64::new(0),
            calls: AtomicU64::new(0),
        }
    }
}

static PLUGIN_DISCOVERY: TallySlot = TallySlot::new();
static THEME_RESOLVE: TallySlot = TallySlot::new();
static THEME_PARSE: TallySlot = TallySlot::new();

/// One [`Tallied`] span's sums so far in this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TallyTotal {
    /// The span.
    pub span: Tallied,
    /// Time spent in it, microseconds.
    pub elapsed_us: u64,
    /// Times it ran.
    pub calls: u64,
}

/// The sums of every [`Tallied`] span so far, in [`Tallied::ALL`] order; all
/// zero when profiling is off.
#[must_use]
pub fn tally() -> [TallyTotal; 3] {
    Tallied::ALL.map(|span| TallyTotal {
        span,
        elapsed_us: span.slot().elapsed_us.load(Ordering::Relaxed),
        calls: span.slot().calls.load(Ordering::Relaxed),
    })
}

/// Scope guard: on drop, adds the elapsed time and one call to `span`'s sums
/// when profiling is on. Off, it reads no clock.
pub struct Tally {
    span: Tallied,
    /// `None` when profiling is off.
    start: Option<Instant>,
}

impl Tally {
    /// Start timing one run of `span`.
    #[must_use]
    pub fn start(span: Tallied) -> Self {
        Self {
            span,
            start: is_profile_enabled().then(Instant::now),
        }
    }
}

impl Drop for Tally {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            let slot = self.span.slot();
            slot.elapsed_us
                .fetch_add(micros(start.elapsed()), Ordering::Relaxed);
            slot.calls.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Git subprocesses between spawn and exit, for the `git_inflight` gauge.
static GIT_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

/// Scope guard around one git subprocess. With profiling on it samples the
/// `git_inflight` gauge at start (this process included), points git's
/// trace2 output at a file of its own, and on drop writes one
/// `timer=git_subprocess` line: the time from spawn to exit (`elapsed_us`),
/// git's own time from `main` to exit as trace2 reports it (`git_main_us`)
/// and the difference (`git_startup_us`) when the trace has it, and the
/// program that ran (`git_program`, last because a path may hold spaces).
/// Off, it does nothing: no environment variable, no file, no clock read.
pub struct GitSubprocess {
    /// `None` when profiling is off.
    run: Option<GitRun>,
}

struct GitRun {
    start: Instant,
    program: OsString,
    /// The trace2 file, `None` when there is no cache directory to put it in.
    trace: Option<PathBuf>,
}

impl GitSubprocess {
    /// Mark a git subprocess as started: call it with the finished `command`
    /// just before spawning it.
    #[must_use]
    pub fn begin(command: &mut Command) -> Self {
        Self::begin_if(is_profile_enabled(), command)
    }

    fn begin_if(enabled: bool, command: &mut Command) -> Self {
        Self {
            run: enabled.then(|| GitRun::begin(command)),
        }
    }
}

impl GitRun {
    fn begin(command: &mut Command) -> Self {
        let inflight = GIT_INFLIGHT
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        gauge("git_inflight", inflight);
        let trace = trace2_file();
        if let Some(path) = &trace {
            arm_trace2(command, path);
        }
        Self {
            program: command.get_program().to_owned(),
            trace,
            start: Instant::now(),
        }
    }

    /// The `timer=git_subprocess` line for a run that took `elapsed`;
    /// removes the trace file.
    fn line(&self, elapsed: Duration) -> String {
        let elapsed_us = micros(elapsed);
        let main_us = self.trace.as_deref().and_then(|trace| {
            let text = std::fs::read_to_string(trace).ok();
            let _ = std::fs::remove_file(trace);
            text.as_deref().and_then(trace2_main_us)
        });
        let split = main_us.map_or_else(String::new, |main| {
            format!(
                " git_main_us={main} git_startup_us={}",
                elapsed_us.saturating_sub(main)
            )
        });
        format!(
            "pid={} timer=git_subprocess elapsed_us={elapsed_us}{split} git_program={}",
            std::process::id(),
            resolve_program(&self.program).display()
        )
    }
}

impl Drop for GitSubprocess {
    fn drop(&mut self) {
        if let Some(run) = &self.run {
            let elapsed = run.start.elapsed();
            GIT_INFLIGHT.fetch_sub(1, Ordering::Relaxed);
            crate::debug::append_profile_line(&run.line(elapsed));
        }
    }
}

/// A fresh path for one git run's trace2 output, in the cache root (owned by
/// this user, unlike a shared temporary directory).
fn trace2_file() -> Option<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = crate::paths::cache_root()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!(
        "git-trace2-{}-{}.log",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // Git appends: a file an earlier process with this pid left would add its lines.
    let _ = std::fs::remove_file(&path);
    Some(path)
}

/// Have git write its trace2 normal-format events, without time or source
/// location, to `path`.
fn arm_trace2(command: &mut Command, path: &Path) {
    command.env("GIT_TRACE2", path).env("GIT_TRACE2_BRIEF", "1");
}

/// Git's own time from `main` to exit, in microseconds: the `elapsed:` of
/// the last `atexit` event in a brief normal-format trace. A git command
/// waits for the git commands it starts, which trace to the same file, so
/// the last `atexit` is the outermost one.
fn trace2_main_us(trace: &str) -> Option<u64> {
    let event = trace
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("atexit "))?;
    let seconds = event
        .split(' ')
        .find_map(|field| field.strip_prefix("elapsed:"))?;
    // Git prints `%.6f`: whole seconds, then exactly six digits.
    let (whole, fraction) = seconds.split_once('.')?;
    if fraction.len() != 6 {
        return None;
    }
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(fraction.parse::<u64>().ok()?)
}

/// The file `program` names: itself when it holds a directory, else the
/// first runnable match on `PATH`, else the bare name.
fn resolve_program(program: &OsStr) -> PathBuf {
    let name = Path::new(program);
    if name.components().count() > 1 || name.is_absolute() {
        return name.to_path_buf();
    }
    std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths).find_map(|dir| {
                let candidate = dir.join(name);
                if cfg!(windows) {
                    let exe = candidate.with_extension("exe");
                    if exe.is_file() {
                        return Some(exe);
                    }
                }
                is_runnable(&candidate).then_some(candidate)
            })
        })
        .unwrap_or_else(|| name.to_path_buf())
}

/// Whether `path` is a file the OS would execute.
#[cfg(unix)]
fn is_runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_runnable(path: &Path) -> bool {
    path.is_file()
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

    /// A brief trace of `git x` where alias `x` runs `git version`: the
    /// child's events nest inside the parent's.
    const NESTED_TRACE: &str = "version 2.56.1
start git x
cmd_name _run_dashed_ (_run_dashed_)
child_start[1] 'git version'
version 2.56.1
start git version
exit elapsed:0.000735 code:0
atexit elapsed:0.000743 code:0
child_exit[1] pid:46530 code:0 elapsed:0.010343
exit elapsed:0.011588 code:0
atexit elapsed:1.011594 code:0
";

    #[test]
    fn git_main_time_is_the_outermost_atexit() {
        assert_eq!(trace2_main_us(NESTED_TRACE), Some(1_011_594));
        for broken in [
            "",
            "version 2.56.1\nexit elapsed:0.001000 code:0\n",
            "atexit elapsed:0.0010 code:0\n",
            "atexit elapsed:x.001000 code:0\n",
            "atexit code:0\n",
        ] {
            assert_eq!(trace2_main_us(broken), None, "{broken:?}");
        }
    }

    #[test]
    fn git_is_untouched_when_profiling_is_off() {
        let mut command = Command::new("git");
        let subprocess = GitSubprocess::begin_if(false, &mut command);
        assert!(subprocess.run.is_none());
        assert_eq!(command.get_envs().count(), 0, "{command:?}");
    }

    /// The environment [`arm_trace2`] sets makes a real git write the trace
    /// [`trace2_main_us`] reads, and the program it ran resolves to a path.
    #[test]
    fn a_real_git_reports_its_main_time_through_the_trace() {
        let dir = tempfile::tempdir().expect("tempdir");
        let trace = dir.path().join("trace.log");
        let mut command = Command::new("git");
        command.arg("--version");
        arm_trace2(&mut command, &trace);
        let output = command.output().expect("run git");
        assert!(output.status.success(), "{output:?}");

        let text = std::fs::read_to_string(&trace).expect("git wrote the trace");
        assert!(trace2_main_us(&text).is_some(), "{text}");
        assert!(
            resolve_program(OsStr::new("git")).is_absolute(),
            "git on PATH resolves to its file"
        );
    }
}
