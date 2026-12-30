//! Language version detection via tool subprocesses, with caching.

use crate::cache::bounded::VERSION_CACHE_CAPACITY;
use crate::cache::ttl_map::TtlMap;
use crate::language::ancestors::{MAX_ANCESTOR_DEPTH, bounded_ancestors, home_dir};
use crate::language::probe_env::ProbeEnv;
use crate::language::probe_memo::ProbeMemo;
use crate::process::{BoundedChild, spawn_bounded};
use crate::{Error, Result};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(unix)]
pub(crate) use crate::language::probe_memo::FAILURE_TTL;

/// Trait for detecting language versions
pub trait VersionSource: Send + Sync {
    /// Language name this detector handles
    fn language_name(&self) -> &'static str;

    /// Command to execute for version detection
    fn version_command(&self) -> &[&str];

    /// Parse version from command output (return X.Y.Z format)
    fn parse_version(&self, output: &str) -> Option<String>;

    /// Whether the command prints its version to stderr rather than stdout;
    /// the other stream is parsed when this one yields none.
    fn uses_stderr(&self) -> bool {
        false
    }

    /// Programs tried in order when the previous one was not found
    /// (`NotFound` only); each reuses the same arguments.
    fn fallback_programs(&self) -> &[&str] {
        &[]
    }
}

/// Execute version command and parse output, bypassing the cache.
/// Bypasses the cache; public for `benches/agent_startup_bench.rs`.
///
/// # Errors
/// If the version command cannot be executed successfully.
pub fn execute_version_command<P: VersionSource + ?Sized>(
    detector: &P,
    pins: Option<&VersionPins>,
) -> Result<Option<String>> {
    execute_version_command_until(detector, pins, None)
}

/// [`execute_version_command`] with every command it runs ended at
/// `deadline`; none starts after it.
///
/// # Errors
/// If the version command cannot be executed successfully, or in time.
fn execute_version_command_until<P: VersionSource + ?Sized>(
    detector: &P,
    pins: Option<&VersionPins>,
    deadline: Option<Instant>,
) -> Result<Option<String>> {
    let cwd = pins.map(|project| project.cwd.as_path());
    let command_args = detector.version_command();
    let Some((program, args)) = command_args.split_first() else {
        return Ok(None);
    };

    // rustup runs a toolchain directory the repository names; do not probe it.
    if detector.language_name() == "rust"
        && cwd.is_some_and(crate::language::rustup_guard::toolchain_file_names_a_path)
    {
        return Ok(None);
    }

    // mise is asked only for the environment it would run the tool in, and
    // refuses when the user has not trusted a config that needs it. A mise
    // that times out or cannot be spawned falls through to the direct command,
    // and is not recorded as a negative: only a completed, failed one is.
    if let Some(project) = pins.filter(|project| project.anywhere)
        && !mise_known_negative(program, project)
    {
        match ask_mise(project, deadline) {
            Ok(MiseAnswer::Env(env)) => match run_probe(&env, program, args, cwd, deadline) {
                Ok(Some(output)) if output.status.success() => {
                    return Ok(parse_version_output(detector, &output));
                }
                Ok(Some(_failed)) => record_mise_negative(program, project),
                Ok(None) | Err(_) => {}
            },
            Ok(MiseAnswer::Refused) => record_mise_negative(program, project),
            Ok(MiseAnswer::Missing) | Err(_) => {}
        }
    }

    let inherited = ProbeEnv::inherited();
    for candidate in std::iter::once(*program).chain(detector.fallback_programs().iter().copied()) {
        let Some(output) = run_probe(&inherited, candidate, args, cwd, deadline)? else {
            continue;
        };
        if !output.status.success() {
            return Ok(None);
        }
        return Ok(parse_version_output(detector, &output));
    }

    Err(Error::language(format!(
        "Failed to execute {program}: not found"
    )))
}

/// Run `program` as `env` finds it, in `cwd`; `None` when it is not there.
///
/// # Errors
/// If it cannot be started, or does not finish in time.
fn run_probe(
    env: &ProbeEnv,
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    deadline: Option<Instant>,
) -> Result<Option<Output>> {
    check_deadline(program, deadline)?;
    let Some(mut command) = env.command(program) else {
        return Ok(None);
    };
    command.args(args);
    if let Some(path) = cwd {
        command.current_dir(path);
    }
    suppress_toolchain_auto_install(&mut command);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = match spawn_bounded(&mut command) {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::language(format!("Failed to execute {program}: {e}")));
        }
    };
    wait_with_timeout(child, program, deadline).map(Some)
}

/// What mise says about a project.
enum MiseAnswer {
    /// The environment to probe in.
    Env(ProbeEnv),
    /// It gave none, as for a config the user has not trusted.
    Refused,
    /// mise is not installed.
    Missing,
}

/// Ask mise for the environment of the tools `project` selects. This runs
/// nothing the project names, and changes no trust.
///
/// # Errors
/// If mise is installed but cannot be run, or `deadline` passed.
fn ask_mise(project: &VersionPins, deadline: Option<Instant>) -> Result<MiseAnswer> {
    let inherited = ProbeEnv::inherited();
    let Some(output) = run_probe(
        &inherited,
        "mise",
        &["env", "--json"],
        Some(&project.cwd),
        deadline,
    )?
    else {
        return Ok(MiseAnswer::Missing);
    };
    let env = output
        .status
        .success()
        .then(|| ProbeEnv::from_mise(&output.stdout, project.root.as_deref()))
        .flatten();
    Ok(env.map_or(MiseAnswer::Refused, MiseAnswer::Env))
}

/// Stop a version probe from installing a toolchain the repo asks for.
///
/// Probes run in the repository directory, so a `rust-toolchain.toml`, a
/// `go.mod` `toolchain` line or a `.tool-versions` entry for something
/// uninstalled would otherwise make rustup, the go command or mise download
/// it from a background daemon, again every time the failed-probe window
/// ends. The probe then fails and shows no version instead.
///
/// Go has no switch for this: `GOTOOLCHAIN=local` would report the base
/// toolchain rather than the one the module selects. It is left as the user
/// set it, and `GOPROXY=off` makes a download fail while a toolchain already
/// on the machine still runs. `GONOPROXY=none` is needed as well: a user's
/// `GONOPROXY` or `GOPRIVATE` that matches `golang.org` would send the
/// request past the proxy setting, straight to the network.
fn suppress_toolchain_auto_install(command: &mut Command) {
    command
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("GOPROXY", "off")
        .env("GONOPROXY", "none")
        .env("MISE_AUTO_INSTALL", "0")
        .env("MISE_EXEC_AUTO_INSTALL", "0")
        .env("MISE_NOT_FOUND_AUTO_INSTALL", "0");
}

/// Version of a forwarded venv's Python binary when its `pyvenv.cfg` has none,
/// from a probe that ends at `deadline`.
pub(crate) fn detect_python_binary_version(
    python: &Path,
    deadline: Option<Instant>,
) -> Option<String> {
    check_deadline("venv python", deadline).ok()?;
    let mut command = Command::new(python);
    command.arg("--version");
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = spawn_bounded(&mut command).ok()?;
    let output = wait_with_timeout(child, "venv python", deadline).ok()?;
    if !output.status.success() {
        return None;
    }
    parse_version_output(&PythonDetector, &output)
}

/// Hard timeout for version subprocesses, so a hung shim (network mise, stale
/// NFS) can't wedge a `spawn_blocking` worker.
const VERSION_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// What a probe that ran into a caller's deadline gets between `SIGTERM` and
/// `SIGKILL`, and then to be collected. Short, as they come on top of the
/// time the caller allowed; a version query has nothing to save.
const DEADLINE_KILL_GRACE: Duration = Duration::from_millis(50);

/// Refuse to start `label` once `deadline` has passed.
///
/// # Errors
/// If it has.
fn check_deadline(label: &str, deadline: Option<Instant>) -> Result<()> {
    if deadline.is_some_and(|at| Instant::now() >= at) {
        return Err(Error::language(format!(
            "no time left to run {label} for its version"
        )));
    }
    Ok(())
}

/// Wait for a version command for [`VERSION_COMMAND_TIMEOUT`], or until an
/// earlier `deadline`, labelling errors with `label`. The caller that sets a
/// deadline is about to exit, so a child killed at it is also collected.
///
/// # Errors
/// If the child's I/O fails or the time runs out.
fn wait_with_timeout(
    child: BoundedChild,
    label: &str,
    deadline: Option<Instant>,
) -> Result<Output> {
    let waited = match deadline {
        None => crate::process::wait_with_timeout(child, VERSION_COMMAND_TIMEOUT),
        Some(at) => crate::process::wait_with_timeout_and_reap(
            child,
            at.saturating_duration_since(Instant::now())
                .min(VERSION_COMMAND_TIMEOUT),
            DEADLINE_KILL_GRACE,
            DEADLINE_KILL_GRACE,
        ),
    };
    waited.map_err(|e| match e {
        crate::process::WaitError::Io(io_err) => {
            Error::language(format!("{label} I/O error: {io_err}"))
        }
        crate::process::WaitError::TimedOut(t) => {
            Error::language(format!("{label} version command timed out after {t:?}"))
        }
        crate::process::WaitError::WorkerDisconnected => Error::language(format!(
            "{label} version command worker exited without a result"
        )),
    })
}

/// Files, relative to a directory, by which mise pins tool versions there:
/// `.tool-versions` and every fixed name in mise's "Config file locations",
/// each with its local override. `conf.d` fragments and `mise.<env>.toml`
/// environment files are not looked for.
pub(crate) const TOOL_VERSION_CONFIG_FILES: &[&str] = &[
    ".tool-versions",
    "mise.toml",
    "mise.local.toml",
    ".mise.toml",
    ".mise.local.toml",
    "mise/config.toml",
    "mise/config.local.toml",
    ".mise/config.toml",
    ".mise/config.local.toml",
    ".config/mise.toml",
    ".config/mise.local.toml",
    ".config/mise/mise.toml",
    ".config/mise/mise.local.toml",
    ".config/mise/config.toml",
    ".config/mise/config.local.toml",
];

/// Whether `path` ends with one of the [`TOOL_VERSION_CONFIG_FILES`], so a
/// change to it can change the versions mise pins.
pub(crate) fn is_tool_version_config_path(path: &Path) -> bool {
    TOOL_VERSION_CONFIG_FILES.iter().any(|relative| {
        let mut components = path.components().rev();
        relative.rsplit('/').all(|name| {
            components
                .next()
                .is_some_and(|component| component.as_os_str() == name)
        })
    })
}

/// Other files by which a project or one of its parent directories selects a
/// tool's version, read by the tool itself or its shim.
pub(crate) const VERSION_PIN_FILES: &[&str] = &[
    ".python-version",
    ".node-version",
    ".nvmrc",
    ".ruby-version",
    "rust-toolchain",
    "rust-toolchain.toml",
    "go.mod",
    "go.work",
];

/// The version files governing a project directory, as one walk found them.
///
/// The walk covers the directory and its ancestors up to `$HOME` (its global
/// config included) or [`MAX_ANCESTOR_DEPTH`] levels, with one `stat` per
/// [`TOOL_VERSION_CONFIG_FILES`] and [`VERSION_PIN_FILES`] name and level.
/// Read it once per render and share it among that render's languages.
#[derive(Debug, Clone)]
pub struct VersionPins {
    /// The directory probes run in.
    cwd: PathBuf,
    /// `cwd` with symlinks resolved.
    dir: PathBuf,
    /// A mise config governs the directory.
    anywhere: bool,
    /// One does from below `$HOME`, not only the global one in it.
    below_home: bool,
    /// The outermost directory holding a version file, `$HOME` aside: what
    /// lies inside is repository content, which a probe never runs.
    root: Option<PathBuf>,
    /// Hash of the path, modification time and length of every version file.
    stamp: u64,
}

impl VersionPins {
    /// Look up the version files governing `cwd`.
    #[must_use]
    pub fn read(cwd: &Path) -> Self {
        let dir = canonical_dir_key(cwd);
        let home = home_dir();
        let mut hasher = DefaultHasher::new();
        let mut hash_file = |path: PathBuf| {
            let Ok(metadata) = std::fs::metadata(&path) else {
                return false;
            };
            (path, metadata.modified().ok(), metadata.len()).hash(&mut hasher);
            true
        };
        let mut anywhere = false;
        let mut below_home = false;
        let mut root = None;
        for ancestor in bounded_ancestors(&dir, home.as_deref(), MAX_ANCESTOR_DEPTH) {
            let mut pinned = false;
            for relative in TOOL_VERSION_CONFIG_FILES {
                if hash_file(ancestor.join(relative)) {
                    anywhere = true;
                    pinned = true;
                    below_home |= home.as_deref() != Some(ancestor);
                }
            }
            for name in VERSION_PIN_FILES {
                pinned |= hash_file(ancestor.join(name));
            }
            if pinned && home.as_deref() != Some(ancestor) {
                root = Some(ancestor.to_path_buf());
            }
        }
        Self {
            cwd: cwd.to_path_buf(),
            stamp: hasher.finish(),
            dir,
            anywhere,
            below_home,
            root,
        }
    }

    /// Changes when a version file is added, removed or edited.
    pub(crate) const fn stamp(&self) -> u64 {
        self.stamp
    }
}

/// Read the project's `.ruby-version` pin when no mise/tool-versions config
/// governs it. mise often ignores idiomatic version files for ruby, so
/// mise would report the global Ruby.
pub(crate) fn resolve_ruby_version_file(pins: &VersionPins) -> Option<String> {
    // A global `~/.tool-versions` does not pin this project's ruby, and is
    // exactly the case the idiomatic-file workaround exists for.
    if pins.below_home {
        return None;
    }

    let home = home_dir();
    let path = bounded_ancestors(&pins.dir, home.as_deref(), MAX_ANCESTOR_DEPTH)
        .map(|ancestor| ancestor.join(".ruby-version"))
        .find(|candidate| candidate.is_file())?;
    let contents = crate::fs_util::read_small_file(&path, RUBY_VERSION_READ_CAP).ok()?;
    parse_ruby_version(&contents)
}

/// Cap on `.ruby-version` reads, bounding a pathologically huge file.
const RUBY_VERSION_READ_CAP: usize = 4_096;

/// Parse `.ruby-version`: first non-blank, non-`#` line, minus a `ruby-`
/// prefix and RVM `@gemset` (`ruby-3.2.2@app` → `3.2.2`).
#[must_use]
fn parse_ruby_version(contents: &str) -> Option<String> {
    let first = contents
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))?;
    let unprefixed = first.strip_prefix("ruby-").unwrap_or(first);
    let (version, _gemset) = unprefixed.split_once('@').unwrap_or((unprefixed, ""));
    (!version.trim().is_empty()).then(|| version.trim().to_owned())
}

/// The version in the detector's stream, else in the other one: a tool may
/// move it between releases (Python < 3.4 prints `--version` to stderr).
fn parse_version_output<P: VersionSource + ?Sized>(
    detector: &P,
    output: &Output,
) -> Option<String> {
    let (preferred, other) = if detector.uses_stderr() {
        (&output.stderr, &output.stdout)
    } else {
        (&output.stdout, &output.stderr)
    };

    detector
        .parse_version(&String::from_utf8_lossy(preferred))
        .or_else(|| detector.parse_version(&String::from_utf8_lossy(other)))
}

/// Whether a version lookup may run a probe command on a cache miss.
/// See [`crate::language::display::Versions`] for the display-level form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbePolicy {
    /// Run the version command on a miss; it is bounded by its own timeout.
    Spawn,
    /// [`Self::Spawn`], ended at this time if that comes first.
    SpawnUntil(Instant),
    /// Answer from the caches only; a miss is [`ColdVersion`].
    CachedOnly,
}

impl ProbePolicy {
    /// When a probe under this policy must have ended.
    pub(crate) const fn deadline(self) -> Option<Instant> {
        match self {
            Self::SpawnUntil(at) => Some(at),
            Self::Spawn | Self::CachedOnly => None,
        }
    }
}

/// A version that is not cached, under a [`ProbePolicy`] that forbids probing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColdVersion;

/// Cached version detection in a project directory, given as its version
/// files, under `policy`; `Ok(None)` is no version (or a recent failure).
///
/// The directory and the version files' stamp are part of the cache key:
/// version managers resolve per project, and an edited pin must be probed
/// again without any event. `pins` was read before the probe, so one edited
/// while it runs leaves the result under the old stamp. Failures are cached
/// for [`FAILURE_TTL`](crate::language::probe_memo::FAILURE_TTL) so a broken
/// tool costs one probe round per window.
///
/// # Errors
/// [`ColdVersion`] when nothing is cached and `policy` forbids the probe.
pub fn lookup_version_at<P: VersionSource + ?Sized>(
    detector: &P,
    pins: Option<&VersionPins>,
    policy: ProbePolicy,
) -> std::result::Result<Option<String>, ColdVersion> {
    VERSION_MEMO.lookup_or_probe(
        &VersionKey::new(detector.language_name(), pins),
        policy,
        || {
            execute_version_command_until(detector, pins, policy.deadline())
                .ok()
                .flatten()
        },
    )
}

/// The `n`th whitespace-separated word of `output`.
fn nth_word(output: &str, n: usize) -> Option<String> {
    output.split_whitespace().nth(n).map(ToOwned::to_owned)
}

/// Node.js version detector
pub struct NodeDetector;
impl VersionSource for NodeDetector {
    fn language_name(&self) -> &'static str {
        "node"
    }
    fn version_command(&self) -> &[&str] {
        &["node", "--version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        Some(output.trim().trim_start_matches('v').to_owned())
    }
}

/// Python version detector
pub struct PythonDetector;
impl VersionSource for PythonDetector {
    fn language_name(&self) -> &'static str {
        "python"
    }
    fn version_command(&self) -> &[&str] {
        &["python", "--version"]
    }
    /// `python` first so shims and `.python-version` win; `python3` for hosts
    /// without an unversioned `python`.
    fn fallback_programs(&self) -> &[&str] {
        &["python3"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        nth_word(output, 1)
    }
}

/// Rust version detector
pub struct RustDetector;
impl VersionSource for RustDetector {
    fn language_name(&self) -> &'static str {
        "rust"
    }
    fn version_command(&self) -> &[&str] {
        &["rustc", "--version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        nth_word(output, 1)
    }
}

/// Go version detector
pub struct GoDetector;
impl VersionSource for GoDetector {
    fn language_name(&self) -> &'static str {
        "go"
    }
    fn version_command(&self) -> &[&str] {
        &["go", "version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        nth_word(output, 2)?
            .strip_prefix("go")
            .map(ToOwned::to_owned)
    }
}

/// Swift version detector
pub struct SwiftDetector;
impl VersionSource for SwiftDetector {
    fn language_name(&self) -> &'static str {
        "swift"
    }
    fn version_command(&self) -> &[&str] {
        &["swift", "--version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        output
            .find("Swift version ")
            .and_then(|pos| output.get(pos..))
            .and_then(|tail| tail.strip_prefix("Swift version "))
            .and_then(|section| section.split_whitespace().next())
            .map(std::borrow::ToOwned::to_owned)
    }
}

/// Elixir version detector
pub struct ElixirDetector;
impl VersionSource for ElixirDetector {
    fn language_name(&self) -> &'static str {
        "elixir"
    }
    fn version_command(&self) -> &[&str] {
        &["elixir", "--version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        output
            .find("Elixir ")
            .and_then(|pos| output.get(pos..))
            .and_then(|tail| tail.strip_prefix("Elixir "))
            .and_then(|section| section.split_whitespace().next())
            .map(std::borrow::ToOwned::to_owned)
    }
}

/// Erlang version detector
pub struct ErlangDetector;
impl VersionSource for ErlangDetector {
    fn language_name(&self) -> &'static str {
        "erlang"
    }
    fn version_command(&self) -> &[&str] {
        &[
            "erl",
            "-eval",
            "io:format(\"~s~n\", [erlang:system_info(otp_release)]), halt().",
            "-noshell",
        ]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        Some(output.trim().to_owned())
    }
}

/// Ruby version detector
pub struct RubyDetector;
impl VersionSource for RubyDetector {
    fn language_name(&self) -> &'static str {
        "ruby"
    }
    fn version_command(&self) -> &[&str] {
        &["ruby", "--version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        nth_word(output, 1)
    }
}

/// Java version detector
pub struct JavaDetector;
impl VersionSource for JavaDetector {
    fn language_name(&self) -> &'static str {
        "java"
    }
    fn version_command(&self) -> &[&str] {
        &["java", "-version"]
    }
    fn uses_stderr(&self) -> bool {
        true
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        let start_index = output.find('"')?;
        let remainder = start_index
            .checked_add(1)
            .and_then(|idx| output.get(idx..))?;
        remainder
            .find('"')
            .and_then(|end_index| remainder.get(..end_index))
            .map(std::borrow::ToOwned::to_owned)
    }
}

/// Fish shell version detector
pub struct FishDetector;
impl VersionSource for FishDetector {
    fn language_name(&self) -> &'static str {
        "fish"
    }
    fn version_command(&self) -> &[&str] {
        &["fish", "--version"]
    }
    fn parse_version(&self, output: &str) -> Option<String> {
        nth_word(output, 2)
    }
}

/// Registered version detectors, built once.
static VERSION_DETECTORS: OnceLock<Vec<Box<dyn VersionSource + Sync + Send>>> = OnceLock::new();

/// Probe results and recent failures.
static VERSION_MEMO: ProbeMemo<VersionKey> = ProbeMemo::new(VERSION_CACHE_CAPACITY);

/// What a memoized version depends on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VersionKey {
    language: &'static str,
    /// Canonical project directory; `None` for a probe outside any.
    dir: Option<PathBuf>,
    /// [`VersionPins::stamp`], 0 without a directory.
    pins: u64,
}

impl VersionKey {
    fn new(language: &'static str, pins: Option<&VersionPins>) -> Self {
        Self {
            language,
            dir: pins.map(|project| project.dir.clone()),
            pins: pins.map_or(0, VersionPins::stamp),
        }
    }
}

/// `path` with symlinks resolved, as the version caches key directories.
fn canonical_dir_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Maximum entries tracked by the negative mise cache.
const MISE_NEGATIVE_CACHE_CAPACITY: usize = 1024;

/// `(directory, program, version-file stamp)` for which mise refused, or the
/// probe in its environment failed, for the failure window: what fixes it (`mise trust`,
/// `mise install`) changes no version file, so only time lets mise be
/// tried again.
static MISE_NEGATIVE_CACHE: TtlMap<(PathBuf, String, u64), ()> = TtlMap::with_ttl(
    MISE_NEGATIVE_CACHE_CAPACITY,
    crate::language::probe_memo::FAILURE_TTL,
);

/// The [`MISE_NEGATIVE_CACHE`] key of `program` in `project`.
fn mise_negative_key(program: &str, project: &VersionPins) -> (PathBuf, String, u64) {
    (project.dir.clone(), program.to_owned(), project.stamp)
}

/// Whether mise recently failed for `program` in `project`.
fn mise_known_negative(program: &str, project: &VersionPins) -> bool {
    MISE_NEGATIVE_CACHE
        .get(&mise_negative_key(program, project))
        .is_some()
}

/// Record that mise definitively failed for `program` in `project`.
fn record_mise_negative(program: &str, project: &VersionPins) {
    MISE_NEGATIVE_CACHE.insert(mise_negative_key(program, project), ());
}

/// Clear cached versions (successes and failures) for a project directory,
/// whatever its version files were.
pub(crate) fn invalidate_version_cache_at(cwd: &Path) {
    let canonical = canonical_dir_key(cwd);
    VERSION_MEMO.retain(|key| key.dir.as_ref() != Some(&canonical));
    MISE_NEGATIVE_CACHE.retain(|(cached_dir, _program, _stamp)| cached_dir != &canonical);
}

/// Set the language cache TTL in hours from `language.cache_ttl_hours`
/// (version and venv-stash caches).
pub(crate) fn set_version_cache_ttl(hours: u64) {
    crate::cache::ttl_map::set_shared_cache_ttl(hours);
}

/// Whether a version detector exists for `language` (case-insensitive).
#[must_use]
pub fn has_version_detector(language: &str) -> bool {
    get_version_detectors()
        .iter()
        .any(|probe| probe.language_name().eq_ignore_ascii_case(language))
}

/// Get all registered version detectors.
pub fn get_version_detectors() -> &'static Vec<Box<dyn VersionSource + Sync + Send>> {
    VERSION_DETECTORS.get_or_init(|| {
        vec![
            Box::new(NodeDetector),
            Box::new(PythonDetector),
            Box::new(RustDetector),
            Box::new(GoDetector),
            Box::new(SwiftDetector),
            Box::new(ElixirDetector),
            Box::new(ErlangDetector),
            Box::new(RubyDetector),
            Box::new(JavaDetector),
            Box::new(FishDetector),
        ]
    })
}

#[cfg(test)]
mod tests {

    use super::*;
    #[cfg(unix)]
    use crate::language::probe_memo::FAILURE_TTL;
    use std::time::SystemTime;

    /// Cached lookup that spawns on a miss, without the cold-version error.
    fn detect_version_at<P: VersionSource + ?Sized>(
        detector: &P,
        cwd: Option<&Path>,
    ) -> Option<String> {
        let pins = cwd.map(VersionPins::read);
        lookup_version_at(detector, pins.as_ref(), ProbePolicy::Spawn)
            .ok()
            .flatten()
    }

    /// The memo key of `language` in `dir` as its version files are now.
    fn key_at(language: &'static str, dir: &Path) -> VersionKey {
        VersionKey::new(language, Some(&VersionPins::read(dir)))
    }

    fn has_tool_version_config(dir: &Path) -> bool {
        VersionPins::read(dir).anywhere
    }

    /// A failed mise holds it off for the failure window only.
    /// `mise trust` and `mise install` change no version file, so nothing
    /// else would let mise be tried again before the version cache expires.
    #[test]
    fn a_mise_failure_is_forgotten_after_the_failure_window() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = VersionPins::read(dir.path());
        record_mise_negative("node", &project);
        assert!(
            mise_known_negative("node", &project),
            "a failure just recorded holds mise off"
        );

        MISE_NEGATIVE_CACHE.insert_at(
            mise_negative_key("node", &project),
            (),
            SystemTime::now() - crate::language::probe_memo::FAILURE_TTL - Duration::from_secs(1),
        );
        assert!(!mise_known_negative("node", &project));
    }

    fn ruby_version_file(dir: &Path) -> Option<String> {
        resolve_ruby_version_file(&VersionPins::read(dir))
    }

    #[test]
    fn parse_ruby_version_table() {
        let cases: &[(&str, Option<&str>)] = &[
            ("3.2.4", Some("3.2.4")),
            ("3.2.4\n", Some("3.2.4")),
            ("  3.2.4  \n", Some("3.2.4")),
            ("# comment\n3.2.4\n", Some("3.2.4")),
            ("\n\n3.2.4\n", Some("3.2.4")),
            ("# only comments\n#more\n", None),
            ("\n\n\n", None),
            ("", None),
            ("ruby-3.2.2\n", Some("3.2.2")),
            ("ruby-3.2.2@app\n", Some("3.2.2")),
            ("3.3.0@app", Some("3.3.0")),
            ("jruby-9.4.5.0", Some("jruby-9.4.5.0")),
            ("ruby-", None),
            ("@app", None),
        ];
        for (input, expected) in cases {
            assert_eq!(
                parse_ruby_version(input).as_deref(),
                *expected,
                "input: {input:?}"
            );
        }
    }

    struct CwdVersionFileDetector;
    impl VersionSource for CwdVersionFileDetector {
        fn language_name(&self) -> &'static str {
            "python-test"
        }

        fn version_command(&self) -> &[&str] {
            #[cfg(unix)]
            {
                &["/bin/sh", "-c", "cat .python-version"]
            }
            #[cfg(not(unix))]
            {
                &["cmd", "/c", "type .python-version"]
            }
        }

        fn parse_version(&self, output: &str) -> Option<String> {
            Some(output.trim().to_owned())
        }
    }

    #[test]
    #[serial_test::serial(global_ttl)]
    fn version_memo_entry_expires_after_the_default_ttl() {
        let key = VersionKey::new("test-lang", None);
        VERSION_MEMO.found().clear();
        VERSION_MEMO.found().insert(key.clone(), "1.0.0".to_owned());

        assert_eq!(VERSION_MEMO.found().get(&key).as_deref(), Some("1.0.0"));

        VERSION_MEMO.found().insert_at(
            key.clone(),
            "1.0.0".to_owned(),
            SystemTime::now() - Duration::from_secs(24 * 3600 + 5),
        );

        assert_eq!(
            VERSION_MEMO.found().get(&key),
            None,
            "expected cache miss after expiration"
        );
    }

    #[test]
    #[serial_test::serial(global_ttl)]
    fn path_scoped_version_detection_respects_project_files() {
        let first = tempfile::tempdir().expect("create first temp dir");
        let second = tempfile::tempdir().expect("create second temp dir");
        std::fs::write(first.path().join(".python-version"), "3.9.24\n")
            .expect("write first version");
        std::fs::write(second.path().join(".python-version"), "3.14.4\n")
            .expect("write second version");

        VERSION_MEMO.found().clear();

        let detector = CwdVersionFileDetector;
        let first_version = detect_version_at(&detector, Some(first.path()));
        let second_version = detect_version_at(&detector, Some(second.path()));

        assert_eq!(first_version.as_deref(), Some("3.9.24"));
        assert_eq!(second_version.as_deref(), Some("3.14.4"));
    }

    /// Write `version` to the pin file `path`, last modified `edit` seconds
    /// from now, so a coarse file clock cannot hide one edit from the next.
    fn write_pin(path: &Path, version: &str, edit: u64) {
        std::fs::write(path, format!("{version}\n")).expect("write pin");
        let modified = SystemTime::now()
            .checked_add(Duration::from_secs(edit))
            .expect("a few seconds from now is representable");
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(modified))
            .expect("set the pin's modification time");
    }

    #[test]
    #[serial_test::serial(global_ttl)]
    fn an_edited_pin_is_probed_again_without_an_invalidation() {
        let project = tempfile::tempdir().expect("create temp dir");
        let pin = project.path().join(".python-version");

        write_pin(&pin, "3.11.1", 0);
        let before = detect_version_at(&CwdVersionFileDetector, Some(project.path()));
        write_pin(&pin, "3.12.2", 5);
        let after = detect_version_at(&CwdVersionFileDetector, Some(project.path()));

        assert_eq!(before.as_deref(), Some("3.11.1"));
        assert_eq!(after.as_deref(), Some("3.12.2"));
    }

    #[test]
    #[cfg(unix)]
    #[serial_test::serial(global_ttl)]
    fn a_pin_edited_above_the_project_is_probed_again() {
        let parent = tempfile::tempdir().expect("create temp dir");
        let project = parent.path().join("project");
        std::fs::create_dir_all(&project).expect("create project");
        let pin = parent.path().join(".python-version");
        let stub = StubDetector {
            name: "parent-pin-test",
            command: vec!["sh", "-c", "echo v $(cat ../.python-version)"],
            fallbacks: vec![],
        };

        write_pin(&pin, "3.11.1", 0);
        let before = detect_version_at(&stub, Some(&project));
        write_pin(&pin, "3.12.2", 5);
        let after = detect_version_at(&stub, Some(&project));

        assert_eq!(before.as_deref(), Some("3.11.1"));
        assert_eq!(after.as_deref(), Some("3.12.2"));
    }

    #[test]
    #[cfg(unix)]
    #[serial_test::serial(global_ttl)]
    fn only_a_changed_version_file_costs_another_probe() {
        let project = tempfile::tempdir().expect("create temp dir");
        let dir = project.path();
        let count = dir.join("count");
        let pin = dir.join(".python-version");
        let stub = StubDetector {
            name: "pin-count-test",
            command: vec!["sh", "-c", "echo spawn >> count; echo v 1.2.3"],
            fallbacks: vec![],
        };
        let spawns_after_lookup = || {
            detect_version_at(&stub, Some(dir));
            spawn_count(&count)
        };

        write_pin(&pin, "3.11.1", 0);
        assert_eq!(spawns_after_lookup(), 1);
        assert_eq!(spawns_after_lookup(), 1, "nothing changed");
        write_pin(&dir.join("notes.txt"), "unrelated", 5);
        assert_eq!(spawns_after_lookup(), 1, "no version file changed");
        std::fs::remove_file(&pin).expect("remove pin");
        assert_eq!(spawns_after_lookup(), 2, "the pin is gone");
    }

    #[test]
    fn a_new_tool_config_is_seen_without_an_invalidation() {
        let project = tempfile::tempdir().expect("create temp dir");
        assert!(!has_tool_version_config(project.path()));
        std::fs::write(project.path().join("mise.toml"), "[tools]\n").expect("write mise.toml");
        assert!(has_tool_version_config(project.path()));
    }

    #[test]
    fn invalidating_project_version_cache_keeps_other_projects() {
        let first = tempfile::tempdir().expect("create first temp dir");
        let second = tempfile::tempdir().expect("create second temp dir");

        let first_key = key_at("ruby", first.path());
        let second_key = key_at("ruby", second.path());

        VERSION_MEMO.found().clear();
        VERSION_MEMO
            .found()
            .insert(first_key.clone(), "3.3.11".to_owned());
        VERSION_MEMO
            .found()
            .insert(second_key.clone(), "4.0.5".to_owned());

        invalidate_version_cache_at(first.path());

        assert_eq!(
            VERSION_MEMO.found().get(&first_key),
            None,
            "invalidated project's entry should be gone"
        );
        assert_eq!(
            VERSION_MEMO.found().get(&second_key).as_deref(),
            Some("4.0.5"),
            "other project's entry should survive invalidation"
        );
    }

    #[test]
    #[serial_test::serial(global_ttl)]
    fn version_cache_is_bounded_across_many_projects() {
        VERSION_MEMO.found().clear();

        let visits = VERSION_CACHE_CAPACITY.saturating_mul(2);
        for i in 0..visits {
            VERSION_MEMO.found().insert(
                key_at("ruby", &PathBuf::from(format!("/project/{i}"))),
                "3.3.0".to_owned(),
            );
        }

        let len = VERSION_MEMO.found().len();
        assert!(
            len <= VERSION_CACHE_CAPACITY,
            "version cache grew to {len} entries, exceeding cap {VERSION_CACHE_CAPACITY}"
        );

        VERSION_MEMO.found().clear();
    }

    #[test]
    fn tool_version_config_detects_ancestor_files() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let project = temp_dir.path().join("project");
        let nested = project.join("nested");
        std::fs::create_dir_all(&nested).expect("create nested dir");
        std::fs::write(project.join(".tool-versions"), "ruby 3.3\n").expect("write tool versions");

        assert!(has_tool_version_config(&nested));
        assert!(!has_tool_version_config(temp_dir.path()));
    }

    /// mise reads a project's versions from more than `mise.toml`; its other
    /// documented config locations make it govern the directory too.
    #[test]
    fn tool_version_config_detects_mise_config_locations() {
        for relative in [
            "mise.local.toml",
            ".config/mise.toml",
            ".config/mise/config.toml",
            "mise/config.toml",
            ".mise/config.toml",
        ] {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let config = temp_dir.path().join(relative);
            std::fs::create_dir_all(config.parent().expect("config dir"))
                .expect("create config dir");
            std::fs::write(&config, "[tools]\n").expect("write mise config");

            assert!(
                has_tool_version_config(temp_dir.path()),
                "{relative} must count as mise config"
            );
        }
    }

    /// Without `GONOPROXY=none`, a user's `GOPRIVATE=*` makes Go bypass
    /// `GOPROXY=off` and fetch a toolchain directly.
    #[test]
    fn probes_forbid_downloads_and_leave_go_to_select_its_toolchain() {
        let mut command = Command::new("go");
        suppress_toolchain_auto_install(&mut command);
        let envs: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_str()?, value?.to_str()?)))
            .collect();
        let expected = [
            ("GONOPROXY", "none"),
            ("GOPROXY", "off"),
            ("MISE_AUTO_INSTALL", "0"),
            ("MISE_EXEC_AUTO_INSTALL", "0"),
            ("MISE_NOT_FOUND_AUTO_INSTALL", "0"),
            ("RUSTUP_AUTO_INSTALL", "0"),
        ];
        assert_eq!(envs, expected.into());
    }

    #[test]
    fn python_detector_uses_python_command() {
        let detector = PythonDetector;
        assert_eq!(detector.version_command(), ["python", "--version"]);
    }

    /// Stub detector with a custom command and fallbacks; parses the 2nd token.
    #[cfg(unix)]
    struct StubDetector<'a> {
        name: &'static str,
        command: Vec<&'a str>,
        fallbacks: Vec<&'a str>,
    }

    #[cfg(unix)]
    impl VersionSource for StubDetector<'_> {
        fn language_name(&self) -> &'static str {
            self.name
        }

        fn version_command(&self) -> &[&str] {
            &self.command
        }

        fn fallback_programs(&self) -> &[&str] {
            &self.fallbacks
        }

        fn parse_version(&self, output: &str) -> Option<String> {
            output
                .split_whitespace()
                .nth(1)
                .map(std::borrow::ToOwned::to_owned)
        }
    }

    /// Write an executable `/bin/sh` script at `path` with `body`.
    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("write script");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod script");
    }

    #[test]
    #[cfg(unix)]
    fn fallback_program_used_when_primary_not_found() {
        let stub = StubDetector {
            name: "fallback-test",
            command: vec!["gpy-test-no-such-binary-7f3a", "-c", "echo Python 3.11.9"],
            fallbacks: vec!["sh"],
        };

        let version = execute_version_command(&stub, None).expect("fallback should run");
        assert_eq!(version.as_deref(), Some("3.11.9"));
    }

    #[test]
    #[cfg(unix)]
    fn fallback_not_used_on_nonzero_exit() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let marker = temp_dir.path().join("fallback-ran");
        let fallback = temp_dir.path().join("fallback.sh");
        write_script(
            &fallback,
            &format!("echo ran >> '{}'\necho Python 9.9.9", marker.display()),
        );
        let fallback_str = fallback.to_str().expect("utf-8 temp path");
        let stub = StubDetector {
            name: "fallback-test",
            command: vec!["sh", "-c", "exit 1"],
            fallbacks: vec![fallback_str],
        };

        let version = execute_version_command(&stub, None).expect("non-zero exit is Ok(None)");
        assert_eq!(version, None);
        assert!(
            !marker.exists(),
            "fallback must not run after a non-zero exit"
        );
    }

    #[test]
    #[cfg(unix)]
    fn fallback_not_used_when_primary_succeeds() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let marker = temp_dir.path().join("fallback-ran");
        let fallback = temp_dir.path().join("fallback.sh");
        write_script(
            &fallback,
            &format!("echo ran >> '{}'\necho Python 9.9.9", marker.display()),
        );
        let fallback_str = fallback.to_str().expect("utf-8 temp path");
        let stub = StubDetector {
            name: "fallback-test",
            command: vec!["sh", "-c", "echo Python 3.12.1"],
            fallbacks: vec![fallback_str],
        };

        let version = execute_version_command(&stub, None).expect("primary should run");
        assert_eq!(version.as_deref(), Some("3.12.1"));
        assert!(
            !marker.exists(),
            "fallback must not run when primary exists"
        );
    }

    /// Python < 3.4 prints `--version` to stderr: the direct probe must read
    /// it there, as the forwarded-venv probe does.
    #[test]
    #[cfg(unix)]
    fn version_printed_to_the_other_stream_is_parsed() {
        let stub = StubDetector {
            name: "stderr-version-test",
            command: vec!["sh", "-c", "echo Python 2.7.18 >&2"],
            fallbacks: vec![],
        };

        let version = execute_version_command(&stub, None).expect("the probe should run");
        assert_eq!(version.as_deref(), Some("2.7.18"));
    }

    #[test]
    fn python_detector_falls_back_to_python3() {
        assert_eq!(PythonDetector.fallback_programs(), ["python3"]);
    }

    #[test]
    fn other_detectors_have_no_fallback_programs() {
        for detector in get_version_detectors() {
            if detector.language_name() != "python" {
                assert!(
                    detector.fallback_programs().is_empty(),
                    "{} unexpectedly declares fallbacks",
                    detector.language_name()
                );
            }
        }
    }

    /// Lines appended to `path` so far (0 when it does not exist).
    #[cfg(unix)]
    fn spawn_count(path: &Path) -> usize {
        std::fs::read_to_string(path).map_or_default(|contents| contents.lines().count())
    }

    #[test]
    #[cfg(unix)]
    #[serial_test::serial(global_ttl)]
    fn probe_error_is_negatively_cached() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let dir = temp_dir.path();
        let count = dir.join("count");
        let script = dir.join("probe.sh");
        // Non-executable: spawn fails like a timeout, without the 5s wait.
        std::fs::write(&script, "").expect("write non-executable probe");
        let script_str = script.to_str().expect("utf-8 temp path");
        let stub = StubDetector {
            name: "probe-error-test",
            command: vec![script_str],
            fallbacks: vec![],
        };

        assert_eq!(detect_version_at(&stub, Some(dir)), None);

        write_script(
            &script,
            &format!("echo spawn >> '{}'\necho v 1.2.3", count.display()),
        );
        assert_eq!(detect_version_at(&stub, Some(dir)), None);
        assert!(
            !count.exists(),
            "a recent probe failure must suppress re-spawning"
        );
    }

    #[test]
    #[cfg(unix)]
    #[serial_test::serial(global_ttl)]
    fn nonzero_exit_retries_after_failure_ttl() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let dir = temp_dir.path();
        let count = dir.join("count");
        let stub = StubDetector {
            name: "nonzero-exit-test",
            command: vec![
                "sh",
                "-c",
                "echo spawn >> count; test -f ok && echo v 1.2.3 || exit 1",
            ],
            fallbacks: vec![],
        };
        let key = key_at(stub.name, dir);

        assert_eq!(detect_version_at(&stub, Some(dir)), None);
        assert_eq!(spawn_count(&count), 1);

        std::fs::write(dir.join("ok"), "").expect("mark tool installed");
        assert_eq!(detect_version_at(&stub, Some(dir)), None);
        assert_eq!(spawn_count(&count), 1, "no re-probe within the failure TTL");

        VERSION_MEMO.failed().insert(
            key.clone(),
            SystemTime::now() - FAILURE_TTL - Duration::from_secs(1),
        );
        assert_eq!(
            detect_version_at(&stub, Some(dir)).as_deref(),
            Some("1.2.3")
        );
        assert_eq!(spawn_count(&count), 2);
        assert_eq!(VERSION_MEMO.failed().get(&key), None);

        assert_eq!(
            detect_version_at(&stub, Some(dir)).as_deref(),
            Some("1.2.3")
        );
        assert_eq!(spawn_count(&count), 2, "successes stay cached");
    }

    #[test]
    #[cfg(unix)]
    #[serial_test::serial(global_ttl)]
    fn invalidate_clears_failure_entries() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let dir = temp_dir.path();
        let count = dir.join("count");
        let stub = StubDetector {
            name: "invalidate-failure-test",
            command: vec!["sh", "-c", "echo spawn >> count; exit 1"],
            fallbacks: vec![],
        };

        assert_eq!(detect_version_at(&stub, Some(dir)), None);
        assert_eq!(spawn_count(&count), 1);
        assert_eq!(detect_version_at(&stub, Some(dir)), None);
        assert_eq!(spawn_count(&count), 1, "failure recorded");

        invalidate_version_cache_at(dir);
        assert_eq!(detect_version_at(&stub, Some(dir)), None);
        assert_eq!(spawn_count(&count), 2, "invalidation must force a re-probe");
    }

    #[test]
    #[cfg(unix)]
    #[serial_test::serial(global_ttl)]
    fn cached_only_lookup_never_spawns() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let dir = temp_dir.path();
        let count = dir.join("count");
        let stub = StubDetector {
            name: "cached-only-test",
            command: vec!["sh", "-c", "echo spawn >> count; echo v 1.2.3"],
            fallbacks: vec![],
        };

        assert_eq!(
            lookup_version_at(
                &stub,
                Some(&VersionPins::read(dir)),
                ProbePolicy::CachedOnly
            ),
            Err(ColdVersion),
            "a cold version is reported, not probed"
        );
        assert_eq!(spawn_count(&count), 0);

        assert_eq!(
            detect_version_at(&stub, Some(dir)).as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            lookup_version_at(
                &stub,
                Some(&VersionPins::read(dir)),
                ProbePolicy::CachedOnly
            ),
            Ok(Some("1.2.3".to_owned()))
        );
        assert_eq!(spawn_count(&count), 1, "the cached-only read did not spawn");
    }

    #[test]
    fn ruby_version_file_used_when_no_tool_version_config_present() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        std::fs::write(temp_dir.path().join(".ruby-version"), "3.3.11\n")
            .expect("write .ruby-version");

        assert_eq!(
            ruby_version_file(temp_dir.path()).as_deref(),
            Some("3.3.11")
        );
    }

    #[test]
    fn ruby_version_file_found_in_ancestor_directory() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let nested = temp_dir.path().join("nested");
        std::fs::create_dir_all(&nested).expect("create nested dir");
        std::fs::write(temp_dir.path().join(".ruby-version"), "3.2.4\n")
            .expect("write .ruby-version");

        assert_eq!(ruby_version_file(&nested).as_deref(), Some("3.2.4"));
    }

    #[test]
    fn ruby_version_file_defers_when_tool_version_config_present() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        std::fs::write(temp_dir.path().join(".ruby-version"), "3.3.11\n")
            .expect("write .ruby-version");
        std::fs::write(
            temp_dir.path().join("mise.toml"),
            "[tools]\nruby = \"3.3\"\n",
        )
        .expect("write mise.toml");

        assert_eq!(ruby_version_file(temp_dir.path()), None);
    }

    #[test]
    fn missing_ruby_version_file_returns_none() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        assert_eq!(ruby_version_file(temp_dir.path()), None);
    }

    #[test]
    fn ruby_version_file_trims_whitespace_and_skips_comment_lines() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        std::fs::write(
            temp_dir.path().join(".ruby-version"),
            "# managed by rbenv\n  3.3.11  \n",
        )
        .expect("write .ruby-version");

        assert_eq!(
            ruby_version_file(temp_dir.path()).as_deref(),
            Some("3.3.11")
        );
    }
}
