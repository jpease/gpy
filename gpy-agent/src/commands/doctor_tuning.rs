//! The `gpy doctor` "Agent tuning" and "Prompt environment" sections: the
//! effective value of every `GPY_*` variable the agent and `gpy prompt`
//! read, and where it came from.

use crate::commands::output::{self, Status};
use crate::env_config::{AGENT_ENV_VARS, EnvVar, PROMPT_ENV_VARS, Source};

/// Print the [`AGENT_ENV_VARS`] entries that are set or ignored, and how many
/// are at their default; `verbose` prints every entry. An ignored value is a
/// warning; it never fails `doctor`.
pub(super) fn print_agent_tuning(verbose: bool) {
    output::section("Agent tuning");
    output::detail(
        "Values from this shell's environment; a running agent keeps the values it started with.",
    );
    print_vars(AGENT_ENV_VARS, verbose);
}

/// Print the [`PROMPT_ENV_VARS`] entries, as [`print_agent_tuning`].
pub(super) fn print_prompt_environment(verbose: bool) {
    output::section("Prompt environment");
    output::detail(
        "Values from this shell's environment; `gpy prompt` reads them on every prompt.",
    );
    print_vars(PROMPT_ENV_VARS, verbose);
}

fn print_vars(vars: &[&EnvVar], verbose: bool) {
    let mut at_default = 0_usize;
    for var in vars {
        let (value, source) = var.effective();
        match source {
            Source::Env => output::detail(format_args!("{} = {value} (env)", var.name)),
            Source::Default if verbose => output::detail(output::style(
                output::Style::Dim,
                &format!("{} = {value} (default)", var.name),
            )),
            Source::Default => at_default = at_default.saturating_add(1),
            Source::Ignored { raw, expected } => output::detail_status(
                1,
                Status::Warn,
                format_args!(
                    "{} = {value} (default; ignored \"{raw}\": expected {expected})",
                    var.name
                ),
            ),
        }
    }
    if at_default > 0 {
        output::detail(format_args!(
            "{at_default} at default (`gpy doctor --verbose` lists them)"
        ));
    }
}
