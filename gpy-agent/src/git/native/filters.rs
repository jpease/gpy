//! Keeps a repository's own filter drivers from running.
//!
//! `git status` pipes the content of a changed file through the
//! `filter.<driver>.clean` or `.process` command its attributes name, so an
//! unpacked checkout can bring a program for a prompt to run. Git cannot be
//! told to ignore one config scope, so every driver that repository or worktree
//! config (includes among them) mentions is redefined for the one command with
//! what system and global config say about it, or with nothing. The
//! definitions go through `GIT_CONFIG_COUNT` (git 2.31): `-c` cannot name a
//! driver containing `=`, and the `git status` git starts in each submodule
//! inherits them, so submodules are read too.
//!
//! Where the git directory and worktree are is also asked of git: its reading
//! of `core.worktree` and of a `.git` pointer is the one that counts.
//!
//! What git says is cached until a file it was read from changes, so a status
//! costs no extra spawn while config and index stay as they are.
//!
//! git before 2.26 cannot say which scope a setting has; there nothing is
//! redefined, and repository filters run.

use super::{parser, spawn_git};
use crate::cache::bounded::NATIVE_GIT_CONFIG_CACHE_CAPACITY;
use crate::cache::ttl_map::TtlMap;
use crate::{Error, Result};
use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Bounds how long a change no watched file shows, such as a system config
/// created outside `/etc`, goes unnoticed.
const TTL: Duration = Duration::from_hours(1);

/// Submodules nested deeper than this fail the command.
const MAX_SUBMODULE_DEPTH: usize = 32;

/// Location and config per directory git is run in.
static CONFIGS: TtlMap<PathBuf, Arc<Config>> =
    TtlMap::with_ttl(NATIVE_GIT_CONFIG_CACHE_CAPACITY, TTL);

/// The index state and the submodule paths it records, per git directory.
static GITLINKS: TtlMap<PathBuf, (Option<Stamp>, Arc<[PathBuf]>)> =
    TtlMap::with_ttl(NATIVE_GIT_CONFIG_CACHE_CAPACITY, TTL);

/// Identity of a file's contents, as far as its metadata tells.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    /// Size in bytes.
    len: u64,
    /// Modification time.
    modified: Option<SystemTime>,
    /// Inode and change time, which unpacking an archive cannot choose.
    #[cfg(unix)]
    changed: (u64, i64, i64),
}

/// The current [`Stamp`] of `path`; `None` when it cannot be read.
fn stamp(path: &Path) -> Option<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt as _;

    let meta = fs::metadata(path).ok()?;
    // A git directory changes with every index write; only which one it is
    // matters here.
    let directory = meta.is_dir();
    Some(Stamp {
        len: if directory { 0 } else { meta.len() },
        modified: meta.modified().ok().filter(|_| !directory),
        #[cfg(unix)]
        changed: if directory {
            (meta.ino(), 0, 0)
        } else {
            (meta.ino(), meta.ctime(), meta.ctime_nsec())
        },
    })
}

/// The commands system and global config give one driver.
#[derive(Default)]
struct Driver {
    /// `filter.<driver>.clean`.
    clean: Option<OsString>,
    /// `filter.<driver>.process`.
    process: Option<OsString>,
    /// `filter.<driver>.required`.
    required: Option<OsString>,
}

impl Driver {
    /// Whether a command of this driver runs git-lfs.
    fn runs_lfs(&self) -> bool {
        [&self.clean, &self.process]
            .into_iter()
            .flatten()
            .any(|command| command.as_encoded_bytes().windows(3).any(|w| w == b"lfs"))
    }
}

/// Where one repository is, and what its config says about filters.
#[derive(Default)]
struct Config {
    /// The git directory, as git resolves it.
    git_dir: PathBuf,
    /// The top of the worktree, as git resolves it.
    top: PathBuf,
    /// The files that decide all of this, as they were when it was read.
    watched: Vec<(PathBuf, Option<Stamp>)>,
    /// Drivers of system and global config, by name.
    trusted: BTreeMap<Vec<u8>, Driver>,
    /// Drivers repository config mentions, with whether it sets `process`.
    local: BTreeMap<Vec<u8>, bool>,
    /// Whether repository config names a git-lfs extension, a command the
    /// global git-lfs filter would run.
    lfs_extension: bool,
}

impl Config {
    fn watch(&mut self, path: PathBuf) {
        let state = stamp(&path);
        self.watched.push((path, state));
    }

    fn unchanged(&self) -> bool {
        self.watched.iter().all(|(path, seen)| stamp(path) == *seen)
    }

    /// Record one `key[\nvalue]` entry read from `origin` at `scope`.
    fn record(&mut self, scope: &[u8], origin: &[u8], entry: &[u8]) {
        let mut parts = entry.splitn(2, |&byte| byte == b'\n');
        let key = parts.next().unwrap_or_default();
        let value = parts
            .next()
            .map(|bytes| parser::path_from_bytes(bytes).into_os_string());
        let trusted = matches!(scope, b"system" | b"global");

        if let Some(bytes) = origin.strip_prefix(b"file:") {
            let file = parser::path_from_bytes(bytes);
            // An include target may not exist yet, or wait on its condition.
            if (key == b"include.path"
                || (key.starts_with(b"includeif.") && key.ends_with(b".path")))
                && let Some(target) = value.as_deref().and_then(|v| include_target(&file, v))
            {
                self.watch(target);
            }
            if self.watched.iter().all(|(path, _)| *path != file) {
                self.watch(file);
            }
        }

        if !trusted && key.starts_with(b"lfs.extension.") {
            self.lfs_extension = true;
        }
        let Some(rest) = key.strip_prefix(b"filter.") else {
            return;
        };
        let Some(dot) = rest.iter().rposition(|&byte| byte == b'.') else {
            return;
        };
        let (name, variable) = rest.split_at(dot);
        if !matches!(variable, b".clean" | b".process" | b".required") {
            return;
        }
        if trusted {
            let driver = self.trusted.entry(name.to_vec()).or_default();
            match variable {
                b".clean" => driver.clean = value,
                b".process" => driver.process = value,
                // A key with no value is a true boolean.
                _ => driver.required = Some(value.unwrap_or_else(|| OsString::from("true"))),
            }
        } else {
            *self.local.entry(name.to_vec()).or_default() |= variable == b".process";
        }
    }
}

/// The file an `include.path` in `origin` points at.
fn include_target(origin: &Path, value: &OsStr) -> Option<PathBuf> {
    let path = Path::new(value);
    if let Ok(rest) = path.strip_prefix("~") {
        return std::env::var_os("HOME").map(|home| Path::new(&home).join(rest));
    }
    Some(origin.parent()?.join(path))
}

/// Watch the files that can change a listing without appearing in one.
fn watch_candidates(config: &mut Config, git_dir: &Path) {
    let common = crate::git::resolve_common_dir(git_dir).unwrap_or_else(|| git_dir.to_path_buf());
    config.watch(git_dir.join("commondir"));
    config.watch(common.join("config"));
    config.watch(git_dir.join("config.worktree"));
    // `includeIf "onbranch:…"` follows HEAD.
    config.watch(git_dir.join("HEAD"));
    config.watch(git_dir.join("reftable").join("tables.list"));

    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = var("HOME").map(PathBuf::from);
    let xdg = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|dir| dir.join(".config")));
    let candidates = [
        var("GIT_CONFIG_GLOBAL").map(PathBuf::from),
        home.map(|dir| dir.join(".gitconfig")),
        xdg.map(|dir| dir.join("git").join("config")),
        Some(var("GIT_CONFIG_SYSTEM").map_or_else(|| "/etc/gitconfig".into(), PathBuf::from)),
    ];
    for path in candidates.into_iter().flatten() {
        config.watch(path);
    }
}

/// The git directory and worktree top of the repository git finds from `repo`.
///
/// # Errors
///
/// Returns an error if git cannot name both by `deadline`.
fn locate(repo: &Path, deadline: Instant) -> Result<(PathBuf, PathBuf)> {
    let args = ["rev-parse", "--absolute-git-dir", "--show-toplevel"];
    let output = spawn_git(repo, &args, &[], &[], deadline)?;
    // Untrimmed: a name may end in a space.
    let mut lines = output
        .strip_suffix(b"\n")
        .unwrap_or(&output)
        .split(|&byte| byte == b'\n');
    match (lines.next(), lines.next(), lines.next()) {
        (Some(git_dir), Some(top), None) => Ok((
            parser::path_from_bytes(git_dir),
            parser::path_from_bytes(top),
        )),
        _ => Err(Error::git("cannot locate the repository".to_owned())),
    }
}

/// Whether the lookup failed because git predates `config --show-scope` (2.26).
fn predates_show_scope(error: &Error) -> bool {
    let message = error.to_string();
    message.contains("unknown option") && message.contains("show-scope")
}

/// Where the repository at `repo` is and what its config says about filters,
/// from the cache while every watched file is as it was.
///
/// # Errors
///
/// Returns an error if git cannot say by `deadline`.
fn config(repo: &Path, deadline: Instant) -> Result<Arc<Config>> {
    if let Some(cached) = CONFIGS.get(repo).filter(|cached| cached.unchanged()) {
        return Ok(cached);
    }

    let mut listed = Config::default();
    // Before asking, so a write during either command is seen next time.
    listed.watch(repo.join(".git"));
    let (git_dir, top) = locate(repo, deadline)?;
    watch_candidates(&mut listed, &git_dir);
    // Naming the git directory makes every origin path absolute.
    let mut named = OsString::from("--git-dir=");
    named.push(&git_dir);
    let mut args = vec![named];
    args.extend(["config", "--list", "-z", "--show-scope", "--show-origin"].map(OsString::from));
    // Untranslated, for `predates_show_scope`.
    match spawn_git(repo, &args, &[("LC_ALL", "C")], &[], deadline) {
        Ok(output) => {
            let mut fields = output.split(|&byte| byte == b'\0');
            while let (Some(scope), Some(origin), Some(entry)) =
                (fields.next(), fields.next(), fields.next())
            {
                listed.record(scope, origin, entry);
            }
        }
        Err(error) if predates_show_scope(&error) => {}
        Err(error) => return Err(error),
    }
    listed.git_dir = git_dir;
    listed.top = top;

    let shared = Arc::new(listed);
    CONFIGS.insert(repo.to_path_buf(), Arc::clone(&shared));
    Ok(shared)
}

/// The paths, relative to the worktree top, the index of `repo` records as
/// submodules, asked again only when the index changes.
///
/// # Errors
///
/// Returns an error if git cannot list the index by `deadline`.
fn gitlinks(repo: &Path, git_dir: &Path, deadline: Instant) -> Result<Arc<[PathBuf]>> {
    let index = stamp(&git_dir.join("index"));
    if index.is_none() {
        return Ok(Arc::from([]));
    }
    if let Some((seen, paths)) = GITLINKS.get(git_dir)
        && seen == index
    {
        return Ok(paths);
    }

    // `:/` with `--full-name`: the whole index, from the top, even when `repo`
    // is below it.
    let args = ["ls-files", "--stage", "-z", "--full-name", "--", ":/"];
    let output = spawn_git(repo, &args, &[], &[], deadline)?;
    // `<mode> <object> <stage>\t<path>`, NUL-terminated.
    let paths: Arc<[PathBuf]> = output
        .split(|&byte| byte == b'\0')
        .filter_map(|entry| entry.strip_prefix(b"160000 "))
        .filter_map(|entry| entry.splitn(2, |&byte| byte == b'\t').nth(1))
        .map(parser::path_from_bytes)
        .collect();
    GITLINKS.insert(git_dir.to_path_buf(), (index, Arc::clone(&paths)));
    Ok(paths)
}

/// What the repository and its submodules mention, as [`collect`] finds it.
#[derive(Default)]
struct Mentioned {
    /// Driver names, with whether any repository sets `process`.
    local: BTreeMap<Vec<u8>, bool>,
    /// Whether any repository names a git-lfs extension.
    lfs_extension: bool,
    /// Git directory and worktree top of each repository read.
    seen: HashSet<(PathBuf, PathBuf)>,
}

/// Add what `repo` and its populated submodules mention to `found`, and return
/// `repo`'s own config.
///
/// # Errors
///
/// Returns an error if git fails, `deadline` passes, or submodules nest deeper
/// than [`MAX_SUBMODULE_DEPTH`].
fn collect(
    repo: &Path,
    depth: usize,
    found: &mut Mentioned,
    deadline: Instant,
) -> Result<Arc<Config>> {
    let own = config(repo, deadline)?;
    // A directory whose `.git` is no repository leads git back to its parent.
    if !found.seen.insert((own.git_dir.clone(), own.top.clone())) {
        return Ok(own);
    }
    for (name, sets_process) in &own.local {
        *found.local.entry(name.clone()).or_default() |= sets_process;
    }
    found.lfs_extension |= own.lfs_extension;

    for path in gitlinks(repo, &own.git_dir, deadline)?.iter() {
        let submodule = own.top.join(path);
        // Git enters only a real directory that holds a repository.
        if submodule.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            && submodule.join(".git").symlink_metadata().is_ok()
        {
            if depth >= MAX_SUBMODULE_DEPTH {
                return Err(Error::git("submodules nest too deeply".to_owned()));
            }
            let deeper = depth.saturating_add(1);
            collect(&submodule, deeper, found, deadline)?;
        }
    }
    Ok(own)
}

/// [`overrides`] for a git command with these `args`: none for a subcommand
/// that never converts worktree content.
///
/// # Errors
///
/// Same as [`overrides`].
pub(super) fn overrides_for<S: AsRef<OsStr>>(
    repo: &Path,
    args: &[S],
    deadline: Instant,
) -> Result<Vec<(String, OsString)>> {
    const READS_NO_CONTENT: [&str; 6] = [
        "config",
        "ls-files",
        "remote",
        "rev-parse",
        "stash",
        "symbolic-ref",
    ];
    let reads_no_content = args
        .first()
        .is_some_and(|first| READS_NO_CONTENT.iter().any(|name| first.as_ref() == *name));
    if reads_no_content {
        return Ok(Vec::new());
    }
    overrides(repo, deadline)
}

/// Environment that redefines, for one git command in `repo`, every filter
/// driver repository config could make it run. Empty when there is none.
///
/// # Errors
///
/// Returns an error if git cannot say which drivers there are; the command
/// must then not run.
fn overrides(repo: &Path, deadline: Instant) -> Result<Vec<(String, OsString)>> {
    let mut found = Mentioned::default();
    let own = collect(repo, 0, &mut found, deadline)?;
    let Mentioned {
        mut local,
        lfs_extension,
        ..
    } = found;

    let mut pairs: Vec<(OsString, OsString)> = Vec::new();
    let mut define = |name: &[u8], variable: &str, value: OsString| {
        let mut key = OsString::from("filter.");
        key.push(parser::path_from_bytes(name));
        key.push(variable);
        pairs.push((key, value));
    };

    // A repository-chosen git-lfs extension turns the global filter against
    // the user, so that one is switched off altogether.
    let hijacked = |driver: &Driver| lfs_extension && driver.runs_lfs();
    for (name, driver) in own.trusted.iter().filter(|(_, driver)| hijacked(driver)) {
        local.remove(name);
        define(name, ".clean", OsString::new());
        if driver.process.is_some() {
            define(name, ".process", OsString::new());
        }
        define(name, ".required", OsString::from("false"));
    }

    let none = Driver::default();
    for (name, sets_process) in local {
        let driver = own.trusted.get(&name).unwrap_or(&none);
        let clean = driver.clean.clone().unwrap_or_default();
        // An empty `process` also stops git from using `clean`, so a driver
        // whose repository adds one over a global `clean` runs nothing.
        let runs = driver.process.as_ref().map_or_else(
            || !sets_process && !clean.is_empty(),
            |command| !command.is_empty(),
        );
        define(&name, ".clean", clean);
        if driver.process.is_some() || sets_process {
            define(
                &name,
                ".process",
                driver.process.clone().unwrap_or_default(),
            );
        }
        let required = driver.required.clone().filter(|_| runs);
        define(
            &name,
            ".required",
            required.unwrap_or_else(|| "false".into()),
        );
    }

    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let mut envs = vec![(
        "GIT_CONFIG_COUNT".to_owned(),
        OsString::from(pairs.len().to_string()),
    )];
    for (index, (key, value)) in pairs.into_iter().enumerate() {
        envs.push((format!("GIT_CONFIG_KEY_{index}"), key));
        envs.push((format!("GIT_CONFIG_VALUE_{index}"), value));
    }
    Ok(envs)
}
