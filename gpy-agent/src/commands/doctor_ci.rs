//! `gpy doctor`: a remote of this repository on a host CI status never asks.

use crate::ci::remote::Remote;
use crate::commands::output;
use crate::config::Config;
use crate::config::ci_hosts::provider_of;
use crate::git::native::remotes;
use std::path::Path;
use std::time::{Duration, Instant};

/// Warn when a remote the CI poller would ask about, in the repository holding
/// the current directory, is on a host without a provider. Reads the
/// repository's git configuration only: no network, no client.
pub(super) fn check_ci_hosts(config: &Config) {
    if !config.git.ci_enabled {
        return;
    }
    let Some(root) = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::git::find_repo_root(&cwd))
    else {
        return;
    };
    if !config.git_enabled_for(&root) {
        return;
    }
    let unlisted = unlisted_hosts(config, &root);
    if unlisted.is_empty() {
        return;
    }
    output::step("CI status");
    output::warn_fix(
        format_args!("no CI icon here: {} not listed", unlisted.join(", ")),
        "gpy config open",
    );
    for host in &unlisted {
        let entries: Vec<String> = config
            .git
            .ci_hosts
            .iter()
            .map(ToString::to_string)
            .chain([format!("{host}=gitlab")])
            .map(|entry| format!("\"{entry}\""))
            .collect();
        output::detail(format_args!(
            "If you trust {host}, set under [git]: ci_hosts = [{}]",
            entries.join(", ")
        ));
        output::detail(format_args!(
            "For GitHub Enterprise write \"{host}=github\" instead."
        ));
    }
}

/// Hosts, as the poller reads them from the remotes it asks, that have no
/// provider. Empty when git cannot answer.
fn unlisted_hosts(config: &Config, root: &Path) -> Vec<String> {
    let timeout = Duration::from_secs(config.git.timeout_seconds.get());
    let branch = Instant::now()
        .checked_add(timeout)
        .and_then(|deadline| remotes::checked_out_branch(root, deadline));
    let Ok(urls) = remotes::urls_to_ask(root, branch.as_deref(), timeout) else {
        return Vec::new();
    };
    let mut hosts: Vec<String> = Vec::new();
    for remote in urls.iter().filter_map(|url| Remote::parse(url)) {
        let host = remote.host.as_str();
        if provider_of(&remote.host, &config.git.ci_hosts).is_none()
            && !hosts.iter().any(|known| known == host)
        {
            hosts.push(host.to_owned());
        }
    }
    hosts
}
