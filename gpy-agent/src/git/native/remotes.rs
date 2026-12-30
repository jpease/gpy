//! Which remotes to ask about a branch's commits.

use super::{NativeGitBackend, run_git_quiet_env_until};
use crate::{Error, Result};
use std::path::Path;
use std::time::{Duration, Instant};

/// The remote a fork's changes go to, by convention.
const FORK_BASE: &str = "upstream";

/// The branch checked out in `repo_root`; `None` when `HEAD` is detached or git
/// cannot say by `deadline`.
pub(crate) fn checked_out_branch(repo_root: &Path, deadline: Instant) -> Option<String> {
    let args = ["symbolic-ref", "--quiet", "HEAD"];
    let head = NativeGitBackend::run_git_optional(repo_root, &args, deadline)?;
    head.trim_end()
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
}

/// URLs of the remotes to ask about the commit checked out in `repo_root`, in
/// order: the remote `branch` tracks, then one named `upstream` when that is
/// another. A branch that tracks none (or a detached `HEAD`) uses git's own
/// default: `origin`, or the only remote. Reads configuration only, with
/// `url.*.insteadOf` applied; the values are the repository's and untrusted.
///
/// # Errors
/// Returns an error if git fails or `timeout` passes.
pub(crate) fn urls_to_ask(
    repo_root: &Path,
    branch: Option<&str>,
    timeout: Duration,
) -> Result<Vec<String>> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| Error::git("remote timeout is too large for the clock".to_owned()))?;
    let listed = run_git_quiet_env_until(repo_root, &["remote", "-v"], &[], deadline)?;
    let tracked = branch.and_then(|name| {
        let key = format!("branch.{name}.remote");
        NativeGitBackend::run_git_optional(repo_root, &["config", "--get", &key], deadline)
    });
    Ok(select(&listed, tracked.as_deref()))
}

/// The URLs to ask, from `git remote -v` output and the tracked remote's name
/// or, as `gh pr checkout` writes for a fork, its URL.
fn select(listed: &str, tracked: Option<&str>) -> Vec<String> {
    let fetch: Vec<(&str, &str)> = listed
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once('\t')?;
            // A partial clone's filter follows: `(fetch) [blob:none]`.
            let (url, _filter) = rest.rsplit_once(" (fetch)")?;
            Some((name, url))
        })
        .collect();
    let url_of = |wanted: &str| {
        fetch
            .iter()
            .find(|(name, _)| *name == wanted)
            .map(|(_, url)| *url)
    };
    // `.` tracks a branch of this repository.
    let first = tracked.filter(|name| *name != ".").map_or_else(
        || {
            url_of("origin").or(match fetch.as_slice() {
                [(_, sole)] => Some(*sole),
                _ => None,
            })
        },
        |name| url_of(name).or_else(|| name.contains(':').then_some(name)),
    );
    let mut urls: Vec<String> = Vec::with_capacity(2);
    for url in [first, url_of(FORK_BASE)].into_iter().flatten() {
        if !urls.iter().any(|known| known == url) {
            urls.push(url.to_owned());
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::{select, urls_to_ask};
    use std::time::Duration;

    const FORK: &str = "origin\tgit@github.com:me/name.git (fetch)\n\
        origin\tgit@github.com:me/name.git (push)\n\
        upstream\thttps://github.com/base/name.git (fetch) [blob:none]\n\
        upstream\thttps://github.com/base/name.git (push)";

    #[test]
    fn the_tracked_remote_comes_first_then_upstream() {
        let (mine, base) = (
            "git@github.com:me/name.git",
            "https://github.com/base/name.git",
        );
        assert_eq!(select(FORK, Some("origin")), [mine, base]);
        assert_eq!(select(FORK, Some("upstream")), [base]);
        assert_eq!(select(FORK, None), [mine, base], "origin is the default");
        assert_eq!(
            select(FORK, Some(".")),
            [mine, base],
            "tracks a local branch"
        );
        assert_eq!(
            select(FORK, Some("https://github.com/them/name.git")),
            ["https://github.com/them/name.git", base],
            "a branch may track a URL"
        );
    }

    #[test]
    fn a_sole_remote_is_the_default_whatever_its_name() {
        assert_eq!(select("gl\tgit@h:a/b.git (fetch)", None), ["git@h:a/b.git"]);
        let none = Vec::<String>::new();
        assert_eq!(select("a\tx:a/b (fetch)\nb\ty:a/b (fetch)", None), none);
        assert_eq!(select("", Some("origin")), none);
    }

    #[test]
    fn urls_are_read_from_the_repository_with_rewrites_applied() {
        let dir = tempfile::tempdir().expect("temp dir");
        for args in [
            &["init", "-q", "--initial-branch=main"][..],
            &["remote", "add", "origin", "gh:owner/name"],
            &["remote", "add", "work", "gh:work/name"],
            &["config", "url.https://github.com/.insteadOf", "gh:"],
            &["config", "branch.main.remote", "work"],
        ] {
            let done = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .status()
                .expect("run git");
            assert!(done.success(), "git {args:?}");
        }
        let ask = |branch| urls_to_ask(dir.path(), branch, Duration::from_secs(10)).expect("urls");
        assert_eq!(ask(Some("main")), ["https://github.com/work/name"]);
        assert_eq!(ask(None), ["https://github.com/owner/name"]);
    }
}
