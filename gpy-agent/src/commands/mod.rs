//! Command implementations for the GPY CLI.

#![warn(
    clippy::print_stdout,
    reason = "command output goes through `commands::output`"
)]

/// What the `gpy-agent` lifecycle commands print and return.
pub mod agent_report;
mod backup_stamp;
/// Hidden `gpy __complete <kind>` command used by shell completion glue.
pub mod complete;
/// Configuration management commands.
pub mod config;
/// Debugging tools and diagnostics.
pub mod debug;
/// `gpy debug paths` — the Rust half of the cross-shell path parity contract.
pub mod debug_paths;
/// System health checks.
pub mod doctor;
mod doctor_agent;
mod doctor_bundled;
mod doctor_ci;
mod doctor_integration;
mod doctor_themes;
mod doctor_tuning;
/// Lifecycle exit codes and the `--help` text that lists them.
pub mod exit_codes;
/// Icon-style bootstrap run by `gpy setup`.
pub mod init;
mod install_target;
/// Agent lifecycle management (start/stop/restart).
pub mod lifecycle;
/// Pass/fail/warn markers for CLI status lines.
pub mod output;
/// Palette management commands.
pub mod palette;
/// Plugin discovery and validation commands.
pub mod plugin;
/// `gpy plugin install` and `gpy plugin remove`.
pub mod plugin_install;
/// Theme files shipped in a plugin's `themes/` directory, for `gpy plugin validate`.
mod plugin_themes;
/// The `gpy-init` rc-file block shared by the setup steps.
mod rc_block;
/// Static checks of script segment files for `gpy plugin validate`.
mod script_lint;
/// Timed trial run of a script segment for `gpy doctor`.
mod script_run;
/// Prompt segment management.
pub mod segments;
/// `gpy setup` — install and wire the per-shell scripts.
pub mod setup;
/// `gpy setup` Bash steps: the `.bashrc` block and the login-file loader.
mod setup_bash;
/// `gpy setup` Fish steps: prompt link and old loader.
mod setup_fish;
/// `gpy setup` step that stages and swaps in the installed shell trees.
mod setup_install;
/// Old-layout directories `gpy setup` finds, and which are safe to delete.
mod setup_leftovers;
/// `gpy setup --refresh-stale`: reinstall trees an upgrade left behind.
mod setup_refresh;
/// `gpy setup` step that retires unedited copies of builtin themes.
mod setup_themes;
/// What each shell's rc block sources, and when `gpy setup` repoints it.
mod setup_wiring;
/// Theme management commands.
pub mod theme;
/// `gpy theme import` (starship.toml converter).
pub mod theme_import;
/// `gpy theme migrate`: rewrite keys removed by breaking changes.
pub mod theme_migrate;
/// Versioned rewrite rules for `gpy theme migrate`.
mod theme_migrate_rules;
/// `gpy theme diff` and `gpy theme reset` for user copies of builtin themes.
pub mod theme_override;
/// `gpy theme rebase`: rewrite a modified full copy as an overlay.
pub mod theme_rebase;
/// `gpy theme new` and `gpy theme save`: write overlays, or full copies with `--full`.
pub mod theme_write;
/// Unified line diff for `gpy theme diff`.
mod unified_diff;
/// `gpy uninstall` — remove what `gpy setup` and the installers create.
pub mod uninstall;
/// Shared utility functions for commands.
pub mod utils;
/// Shared resolve/validate/report plumbing for theme and palette validation.
pub mod validation;
