//! `gpy start|stop|restart|status`, delegated to the `gpy-agent` binary. The
//! wrappers pass `gpy-agent`'s exit code through unchanged (see
//! [`super::exit_codes`]).

use super::exit_codes::STATUS_UNKNOWN;
use super::utils::agent_binary;
use crate::agent::lifecycle::{AgentClient, StatusProbe};
use crate::error::CLI_FAILURE_EXIT_CODE;
use crate::paths::SocketPath;
use crate::{Error, Result};
use std::process::{Command, ExitCode};

/// The error for a `gpy-agent <subcommand>` that could not be run or read.
fn agent_error(subcommand: &str, failure: impl std::fmt::Display) -> Error {
    Error::process(format!("gpy-agent {subcommand}"), failure.to_string())
}

/// Run `gpy-agent <subcommand>` with inherited stdio, wait for it, and return
/// its exit code unchanged.
///
/// # Errors
/// Returns an error if `gpy-agent` cannot run or was killed by a signal.
fn run_agent_code(subcommand: &str) -> Result<u8> {
    let raw_code = Command::new(agent_binary())
        .arg(subcommand)
        .status()
        .map_err(|e| agent_error(subcommand, format_args!("could not run: {e}")))?
        .code()
        .ok_or_else(|| agent_error(subcommand, "was terminated by a signal"))?;
    Ok(u8::try_from(raw_code).unwrap_or(CLI_FAILURE_EXIT_CODE))
}

/// [`run_agent_code`] as a process exit code.
///
/// # Errors
/// Returns an error if `gpy-agent` cannot run or was killed by a signal.
fn run_agent(subcommand: &str) -> Result<ExitCode> {
    run_agent_code(subcommand).map(ExitCode::from)
}

/// Start the GPY agent daemon.
///
/// # Errors
/// Returns an error if `gpy-agent start` cannot run.
pub fn start() -> Result<ExitCode> {
    run_agent("start")
}

/// Stop the GPY agent daemon.
///
/// # Errors
/// Returns an error if `gpy-agent stop` cannot run.
pub fn stop() -> Result<ExitCode> {
    run_agent("stop")
}

/// Agents [`stop_agent_for_removal`] stops before it gives up.
const REMOVAL_STOPS_MAX: u32 = 3;

/// Run `gpy-agent stop` until no agent listens; `Ok(true)` when none does.
/// A successful stop leaves an agent that another shell started meanwhile
/// running, so each one is followed by a probe. On `Ok(false)` the reason is
/// already printed.
///
/// # Errors
/// Returns an error if `gpy-agent stop` cannot run while an agent listens, or
/// the socket path cannot be determined.
pub fn stop_agent_for_removal() -> Result<bool> {
    let none_listens = || -> Result<bool> {
        let client = AgentClient::new(&SocketPath::resolve(None)?)?;
        Ok(matches!(
            client.probe_status(),
            StatusProbe::NotListening(_)
        ))
    };
    for _ in 0..REMOVAL_STOPS_MAX {
        match run_agent_code("stop") {
            Ok(0) => {}
            Ok(_) => return Ok(false),
            // A missing `gpy-agent` matters only while an agent runs.
            Err(err) => return if none_listens()? { Ok(true) } else { Err(err) },
        }
        if none_listens()? {
            return Ok(true);
        }
    }
    eprintln!("Error: a new agent started after each stop; close your other shells first");
    Ok(false)
}

/// Restart the GPY agent daemon.
///
/// # Errors
/// Returns an error if `gpy-agent restart` cannot run.
pub fn restart() -> Result<ExitCode> {
    run_agent("restart")
}

/// Run `gpy-agent status`. A `gpy-agent` that cannot be run leaves the status
/// unknown: print the error and return [`STATUS_UNKNOWN`], so `status` never
/// reports a failure as 1.
pub fn status() -> ExitCode {
    run_agent("status").unwrap_or_else(|err| {
        eprintln!("Error: {}", crate::error::user_message(&err));
        ExitCode::from(STATUS_UNKNOWN)
    })
}
