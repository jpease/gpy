//! CI state of the checked-out commit, for the git segment's `$ci` (ADR-0013).
//!
//! The agent asks `GitHub` through `gh` and `GitLab` through `glab`, in the
//! background and only for repositories a shell is in. A provider is a host, a
//! repository and a commit in, a [`CiState`] or nothing out ([`cli`],
//! [`reply`]); [`board`] holds the results and says when to ask again, and
//! [`poller`] runs the queries and publishes what changed. No prompt or IPC
//! request waits for any of it.

pub(crate) mod board;
pub(crate) mod cli;
pub(crate) mod poller;
pub(crate) mod remote;
pub(crate) mod reply;

/// What CI says about a commit. Ordered by what wins when checks disagree:
/// the greatest state is the commit's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CiState {
    /// CI finished and nothing needs attention.
    Passed,
    /// Nothing failed, but something needs a look.
    Warnings,
    /// Checks are queued or in progress.
    Running,
    /// At least one check failed.
    Failed,
}

/// Why a CI query gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum QueryError {
    /// `git` could not name the repository's remotes.
    #[error("cannot read the repository's remotes")]
    Remotes,
    /// The client could not be started or read.
    #[error("cannot run the client")]
    Spawn,
    /// The client was still running at its timeout and was stopped.
    #[error("timed out")]
    TimedOut,
    /// The client reported a failure: offline, refused or rate-limited.
    #[error("the client exited with an error")]
    Refused,
    /// The reply was not one this version understands.
    #[error("unexpected reply")]
    Unreadable,
}
