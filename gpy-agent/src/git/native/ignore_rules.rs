//! The parts of git's ignore rules that live outside the ignore files of a
//! working tree: the tracked files they match, the global excludes file and
//! whether patterns fold case. Also the one index question the watcher asks
//! beside them: whether a path is a submodule.

use super::{NativeGitBackend, parser, run_git_quiet_bytes_until};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the ignore-rule queries live in their own submodule of the backend"
)]
impl NativeGitBackend {
    /// Tracked files that match ignore rules (force-added with `git add -f`),
    /// as absolute best-effort-canonical paths; `Some(empty)` when there are
    /// none. `None` when git fails or times out, so callers do not mistake an
    /// unknown answer for "none".
    #[must_use]
    pub fn tracked_ignored_files(repo_root: &Path) -> Option<Vec<PathBuf>> {
        let output = run_git_quiet_bytes_until(
            repo_root,
            &["ls-files", "--cached", "-i", "--exclude-standard", "-z"],
            &[],
            Self::default_deadline(),
        )
        .ok()?;

        Some(
            output
                .split(|&byte| byte == b'\0')
                .filter(|entry| !entry.is_empty())
                .map(|rel| {
                    let joined = repo_root.join(parser::path_from_bytes(rel));
                    fs::canonicalize(&joined).unwrap_or(joined)
                })
                .collect(),
        )
    }

    /// Whether the index of the repository at `repo_root` records `path`
    /// (relative to it) as a submodule: an entry of mode `160000` at exactly
    /// that path. Reads the index only, and only the entries at or below
    /// `path`. `None` when git fails or times out.
    #[must_use]
    pub fn holds_gitlink(repo_root: &Path, path: &Path) -> Option<bool> {
        let args: [&OsStr; 5] = [
            OsStr::new("ls-files"),
            OsStr::new("--stage"),
            OsStr::new("-z"),
            OsStr::new("--"),
            path.as_os_str(),
        ];
        let output = run_git_quiet_bytes_until(
            repo_root,
            &args,
            // A directory name may hold pathspec magic or glob characters.
            &[("GIT_LITERAL_PATHSPECS", "1")],
            Self::default_deadline(),
        )
        .ok()?;

        // `<mode> <object> <stage>\t<path>`, NUL-terminated.
        Some(
            output
                .split(|&byte| byte == b'\0')
                .filter_map(|entry| entry.strip_prefix(b"160000 "))
                .filter_map(|entry| entry.splitn(2, |&byte| byte == b'\t').nth(1))
                .any(|entry_path| parser::path_from_bytes(entry_path) == path),
        )
    }

    /// Git's global ignore file for `repo_root`: `core.excludesFile` (a
    /// relative value is taken against `repo_root`), else git's default
    /// `$XDG_CONFIG_HOME/git/ignore` or `$HOME/.config/git/ignore`. Not
    /// checked for existence; `None` when no candidate can be named.
    #[must_use]
    pub fn global_excludes_file(repo_root: &Path) -> Option<PathBuf> {
        if let Some(value) = Self::run_git_optional(
            repo_root,
            &["config", "--path", "--get", "core.excludesFile"],
            Self::default_deadline(),
        ) && !value.trim().is_empty()
        {
            return Some(repo_root.join(value.trim()));
        }
        let non_empty_var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        non_empty_var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty_var("HOME").map(|home| Path::new(&home).join(".config")))
            .map(|config_home| config_home.join("git").join("ignore"))
    }

    /// `core.ignorecase` of the repository at `repo_root`, read from git on
    /// every call: `Some(false)` when unset at every scope, `None` when git
    /// fails or times out.
    #[must_use]
    pub fn ignore_case(repo_root: &Path) -> Option<bool> {
        Self::read_ignore_case(repo_root, Self::default_deadline())
    }

    /// [`Self::ignore_case`], finishing by `deadline`.
    pub(super) fn read_ignore_case(repo_path: &Path, deadline: Instant) -> Option<bool> {
        // `--default false` makes an unset key succeed with `false`, so only a
        // genuine failure yields `None`.
        let value = Self::run_git_optional(
            repo_path,
            &[
                "config",
                "--type=bool",
                "--default",
                "false",
                "--get",
                "core.ignorecase",
            ],
            deadline,
        )?;
        Some(value.trim() == "true")
    }
}
