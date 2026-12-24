//! Doctor checks that the shell integrations are wired to files that exist and
//! to the `gpy-agent` the shells will actually run.

use super::setup::{InstalledIntegration, SHELLS};
use super::utils::find_in_path;
use crate::commands::output;
use crate::shell::Shell;
use std::path::Path;
use std::process::Command;

/// Check each shell. One whose rc file holds the GPY block must have it
/// complete, the file it sources must exist, and the scripts must have been
/// written by this `gpy`; any other shell is reported as not set up, with
/// whether it is installed. Returns `false` when a shell would fail to load GPY. An older version
/// stamp only warns, since those scripts still work against the same protocol.
pub(super) fn check_shell_integrations(installed: &[InstalledIntegration]) -> bool {
    let mut healthy = true;
    for shell in SHELLS {
        let name = shell.to_string();
        let mut letters = name.chars();
        let title: String = letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        });
        output::step(format_args!("{title} integration"));
        let Some(integration) = installed.iter().find(|found| found.shell == shell) else {
            if find_in_path(&name).is_some() {
                output::info(format_args!(
                    "Not set up; run `gpy setup --shell {shell}` to use GPY in {shell}"
                ));
            } else {
                output::info(format_args!("Not set up ({shell} is not installed)"));
            }
            continue;
        };
        if integration.incomplete {
            output::fail(format_args!(
                "The GPY block in {} is incomplete, so {shell} does not load GPY",
                integration.rc.display()
            ));
            output::detail(format_args!(
                "Remediation: delete the lines from '# >>> gpy-init >>>' on that GPY added to {}, then run `gpy setup --shell {shell}`.",
                integration.rc.display()
            ));
            healthy = false;
            continue;
        }
        if let Some(entry) = integration
            .entry
            .as_deref()
            .filter(|entry| !entry.is_file())
        {
            output::fail(format_args!(
                "{} sources {}, which does not exist",
                integration.rc.display(),
                entry.display()
            ));
            if integration.edited {
                advise_replacing_block(&integration.rc, shell);
            } else {
                output::detail(format_args!(
                    "Remediation: run `gpy setup --shell {shell}` to install the scripts and update the block."
                ));
            }
            healthy = false;
            continue;
        }
        match integration.version.as_deref() {
            Some(version) if version == crate::VERSION => {
                output::ok(format_args!("{version} ({})", integration.dir.display()));
            }
            found => {
                let from = found.map_or_else(
                    || "an older gpy".to_owned(),
                    |version| format!("gpy {version}"),
                );
                output::warn(format_args!(
                    "installed by {from}, but this is gpy {} ({})",
                    crate::VERSION,
                    integration.dir.display()
                ));
                // Setup reinstalls its own tree whatever the block says, but
                // reaches no other tree through an edited block.
                if integration.edited && !same_file(&integration.dir, &integration.setup_dir) {
                    advise_replacing_block(&integration.rc, shell);
                } else {
                    output::detail(format_args!(
                        "Remediation: run `gpy setup --shell {shell}` to install the current scripts."
                    ));
                }
            }
        }
    }
    healthy
}

/// The remediation when only a new block helps and setup will not write it over
/// the user's edited one.
fn advise_replacing_block(rc: &Path, shell: Shell) {
    output::detail(format_args!(
        "Remediation: `gpy setup` leaves an edited block alone, so delete the lines from '# >>> gpy-init >>>' to '# <<< gpy-init <<<' in {}, then run `gpy setup --shell {shell}`.",
        rc.display()
    ));
}

/// Report, under the open check, when the `gpy-agent` the shell scripts run
/// (the first one in `PATH`) is missing or is not the binary `used`, whose
/// `--version` output is `used_version`. Only ever warns.
pub(super) fn check_path_agent(used: &Path, used_version: &[u8]) {
    let Some(on_path) = find_in_path("gpy-agent") else {
        output::finding("No gpy-agent in PATH, which is where the shell scripts look for it");
        output::detail(
            "Remediation: put the directory holding gpy-agent on your PATH, or the shells fall back to slower paths.",
        );
        return;
    };
    if same_file(&on_path, used) {
        return;
    }
    let ours = String::from_utf8_lossy(used_version).trim().to_owned();
    match Command::new(&on_path).arg("--version").output() {
        Ok(probe) if probe.status.success() => {
            let theirs = String::from_utf8_lossy(&probe.stdout).trim().to_owned();
            if theirs != ours {
                output::finding(format_args!(
                    "The gpy-agent your shells run ({}) reports '{theirs}', but gpy uses {} ('{ours}')",
                    on_path.display(),
                    used.display()
                ));
                output::detail(
                    "Remediation: remove the stale gpy-agent, or put the directory of the current one first in PATH.",
                );
            }
        }
        _ => {
            output::finding(format_args!(
                "The gpy-agent your shells run ({}) fails `--version`",
                on_path.display()
            ));
            output::detail(
                "Remediation: reinstall gpy-agent, or put the directory of a working one first in PATH.",
            );
        }
    }
}

/// Whether both paths name the same file once symlinks are resolved.
fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(first), Ok(second)) => first == second,
        _ => left == right,
    }
}
