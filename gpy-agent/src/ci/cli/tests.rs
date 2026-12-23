//! The clients replaced by shell scripts that log what they were given.

use super::{CliSource, Limits, first_state};
use crate::ci::board::CommitId;
use crate::ci::{CiState, QueryError};
use crate::config::ci_hosts::CiHost;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const GITHUB_PASSED: &str = include_str!("../../../tests/fixtures/ci/github_rollup.json");
const GITLAB_RUNNING: &str = include_str!("../../../tests/fixtures/ci/gitlab_pipeline.json");
const GITHUB_URL: &str = "git@github.com:owner/name.git";

const LIMITS: Limits = Limits {
    lookup: Duration::from_secs(20),
    query: Duration::from_secs(20),
    grace: Duration::from_millis(200),
};

/// A directory with fake clients, which append their arguments, working
/// directory and chosen environment to `log`.
struct Fakes {
    dir: tempfile::TempDir,
}

impl Fakes {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("temp dir"),
        }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Install `name`, answering a login lookup with `lookup` and a query with
    /// `query` (shell commands).
    fn client(self, name: &str, lookup: &str, query: &str) -> Self {
        let script = format!(
            "#!/bin/sh\n\
             {{ printf '%s' {name}; for a in \"$@\"; do printf '|%s' \"$a\"; done; echo; \
             echo \"cwd=$PWD token=${{GITLAB_TOKEN-unset}} path=$PATH\"; }} >> '{log}'\n\
             case \"$1\" in auth|config) {lookup};; *) {query};; esac\n",
            log = self.at("log").display()
        );
        let path = self.at(name);
        std::fs::write(&path, script).expect("write fake client");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("make it executable");
        self
    }

    /// A `gh` that is logged in and prints `reply`.
    fn gh(self, reply: &str) -> Self {
        std::fs::write(self.at("reply"), reply).expect("write reply");
        let query = format!("cat '{}'", self.at("reply").display());
        self.client("gh", "echo secret", &query)
    }

    fn glab(self, lookup: &str) -> Self {
        std::fs::write(self.at("reply"), GITLAB_RUNNING).expect("write reply");
        let query = format!("cat '{}'", self.at("reply").display());
        self.client("glab", lookup, &query)
    }

    fn source(&self, vars: &[(&str, &str)], limits: Limits) -> CliSource {
        let path = std::env::join_paths([self.dir.path(), "/usr/bin".as_ref(), "/bin".as_ref()])
            .expect("PATH");
        CliSource::with_env(
            &|name| {
                if name == "PATH" {
                    return Some(path.clone());
                }
                vars.iter()
                    .find(|(var, _)| *var == name)
                    .map(|(_, value)| OsString::from(value))
            },
            limits,
        )
    }

    fn ask(&self, url: &str, hosts: &[&str]) -> Result<Option<CiState>, QueryError> {
        ask(&self.source(&[], LIMITS), url, hosts)
    }

    /// What the clients logged.
    fn log(&self) -> String {
        std::fs::read_to_string(self.at("log")).unwrap_or_default()
    }

    /// Whether a query, not only a login lookup, was started.
    fn queried(&self) -> bool {
        self.log().contains("|api|")
    }
}

fn commit() -> CommitId {
    CommitId::parse(&"a".repeat(40)).expect("commit id")
}

fn ask(source: &CliSource, url: &str, hosts: &[&str]) -> Result<Option<CiState>, QueryError> {
    let entries: Vec<CiHost> = hosts
        .iter()
        .map(|entry| entry.parse().expect("ci_hosts entry"))
        .collect();
    source.ask(url, &commit(), &entries)
}

#[test]
fn github_is_asked_with_plain_arguments_outside_the_repository() {
    let fakes = Fakes::new().gh(GITHUB_PASSED);
    assert_eq!(fakes.ask(GITHUB_URL, &[]), Ok(Some(CiState::Passed)));
    let log = fakes.log();
    assert!(
        log.contains("gh|auth|token|--no-refresh|--hostname=github.com\n"),
        "the lookup must not renew the login: {log}"
    );
    for part in [
        "gh|api|graphql|--hostname=github.com|-f|query=query(",
        "|-f|owner=owner|-f|name=name|-f|oid=aaaa",
        "cwd=/ ",
    ] {
        assert!(log.contains(part), "missing {part:?} in {log}");
    }
}

#[test]
fn a_listed_gitlab_server_is_asked_about_a_nested_project() {
    let fakes = Fakes::new().glab("echo secret");
    assert_eq!(
        fakes.ask(
            "https://git.example.com/group/sub/name.git",
            &["git.example.com=gitlab"]
        ),
        Ok(Some(CiState::Running))
    );
    let log = fakes.log();
    for part in [
        "glab|config|get|token|--host=git.example.com\n",
        "glab|api|graphql|--hostname=git.example.com|-f|query=query(",
        "|-f|path=group/sub/name|-f|sha=aaaa",
        "cwd=/ ",
    ] {
        assert!(log.contains(part), "missing {part:?} in {log}");
    }
}

#[test]
fn a_host_without_a_login_gets_no_request() {
    let gh = Fakes::new().client("gh", "exit 1", "echo queried");
    assert_eq!(gh.ask(GITHUB_URL, &[]), Ok(None));
    assert!(!gh.queried(), "{}", gh.log());

    let glab = Fakes::new().glab("exit 0");
    assert_eq!(glab.ask("git@gitlab.com:owner/name.git", &[]), Ok(None));
    assert!(!glab.queried(), "{}", glab.log());
}

#[test]
fn an_unlisted_or_malformed_remote_starts_no_client() {
    let fakes = Fakes::new().gh(GITHUB_PASSED).glab("echo secret");
    for url in [
        "git@gitlab.example.com:owner/name.git",
        "https://evil.example/owner/name.git",
        "https://github.com/owner/--hostname=evil.example",
        "https://github.com/group/sub/name.git",
        "/srv/git/name.git",
    ] {
        assert_eq!(
            fakes.ask(url, &["git.example.com=gitlab"]),
            Ok(None),
            "{url}"
        );
    }
    assert_eq!(fakes.log(), "");
}

#[test]
fn a_missing_client_shows_nothing() {
    assert_eq!(Fakes::new().ask("git@gitlab.com:a/b.git", &[]), Ok(None));
}

#[test]
fn relative_path_entries_are_neither_searched_nor_passed_on() {
    let fakes = Fakes::new().gh(GITHUB_PASSED);
    let absolute = fakes.dir.path().display().to_string();
    let source = |path: String| {
        CliSource::with_env(
            &move |name| (name == "PATH").then(|| OsString::from(&path)),
            LIMITS,
        )
    };
    let up = "../".repeat(40);
    let relative = format!("{up}{}", absolute.trim_start_matches('/'));
    assert_eq!(ask(&source(relative.clone()), GITHUB_URL, &[]), Ok(None));
    assert_eq!(fakes.log(), "", "only reachable through a relative entry");

    let mixed = source(format!("{relative}::.:{absolute}:/usr/bin:/bin"));
    assert_eq!(ask(&mixed, GITHUB_URL, &[]), Ok(Some(CiState::Passed)));
    let log = fakes.log();
    assert!(
        log.contains(&format!("path={absolute}:/usr/bin:/bin\n")),
        "{log}"
    );
}

#[test]
fn a_gh_without_no_refresh_is_asked_again_without_it() {
    let lookup =
        "case \"$*\" in *--no-refresh*) echo 'unknown flag: --no-refresh' >&2; exit 1;; esac";
    let fakes = Fakes::new().gh(GITHUB_PASSED);
    let query = format!("cat '{}'", fakes.at("reply").display());
    let old = fakes.client("gh", lookup, &query);
    assert_eq!(old.ask(GITHUB_URL, &[]), Ok(Some(CiState::Passed)));
    assert!(old.log().contains("gh|auth|token|--hostname=github.com\n"));
}

/// A `GITLAB_TOKEN` belongs to one server, and must not go to another.
#[test]
fn a_gitlab_token_from_the_environment_goes_to_its_own_server_only() {
    let own = [
        ("GITLAB_TOKEN", "t"),
        ("GITLAB_HOST", "https://git.example.com"),
    ];
    let hosts = ["git.example.com=gitlab"];
    let fakes = Fakes::new().glab("exit 0");
    let source = fakes.source(&own, LIMITS);

    let listed = ask(&source, "git@git.example.com:a/b.git", &hosts);
    assert_eq!(listed, Ok(Some(CiState::Running)), "no stored login needed");
    let before = fakes.log();
    assert_eq!(ask(&source, "git@gitlab.com:a/b.git", &hosts), Ok(None));
    let after = fakes.log();
    let added = after.strip_prefix(&before).expect("appended");
    assert!(added.contains("token=unset"), "{added}");
    assert!(!added.contains("|api|"), "{added}");
}

#[test]
fn a_failing_or_garbled_client_is_an_error_not_a_state() {
    let failing = Fakes::new().client("gh", "exit 0", "echo '{\"data\":null}'; exit 1");
    assert_eq!(failing.ask(GITHUB_URL, &[]), Err(QueryError::Refused));
    let garbled = Fakes::new().client("gh", "exit 0", "echo '<html>'");
    assert_eq!(garbled.ask(GITHUB_URL, &[]), Err(QueryError::Unreadable));
}

/// Whether the process whose id `file` holds is gone, waiting briefly for it.
fn is_gone(file: &std::path::Path) -> bool {
    let pid = std::fs::read_to_string(file).expect("the client ran");
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if !crate::ipc::ClientDirectory::is_client_alive(pid.trim().parse().expect("pid")) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn a_hung_client_is_killed_even_if_it_ignores_sigterm() {
    let fakes = Fakes::new();
    let pid = fakes.at("pid");
    let script = format!("trap '' TERM; echo $$ > '{}'; sleep 60", pid.display());
    let hung = fakes.client("gh", "exit 0", &script);
    let limits = Limits {
        query: Duration::from_secs(1),
        ..LIMITS
    };
    let asked = ask(&hung.source(&[], limits), GITHUB_URL, &[]);
    assert_eq!(asked, Err(QueryError::TimedOut));
    assert!(is_gone(&pid), "the client outlived its timeout");
}

/// `gh` ignores `SIGTERM` while it renews a login; killing it then would log
/// the user out.
#[test]
fn a_client_holding_sigterm_off_may_finish_within_the_grace() {
    let fakes = Fakes::new();
    let done = fakes.at("done");
    let renew = format!("trap '' TERM; sleep 2; echo saved > '{}'", done.display());
    let busy = fakes.client("gh", "exit 0", &renew);
    let limits = Limits {
        query: Duration::from_secs(1),
        grace: Duration::from_secs(20),
        ..LIMITS
    };
    let asked = ask(&busy.source(&[], limits), GITHUB_URL, &[]);
    assert_eq!(asked, Err(QueryError::TimedOut));
    assert!(done.exists(), "the client was cut short");
}

#[test]
fn upstream_answers_when_the_tracked_remote_has_nothing() {
    let urls = ["fork".to_owned(), "base".to_owned()];
    let answer = |fork, base| {
        let mut asked = Vec::new();
        let state = first_state(&urls, |url| {
            asked.push(url.to_owned());
            if url == "fork" { fork } else { base }
        });
        (state, asked.len())
    };
    let (passed, failed) = (Ok(Some(CiState::Passed)), Ok(Some(CiState::Failed)));
    let refused = Err(QueryError::Refused);
    assert_eq!(
        answer(passed, failed),
        (passed, 1),
        "the fork's own result wins"
    );
    assert_eq!(answer(Ok(None), failed), (failed, 2));
    assert_eq!(answer(refused, failed), (failed, 2));
    assert_eq!(answer(refused, Ok(None)), (refused, 2));
    assert_eq!(answer(Ok(None), Ok(None)), (Ok(None), 2));
}
