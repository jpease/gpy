//! Asking `gh` and `glab`.
//!
//! The remote URL is the repository's, so untrusted. A host is asked only when
//! it is a public service or listed in `git.ci_hosts`, and only once the client
//! is known to hold a login for it, which a local lookup answers. Values are
//! passed as arguments, never through a shell. The client runs in `/`, so it
//! reads no repository's configuration, and is found on absolute `PATH`
//! entries only.
//!
//! Both clients may renew a stored login during any request, and the old one is
//! spent the moment the server answers: a client killed in between is logged
//! out. `gh` holds `SIGTERM` off for that long; hence [`Limits::grace`], and
//! only one query per client at a time.

use super::board::{Claim, CommitId};
use super::remote::Remote;
use super::{CiState, QueryError, reply};
use crate::config::GitSettings;
use crate::config::ci_hosts::{CiHost, CiProvider, HostName, provider_of};
use crate::debug_log;
use crate::git::native::remotes;
use crate::process::{WaitError, spawn_in_own_process_group, wait_with_timeout_and_grace};
use crate::sync_ext::MutexExt;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::Duration;

/// Answers what CI says about the commit of a [`Claim`].
pub(crate) trait CiSource: Send + Sync {
    /// The commit's CI state; `None` when there is nothing to show.
    ///
    /// # Errors
    /// Returns why the question got no answer; the caller backs off.
    fn state(&self, claim: &Claim, git: &GitSettings) -> Result<Option<CiState>, QueryError>;
}

/// How long the clients may take.
#[derive(Clone, Copy)]
struct Limits {
    /// For the login lookup, which stays on this machine.
    lookup: Duration,
    /// For a query. Generous, because nothing waits for it and stopping a
    /// client that is renewing its login can lose the login.
    query: Duration,
    /// From `SIGTERM` to `SIGKILL`. Longer than the 2 minutes `gh` allows
    /// itself to renew a login.
    grace: Duration,
}

const LIMITS: Limits = Limits {
    lookup: Duration::from_secs(10),
    query: Duration::from_secs(60),
    grace: Duration::from_secs(150),
};

/// `GITLAB_TOKEN` and its aliases, which `glab` prefers to a stored login.
const GITLAB_TOKEN_VARS: [&str; 3] = ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"];

/// Where `glab` reads which server those tokens are for.
const GITLAB_HOST_VARS: [&str; 3] = ["GITLAB_HOST", "GITLAB_URI", "GL_HOST"];

/// Settings that would add output, prompts, telemetry or another target.
const CLEARED_VARS: [&str; 9] = [
    "GH_DEBUG",
    "DEBUG",
    "GH_REPO",
    "GH_FORCE_TTY",
    "CLICOLOR_FORCE",
    "GLAB_DEBUG",
    "GLAB_DEBUG_HTTP",
    "GITLAB_REPO",
    "FORCE_HYPERLINKS",
];

const QUIET_VARS: [(&str, &str); 9] = [
    ("NO_COLOR", "1"),
    ("GH_PROMPT_DISABLED", "1"),
    ("GH_NO_UPDATE_NOTIFIER", "1"),
    ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
    ("GH_TELEMETRY", "false"),
    ("GLAB_NO_PROMPT", "true"),
    ("GLAB_CHECK_UPDATE", "false"),
    ("GLAB_SEND_TELEMETRY", "false"),
    ("GLAB_SHOW_WHATS_NEW", "false"),
];

/// One query per client at a time: a login being renewed can be used once, so
/// two clients renewing it together could lose it.
static GH: Mutex<()> = Mutex::new(());
static GLAB: Mutex<()> = Mutex::new(());

/// [`CiSource`] over the real command-line clients.
pub(crate) struct CliSource {
    /// The absolute entries of `PATH`.
    path: Vec<PathBuf>,
    /// The `GitLab` server the environment's token is for, if one is set.
    gitlab_token_host: Option<HostName>,
    limits: Limits,
}

impl CliSource {
    /// The clients on this process's `PATH`, with its environment.
    pub(crate) fn from_env() -> Self {
        Self::with_env(&|name| std::env::var_os(name), LIMITS)
    }

    fn with_env(var: &dyn Fn(&str) -> Option<OsString>, limits: Limits) -> Self {
        let set = |name: &&str| var(name).filter(|value| !value.is_empty());
        let path = var("PATH").map_or_default(|value| {
            std::env::split_paths(&value)
                .filter(|entry| entry.is_absolute())
                .collect()
        });
        let gitlab_token_host = GITLAB_TOKEN_VARS.iter().find_map(set).and_then(|_token| {
            let named = GITLAB_HOST_VARS.iter().find_map(set);
            let url = named.map_or_else(
                || Some("gitlab.com".to_owned()),
                |value| value.into_string().ok(),
            )?;
            let host = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
            HostName::parse(host.split('/').next()?)
        });
        Self {
            path,
            gitlab_token_host,
            limits,
        }
    }

    /// The program `name` on the absolute `PATH` entries.
    fn locate(&self, name: &str) -> Option<PathBuf> {
        self.path
            .iter()
            .map(|dir| dir.join(name))
            .find(|candidate| is_executable(candidate))
    }

    /// `program` with no terminal, no repository and nothing extra to say.
    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        for name in CLEARED_VARS {
            command.env_remove(name);
        }
        command
            .envs(QUIET_VARS)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Cannot fail: these entries came from splitting a `PATH`.
        if let Ok(path) = std::env::join_paths(&self.path) {
            command.env("PATH", path);
        }
        command
    }

    /// Run `command` to its end or `limit`.
    ///
    /// # Errors
    /// Returns [`QueryError::Spawn`] or [`QueryError::TimedOut`].
    fn run(&self, mut command: Command, limit: Duration) -> Result<Output, QueryError> {
        spawn_in_own_process_group(&mut command);
        let child = command.spawn().map_err(|_error| QueryError::Spawn)?;
        wait_with_timeout_and_grace(child, limit, self.limits.grace).map_err(|error| match error {
            WaitError::TimedOut(_) => QueryError::TimedOut,
            WaitError::Io(_) | WaitError::WorkerDisconnected => QueryError::Spawn,
        })
    }

    /// Ask `GitHub`.
    ///
    /// # Errors
    /// Returns why the query got no answer.
    fn ask_github(
        &self,
        gh: &Path,
        remote: &Remote,
        commit: &CommitId,
    ) -> Result<Option<CiState>, QueryError> {
        let Some((owner, name)) = remote.path.owner_and_name() else {
            return Ok(None);
        };
        let host = remote.host.as_str();
        if !self.gh_has_login(gh, host)? {
            debug_log!("ci", "gh is not logged in to {host}");
            return Ok(None);
        }
        let mut command = self.command(gh);
        command
            .args(["api", "graphql"])
            .arg(format!("--hostname={host}"));
        for field in [
            format!("query={}", reply::GITHUB_QUERY),
            format!("owner={owner}"),
            format!("name={name}"),
            format!("oid={}", commit.as_str()),
        ] {
            command.arg("-f").arg(field);
        }
        reply::github_state(&self.query(command)?)
    }

    /// Whether `gh` holds a login for `host`, without contacting it. The token
    /// it prints goes to `/dev/null`.
    ///
    /// # Errors
    /// Returns an error when `gh` cannot be run or hangs.
    fn gh_has_login(&self, gh: &Path, host: &str) -> Result<bool, QueryError> {
        let lookup = |options: &[&str]| {
            let mut command = self.command(gh);
            command
                .args(["auth", "token"])
                .args(options)
                .arg(format!("--hostname={host}"))
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            self.run(command, self.limits.lookup)
        };
        // A lookup that renewed the login could lose it if stopped.
        let found = lookup(&["--no-refresh"])?;
        if found.status.success() {
            return Ok(true);
        }
        // A `gh` too old for the option has no logins to renew either.
        if String::from_utf8_lossy(&found.stderr).contains("unknown flag") {
            return Ok(lookup(&[])?.status.success());
        }
        Ok(false)
    }

    /// Ask `GitLab`.
    ///
    /// # Errors
    /// Returns why the query got no answer.
    fn ask_gitlab(
        &self,
        glab: &Path,
        remote: &Remote,
        commit: &CommitId,
    ) -> Result<Option<CiState>, QueryError> {
        let host = remote.host.as_str();
        // `glab` prefers a token from the environment to the stored login of
        // whatever host it is given, so any other host must not see one.
        let has_token = self.gitlab_token_host.as_ref() == Some(&remote.host);
        let glab_command = || {
            let mut command = self.command(glab);
            if !has_token {
                for name in GITLAB_TOKEN_VARS.iter().chain(&["GITLAB_API_HOST"]) {
                    command.env_remove(name);
                }
            }
            command
        };
        if !has_token {
            // Reads the local configuration or keyring. It exits 0 either way,
            // so the token's presence is the answer; it is dropped here.
            let mut lookup = glab_command();
            lookup
                .args(["config", "get", "token"])
                .arg(format!("--host={host}"));
            let found = self.run(lookup, self.limits.lookup)?;
            if !found.status.success() || found.stdout.trim_ascii().is_empty() {
                debug_log!("ci", "glab is not logged in to {host}");
                return Ok(None);
            }
        }
        let mut command = glab_command();
        command
            .args(["api", "graphql"])
            .arg(format!("--hostname={host}"));
        for field in [
            format!("query={}", reply::GITLAB_QUERY),
            format!("path={}", remote.path.as_str()),
            format!("sha={}", commit.as_str()),
        ] {
            command.arg("-f").arg(field);
        }
        reply::gitlab_state(&self.query(command)?)
    }

    /// The stdout of a query that succeeded.
    ///
    /// # Errors
    /// Returns why it did not.
    fn query(&self, command: Command) -> Result<Vec<u8>, QueryError> {
        let output = self.run(command, self.limits.query)?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(QueryError::Refused)
        }
    }

    /// Ask about `commit` at `url`; `None` without starting a request unless
    /// `url` is on a host with a provider and a login.
    ///
    /// # Errors
    /// Returns why the query got no answer.
    fn ask(
        &self,
        url: &str,
        commit: &CommitId,
        hosts: &[CiHost],
    ) -> Result<Option<CiState>, QueryError> {
        let Some(remote) = Remote::parse(url) else {
            return Ok(None);
        };
        let Some(provider) = provider_of(&remote.host, hosts) else {
            return Ok(None);
        };
        let (name, turn) = match provider {
            CiProvider::GitHub => ("gh", &GH),
            CiProvider::GitLab => ("glab", &GLAB),
        };
        let Some(program) = self.locate(name) else {
            debug_log!("ci", "{name} is not installed");
            return Ok(None);
        };
        let _turn = turn.lock_or_recover();
        match provider {
            CiProvider::GitHub => self.ask_github(&program, &remote, commit),
            CiProvider::GitLab => self.ask_gitlab(&program, &remote, commit),
        }
    }
}

impl CiSource for CliSource {
    fn state(&self, claim: &Claim, git: &GitSettings) -> Result<Option<CiState>, QueryError> {
        let timeout = Duration::from_secs(git.timeout_seconds.get());
        let urls = remotes::urls_to_ask(claim.root(), claim.branch(), timeout)
            .map_err(|_error| QueryError::Remotes)?;
        first_state(&urls, |url| self.ask(url, claim.commit(), &git.ci_hosts))
    }
}

/// Whether `path` is a file this user could run.
fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The first state among `urls`, else the first error, else nothing.
///
/// # Errors
/// Returns the first error when no URL gave a state.
fn first_state(
    urls: &[String],
    mut ask: impl FnMut(&str) -> Result<Option<CiState>, QueryError>,
) -> Result<Option<CiState>, QueryError> {
    let mut nothing = Ok(None);
    for url in urls {
        match ask(url) {
            Ok(Some(state)) => return Ok(Some(state)),
            Ok(None) => {}
            Err(error) => nothing = nothing.and(Err(error)),
        }
    }
    nothing
}

#[cfg(test)]
#[cfg(unix)]
mod tests;
