//! The version probes that ran into an agentless prompt's budget. Each
//! `gpy prompt` is a new process, so without this a hung tool would cost
//! every prompt the whole budget. Kept in the shell's session state, for as
//! long as the agent leaves a failed probe alone ([`FAILURE_TTL`]).

use super::link::is_recent;
use crate::language::version::FAILURE_TTL;
use serde::{Deserialize, Serialize};

/// The probes of one shell that overran, newest last.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct SlowProbes(Vec<SlowProbe>);

/// A probe is one language's in one project under one virtualenv: another
/// project or environment may run another tool.
#[derive(Debug, Serialize, Deserialize)]
struct SlowProbe {
    /// The project root's cache key.
    project: String,
    /// The label of the reader's `LangScope`.
    scope: String,
    language: String,
    /// Epoch seconds of the overrun.
    at: u64,
}

impl SlowProbe {
    fn holds(&self, now: u64) -> bool {
        is_recent(self.at.into(), now.into(), FAILURE_TTL.as_secs().into())
    }
}

impl SlowProbes {
    /// The languages not to probe at `now` in `project` under `scope`.
    pub(super) fn recent(&self, project: &str, scope: &str, now: u64) -> Vec<String> {
        self.0
            .iter()
            .filter(|probe| probe.project == project && probe.scope == scope && probe.holds(now))
            .map(|probe| probe.language.clone())
            .collect()
    }

    /// Record that the probes of `languages` overran at `now`, and drop the
    /// records that no longer hold.
    pub(super) fn note<'a>(
        &mut self,
        project: &str,
        scope: &str,
        languages: impl Iterator<Item = &'a str>,
        now: u64,
    ) {
        self.0.retain(|probe| probe.holds(now));
        self.0.extend(languages.map(|language| SlowProbe {
            project: project.to_owned(),
            scope: scope.to_owned(),
            language: language.to_owned(),
            at: now,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::SlowProbes;

    /// A record holds for the window in its own project and environment; one
    /// from the future (the clock stepped back) does not hold at all.
    #[test]
    fn a_slow_probe_is_left_out_for_one_window_where_it_overran() {
        const NONE: [String; 0] = [];
        let mut probes = SlowProbes::default();
        probes.note("app", "", ["node"].into_iter(), 1_000);

        assert_eq!(probes.recent("app", "", 1_000), ["node"]);
        assert_eq!(probes.recent("app", "", 1_059), ["node"]);
        assert_eq!(probes.recent("app", "", 1_060), NONE);
        assert_eq!(probes.recent("app", "", 999), NONE, "from the future");
        assert_eq!(probes.recent("other", "", 1_000), NONE);
        assert_eq!(probes.recent("app", "venv", 1_000), NONE);

        probes.note("app", "", ["go"].into_iter(), 1_100);
        assert_eq!(probes.0.len(), 1, "an old record is dropped");
    }
}
