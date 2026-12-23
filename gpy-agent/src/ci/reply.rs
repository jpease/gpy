//! The `GraphQL` queries and what their replies mean.
//!
//! A state GPY does not know makes the reply unreadable rather than passed.

use super::{CiState, QueryError};
use serde::Deserialize;

/// `GitHub`: how many checks and commit statuses of a commit are in each state.
/// Counts, not the checks themselves, so one request covers any number.
pub(super) const GITHUB_QUERY: &str = "query($owner:String!,$name:String!,$oid:GitObjectID!){\
repository(owner:$owner,name:$name){object(oid:$oid){... on Commit{statusCheckRollup{\
contexts(first:1){checkRunCountsByState{state count}statusContextCountsByState{state count}}}}}}}";

/// `GitLab`: the latest pipeline of a commit.
pub(super) const GITLAB_QUERY: &str = "query($path:ID!,$sha:String!){project(fullPath:$path){\
pipelines(sha:$sha,first:1){nodes{status warnings}}}}";

/// A `GraphQL` reply's envelope.
#[derive(Deserialize)]
struct Reply<T> {
    data: T,
}

#[derive(Deserialize)]
struct GitHubData {
    repository: Option<Repository>,
}

#[derive(Deserialize)]
struct Repository {
    object: Option<Commit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Contexts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    check_run_counts_by_state: Vec<StateCount>,
    status_context_counts_by_state: Vec<StateCount>,
}

#[derive(Deserialize)]
struct StateCount {
    state: String,
    count: u64,
}

#[derive(Deserialize)]
struct GitLabData {
    project: Option<Project>,
}

#[derive(Deserialize)]
struct Project {
    pipelines: Pipelines,
}

#[derive(Deserialize)]
struct Pipelines {
    nodes: Vec<Pipeline>,
}

#[derive(Deserialize)]
struct Pipeline {
    status: String,
    warnings: bool,
}

/// The `data` of a `GraphQL` `reply`.
///
/// # Errors
/// [`QueryError::Unreadable`] for a reply of another shape.
fn parse<T: serde::de::DeserializeOwned>(reply: &[u8]) -> Result<T, QueryError> {
    serde_json::from_slice::<Reply<T>>(reply)
        .map(|envelope| envelope.data)
        .map_err(|_error| QueryError::Unreadable)
}

/// The commit's state in a [`GITHUB_QUERY`] reply; `None` when it has no
/// checks, or only skipped ones.
///
/// # Errors
/// [`QueryError::Unreadable`] for a reply of another shape or an unknown state.
pub(super) fn github_state(reply: &[u8]) -> Result<Option<CiState>, QueryError> {
    let contexts = parse::<GitHubData>(reply)?
        .repository
        .and_then(|repository| repository.object)
        .and_then(|commit| commit.status_check_rollup)
        .map(|rollup| rollup.contexts);
    let Some(counts) = contexts else {
        return Ok(None);
    };
    let checks = counts
        .check_run_counts_by_state
        .iter()
        .filter(|entry| entry.count > 0)
        .map(|entry| check_run_state(&entry.state));
    let statuses = counts
        .status_context_counts_by_state
        .iter()
        .filter(|entry| entry.count > 0)
        .map(|entry| commit_status_state(&entry.state));
    checks
        .chain(statuses)
        .try_fold(None, |worst, state| Ok(worst.max(state?)))
}

/// What one check run in `state` means; a skipped one means nothing.
///
/// # Errors
/// [`QueryError::Unreadable`] for an unknown state.
fn check_run_state(state: &str) -> Result<Option<CiState>, QueryError> {
    Ok(Some(match state {
        "FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" => CiState::Failed,
        "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" => CiState::Running,
        "CANCELLED" | "ACTION_REQUIRED" | "NEUTRAL" | "STALE" => CiState::Warnings,
        "SUCCESS" => CiState::Passed,
        "SKIPPED" => return Ok(None),
        _ => return Err(QueryError::Unreadable),
    }))
}

/// What one commit status in `state` means.
///
/// # Errors
/// [`QueryError::Unreadable`] for an unknown state.
fn commit_status_state(state: &str) -> Result<Option<CiState>, QueryError> {
    Ok(Some(match state {
        "FAILURE" | "ERROR" => CiState::Failed,
        "PENDING" | "EXPECTED" => CiState::Running,
        "SUCCESS" => CiState::Passed,
        _ => return Err(QueryError::Unreadable),
    }))
}

/// The commit's state in a [`GITLAB_QUERY`] reply; `None` when it has no
/// pipeline, or a skipped one.
///
/// # Errors
/// [`QueryError::Unreadable`] for a reply of another shape or an unknown state.
pub(super) fn gitlab_state(reply: &[u8]) -> Result<Option<CiState>, QueryError> {
    let latest = parse::<GitLabData>(reply)?
        .project
        .and_then(|project| project.pipelines.nodes.into_iter().next());
    let Some(pipeline) = latest else {
        return Ok(None);
    };
    Ok(Some(match pipeline.status.as_str() {
        "FAILED" => CiState::Failed,
        "CREATED"
        | "WAITING_FOR_RESOURCE"
        | "PREPARING"
        | "WAITING_FOR_CALLBACK"
        | "PENDING"
        | "RUNNING"
        | "SCHEDULED"
        | "CANCELING" => CiState::Running,
        "CANCELED" | "MANUAL" => CiState::Warnings,
        "SUCCESS" if pipeline.warnings => CiState::Warnings,
        "SUCCESS" => CiState::Passed,
        "SKIPPED" => return Ok(None),
        _ => return Err(QueryError::Unreadable),
    }))
}

#[cfg(test)]
mod tests {
    use super::{github_state, gitlab_state};
    use crate::ci::CiState::{Failed, Passed, Running, Warnings};
    use crate::ci::{CiState, QueryError};
    use serde_json::Value;

    /// A recorded reply for a commit with 22 passed and 3 skipped checks.
    const GITHUB: &str = include_str!("../../tests/fixtures/ci/github_rollup.json");
    /// A recorded reply for a commit whose pipeline is running.
    const GITLAB: &str = include_str!("../../tests/fixtures/ci/gitlab_pipeline.json");

    /// The recorded `GitHub` reply with exactly `checks` and `statuses` counted.
    fn github(checks: &[&str], statuses: &[&str]) -> Result<Option<CiState>, QueryError> {
        let mut reply: Value = serde_json::from_str(GITHUB).expect("recorded reply");
        let contexts = reply
            .pointer_mut("/data/repository/object/statusCheckRollup/contexts")
            .expect("contexts");
        for (field, counted) in [
            ("checkRunCountsByState", checks),
            ("statusContextCountsByState", statuses),
        ] {
            let counts = contexts[field].as_array_mut().expect("counts");
            for entry in counts.iter_mut() {
                entry["count"] = 0_u32.into();
            }
            for state in counted {
                match counts.iter_mut().find(|entry| entry["state"] == *state) {
                    Some(entry) => entry["count"] = 1_u32.into(),
                    None => counts.push(serde_json::json!({"state": state, "count": 1_u32})),
                }
            }
        }
        github_state(reply.to_string().as_bytes())
    }

    fn gitlab(status: &str, warnings: bool) -> Result<Option<CiState>, QueryError> {
        let mut reply: Value = serde_json::from_str(GITLAB).expect("recorded reply");
        let node = reply
            .pointer_mut("/data/project/pipelines/nodes/0")
            .expect("pipeline");
        node["status"] = status.into();
        node["warnings"] = warnings.into();
        gitlab_state(reply.to_string().as_bytes())
    }

    #[test]
    fn recorded_replies_read_as_recorded() {
        assert_eq!(github_state(GITHUB.as_bytes()), Ok(Some(Passed)));
        assert_eq!(gitlab_state(GITLAB.as_bytes()), Ok(Some(Running)));
    }

    #[test]
    fn github_check_runs_map_to_states() {
        for (check, expected) in [
            ("FAILURE", Some(Failed)),
            ("TIMED_OUT", Some(Failed)),
            ("STARTUP_FAILURE", Some(Failed)),
            ("QUEUED", Some(Running)),
            ("IN_PROGRESS", Some(Running)),
            ("PENDING", Some(Running)),
            ("WAITING", Some(Running)),
            ("CANCELLED", Some(Warnings)),
            ("ACTION_REQUIRED", Some(Warnings)),
            ("NEUTRAL", Some(Warnings)),
            ("STALE", Some(Warnings)),
            ("SUCCESS", Some(Passed)),
            ("SKIPPED", None),
        ] {
            assert_eq!(github(&[check], &[]), Ok(expected), "{check}");
        }
    }

    #[test]
    fn github_commit_statuses_map_to_states() {
        for (status, expected) in [
            ("FAILURE", Failed),
            ("ERROR", Failed),
            ("PENDING", Running),
            ("EXPECTED", Running),
            ("SUCCESS", Passed),
        ] {
            assert_eq!(github(&[], &[status]), Ok(Some(expected)), "{status}");
        }
    }

    #[test]
    fn failed_wins_over_running_then_warnings_then_passed() {
        let all = ["SUCCESS", "SKIPPED", "NEUTRAL", "QUEUED", "FAILURE"];
        assert_eq!(github(&all, &[]), Ok(Some(Failed)));
        assert_eq!(github(&all[..4], &[]), Ok(Some(Running)));
        assert_eq!(github(&all[..3], &[]), Ok(Some(Warnings)));
        assert_eq!(github(&all[..2], &[]), Ok(Some(Passed)));
        assert_eq!(github(&["SUCCESS"], &["ERROR"]), Ok(Some(Failed)));
    }

    #[test]
    fn gitlab_pipelines_map_to_states() {
        for (status, warnings, expected) in [
            ("FAILED", false, Some(Failed)),
            ("CREATED", false, Some(Running)),
            ("WAITING_FOR_RESOURCE", false, Some(Running)),
            ("PREPARING", false, Some(Running)),
            ("WAITING_FOR_CALLBACK", false, Some(Running)),
            ("PENDING", false, Some(Running)),
            ("RUNNING", false, Some(Running)),
            ("SCHEDULED", false, Some(Running)),
            ("CANCELING", false, Some(Running)),
            ("SUCCESS", true, Some(Warnings)),
            ("CANCELED", false, Some(Warnings)),
            ("MANUAL", false, Some(Warnings)),
            ("SUCCESS", false, Some(Passed)),
            ("SKIPPED", false, None),
        ] {
            assert_eq!(gitlab(status, warnings), Ok(expected), "{status}");
        }
    }

    #[test]
    fn a_commit_without_ci_has_no_state() {
        for reply in [
            r#"{"data":{"repository":null}}"#,
            r#"{"data":{"repository":{"object":null}}}"#,
            r#"{"data":{"repository":{"object":{}}}}"#,
            r#"{"data":{"repository":{"object":{"statusCheckRollup":null}}}}"#,
        ] {
            assert_eq!(github_state(reply.as_bytes()), Ok(None), "{reply}");
        }
        for reply in [
            r#"{"data":{"project":null}}"#,
            r#"{"data":{"project":{"pipelines":{"nodes":[]}}}}"#,
        ] {
            assert_eq!(gitlab_state(reply.as_bytes()), Ok(None), "{reply}");
        }
    }

    #[test]
    fn unknown_states_and_other_shapes_are_unreadable() {
        assert_eq!(github(&["BRAND_NEW"], &[]), Err(QueryError::Unreadable));
        assert_eq!(gitlab("BRAND_NEW", false), Err(QueryError::Unreadable));
        for reply in ["", "<html>", "[]", r#"{"message":"Bad credentials"}"#] {
            assert_eq!(github_state(reply.as_bytes()), Err(QueryError::Unreadable));
            assert_eq!(gitlab_state(reply.as_bytes()), Err(QueryError::Unreadable));
        }
    }
}
