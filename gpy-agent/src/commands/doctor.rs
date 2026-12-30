//! `gpy doctor`: agent, config, theme, segment, plugin and binary checks.

use super::doctor_agent::check_answering_agent;
use super::doctor_bundled::{is_uninstalled_bundled, uninstalled_bundled_remediation};
use super::doctor_ci::check_ci_hosts;
use super::doctor_integration::{check_path_agent, check_shell_integrations};
use super::doctor_themes::check_theme_overrides;
use super::doctor_tuning::{print_agent_tuning, print_prompt_environment};
use super::utils::agent_binary;
use crate::agent::lifecycle::{AgentClient, StatusProbe};
use crate::commands::output::{self, Status};
use crate::commands::validation::FailureKind;
use crate::config::loader::SwitchSource;
use crate::error::escape_controls;
use crate::plugin::discover_plugins;
use crate::{Error, Result, config};
use std::collections::{HashMap, HashSet};
use std::process::Command;

/// Command words that suggest a prompt segment spawns a slow process, with
/// the reason reported. `http` matches a URL scheme rather than a word.
const SLOW_PATTERN_HINTS: &[(&str, &str)] = &[
    ("curl", "network call"),
    ("wget", "network call"),
    ("http", "network call"),
    ("kubectl", "external tool invocation"),
    ("docker", "external tool invocation"),
    ("git", "subprocess git call"),
    ("python", "interpreter spawn"),
    ("python3", "interpreter spawn"),
    ("node", "interpreter spawn"),
];

/// Run diagnostics on the GPY installation and configuration.
///
/// # Errors
/// Returns an error if any critical health check fails.
#[optimize(size)]
pub fn run(verbose: bool) -> Result<()> {
    output::heading("GPY Doctor - System Health Report");
    output::collect_warnings();

    let mut all_ok = true;

    let loaded_config = config::loader::load_config();
    all_ok &= check_agent_status();
    output::blank();

    let discovery = discover_plugins();
    all_ok &= check_config_and_theme(&loaded_config, &discovery);
    check_theme_overrides(
        loaded_config.as_ref().ok().map(|cfg| cfg.ui.theme.as_str()),
        verbose,
    );
    if let Ok(cfg) = &loaded_config {
        check_ci_hosts(cfg);
    }
    output::blank();

    print_agent_tuning(verbose);
    output::blank();

    print_prompt_environment(verbose);
    output::blank();

    all_ok &= check_plugins(&discovery);
    output::blank();

    all_ok &= check_plugin_performance(&loaded_config, &discovery);
    output::blank();

    all_ok &= check_binaries();
    let installed = super::setup::installed_integrations();
    all_ok &= check_shell_integrations(&installed);

    output::blank();
    output::plain(output::style(output::Style::Bold, "Summary:"));
    let mut warnings = output::take_warnings();
    warnings.dedup();
    if all_ok {
        if warnings.is_empty() {
            output::ok("All checks passed.");
        } else {
            output::warn(format_args!(
                "No check failed; {}.",
                count_warnings(warnings.len())
            ));
        }
    } else {
        output::fail("Issues were found. Please review the remediation hints above.");
        if !warnings.is_empty() {
            output::plain(format_args!("Also {}.", count_warnings(warnings.len())));
        }
    }
    for warning in &warnings {
        output::detail_status(1, Status::Warn, &warning.text);
        if let Some(fix) = &warning.fix {
            output::detail_at(
                2,
                format_args!("→ {}", output::style(output::Style::Fix, fix)),
            );
        }
    }
    if all_ok {
        Ok(())
    } else {
        Err(Error::HealthCheckFailed)
    }
}

fn count_warnings(count: usize) -> String {
    if count == 1 {
        "1 warning".to_owned()
    } else {
        format!("{count} warnings")
    }
}

fn check_agent_status() -> bool {
    output::section("Agent");
    output::step("Process");
    match config::loader::agent_enabled() {
        (true, _) => {}
        (false, SwitchSource::Config) => {
            output::info("Disabled via config (agent.enabled = false)");
            return true;
        }
        (false, SwitchSource::Env) => {
            output::info("Disabled via GPY_AGENT_ENABLED");
            return true;
        }
    }
    match crate::paths::SocketPath::resolve(None) {
        Ok(socket) => match AgentClient::new(&socket) {
            Ok(client) => {
                let probe = client.probe_status();
                let healthy = report_agent_probe(&probe, socket.path());
                if let StatusProbe::Answered(status) = &probe {
                    check_answering_agent(&client, status);
                }
                healthy
            }
            Err(err) => report_agent_probe(&StatusProbe::Failed(err), socket.path()),
        },
        Err(err) => {
            output::fail(format_args!("Cannot resolve the agent socket: {err}"));
            false
        }
    }
}

/// The command that clears warnings about the user's own copy of `theme`: a
/// fork becomes an overlay of the builtin; anything else is inspected.
fn theme_fix(theme: &str) -> String {
    match crate::theme::user_copy::shadowing_copy(theme) {
        Some(path) if !crate::theme::user_copy::is_overlay_file(&path) => {
            format!("gpy theme rebase {theme}")
        }
        _ => format!("gpy theme validate {theme}"),
    }
}

fn check_active_palette(palette_name: &str) -> bool {
    output::step("Palette");
    match crate::commands::palette::validate_by_name(palette_name) {
        Ok(report) => {
            output::ok(format_args!("'{}' is active", report.target));
            true
        }
        Err(failure) => {
            output::fail("Invalid");
            crate::commands::palette::print_palette_validation_details(&failure);
            false
        }
    }
}

/// Warn, under the open check, about keys in `path` that `Config` ignores. A
/// file that cannot be read or parsed is reported as such.
fn report_unknown_config_keys(path: &std::path::Path) {
    let raw = match std::fs::read_to_string(path) {
        Ok(text) => match text.parse::<toml::Table>() {
            Ok(table) => table,
            Err(err) => {
                output::detail_status(
                    1,
                    Status::Warn,
                    format_args!("Cannot check for unknown keys: {err}"),
                );
                return;
            }
        },
        Err(err) => {
            output::detail_status(
                1,
                Status::Warn,
                format_args!("Cannot check for unknown keys: {err}"),
            );
            return;
        }
    };
    let unknown = config::loader::unknown_config_keys(&raw);
    if unknown.is_empty() {
        return;
    }
    let noun = if unknown.len() == 1 { "key" } else { "keys" };
    output::detail_status_fix(
        1,
        Status::Warn,
        crate::error::with_items(
            format_args!("{} unknown {noun} ignored", unknown.len()),
            &unknown,
        ),
        Some("gpy config open"),
    );
}

fn check_config_and_theme(
    loaded_config: &Result<config::Config>,
    discovery: &crate::plugin::PluginDiscovery,
) -> bool {
    output::section("Configuration");
    output::step("Config file");
    let active = config::location::resolve_active_config(&config::location::get_config_paths());
    let cfg = match loaded_config {
        Ok(cfg) => {
            if let Some((_, Some(existing))) = &active {
                output::detail(format_args!(
                    "Path: {}",
                    crate::paths::display_home(existing)
                ));
                report_unknown_config_keys(existing);
            }
            output::ok("Valid");
            cfg
        }
        Err(e) => {
            output::fail("Invalid");
            output::detail(format_args!("Diagnostic: {e}"));
            let write_path = active.as_ref().map_or_else(
                || "~/.config/gpy/config.toml".to_owned(),
                |(write_path, _)| write_path.display().to_string(),
            );
            output::detail(format_args!(
                "Remediation: Fix the syntax error in {write_path}"
            ));
            return false;
        }
    };

    output::step("Theme");
    let theme_name = cfg.ui.theme.as_str();
    if let Some(file) = crate::theme::user_copy::shadowing_copy(theme_name) {
        output::detail(format_args!("Path: {}", crate::paths::display_home(&file)));
    }
    // Loading the theme also validates its segment templates.
    let theme_result = crate::commands::theme::validate_by_name(theme_name);
    let theme_ok = match &theme_result {
        Ok(report) => {
            let warnings = output::pending_warnings();
            if warnings > 0 {
                output::fix_pending(theme_fix(theme_name));
            }
            output::ok(format_args!("'{}' is active", report.target));
            true
        }
        Err(failure) => {
            output::fail("Invalid");
            crate::commands::theme::print_theme_validation_details(failure);
            false
        }
    };

    let palette_ok = check_active_palette(cfg.ui.palette.as_str());

    output::step("Segment templates");
    let templates_ok = match &theme_result {
        Ok(_) => {
            output::ok("Valid");
            true
        }
        Err(failure) if failure.kind() == FailureKind::Template => {
            output::fail("Invalid template");
            output::detail(format_args!("Diagnostic: {failure}"));
            output::detail("Remediation: Fix the segment `format` template named above.");
            false
        }
        Err(_) => {
            output::info("Skipped (theme failed to load)");
            true
        }
    };

    output::step("Enabled segments");
    let segments_ok = check_segments(&cfg.ui.enabled_segments, discovery);

    theme_ok && palette_ok && segments_ok && templates_ok
}

fn check_segments(enabled_segments: &[String], discovery: &crate::plugin::PluginDiscovery) -> bool {
    let valid_segments = valid_segment_names(discovery);

    let invalid: Vec<_> = enabled_segments
        .iter()
        .filter(|segment| !valid_segments.contains(segment.as_str()))
        .collect();

    if invalid.is_empty() {
        output::ok("All segments recognized");
        true
    } else {
        output::fail("Unrecognized segments found");
        let bundled_dir = crate::plugin::bundled_plugins_dir();
        let (uninstalled, unknown): (Vec<_>, Vec<_>) = invalid
            .into_iter()
            .partition(|seg| is_uninstalled_bundled(seg, bundled_dir.as_deref()));
        for seg in uninstalled.iter().chain(&unknown) {
            output::detail_at(2, format_args!("{} '{seg}'", output::bullet()));
        }
        if !uninstalled.is_empty() {
            if bundled_dir.is_none() {
                output::detail(format_args!(
                    "No bundled plugins: {}",
                    crate::paths::NO_DATA_DIR
                ));
            }
            let overridden = crate::env_config::BUNDLED_PLUGIN_DIR
                .path()
                .and(bundled_dir.as_deref());
            output::detail(uninstalled_bundled_remediation(overridden));
        }
        if !unknown.is_empty() {
            output::detail(
                "Remediation: Check for typos in `enabled_segments` or ensure the providing plugin is installed.",
            );
        }
        false
    }
}

fn valid_segment_names(discovery: &crate::plugin::PluginDiscovery) -> HashSet<&str> {
    let mut valid_segments: HashSet<&str> = crate::plugin::BUILTIN_ORDER
        .iter()
        .map(|builtin| builtin.as_str())
        .collect();

    for plugin in &discovery.plugins {
        for segment in &plugin.manifest.provided_segments {
            valid_segments.insert(segment.as_str());
        }
    }

    valid_segments
}

fn check_plugins(discovery: &crate::plugin::PluginDiscovery) -> bool {
    output::section("Plugins");
    if discovery.plugins.is_empty() && discovery.diagnostics.is_empty() {
        output::detail_status(1, Status::Ok, "No plugins discovered");
        return true;
    }

    let mut all_plugins_ok = true;

    if !discovery.plugins.is_empty() {
        for plugin in &discovery.plugins {
            output::detail_status(
                1,
                Status::Ok,
                format_args!(
                    "{} {} [{}]",
                    plugin.manifest.id,
                    plugin.manifest.version,
                    plugin.source.scope()
                ),
            );
        }
    }

    if !discovery.diagnostics.is_empty() {
        all_plugins_ok = false;
        output::detail("Plugin Issues:");
        for diag in &discovery.diagnostics {
            output::detail_status(
                2,
                Status::Fail,
                format_args!(
                    "{} [{}]",
                    escape_controls(&diag.plugin_dir.display().to_string()),
                    diag.source
                ),
            );
            output::detail_at(3, format_args!("Error: {}", escape_controls(&diag.message)));
            if is_shared_writable(diag) {
                let dropped = if matches!(diag.source, crate::plugin::PluginSource::Bundled) {
                    "this bundled plugin is dropped, so its segments never render"
                } else {
                    "this plugin is dropped, so its segments never render"
                };
                // The error line names the shared directory and its `chmod`.
                let remedy = if is_ancestor_refusal(diag) {
                    String::new()
                } else {
                    format!(
                        "; run `chmod -R go-w {}` (or reinstall with `gpy setup`)",
                        diag.plugin_dir.display()
                    )
                };
                output::detail_at(3, format_args!("Warning: {dropped}{remedy}"));
            }
        }
        output::detail(
            "Remediation: Review the plugin manifests (plugin.toml) for the reported errors.",
        );
    }

    all_plugins_ok
}

/// Whether a diagnostic comes from the ownership check that refuses a script
/// or directory others can write (see `check_owned_and_not_shared`).
fn is_shared_writable(diag: &crate::plugin::PluginDiagnostic) -> bool {
    diag.message.contains("group- or world-writable")
}

/// Whether a diagnostic is about a directory above the plugin, which changing
/// the plugin itself cannot fix (see `check_ancestor_not_replaceable`).
fn is_ancestor_refusal(diag: &crate::plugin::PluginDiagnostic) -> bool {
    diag.message.contains("ancestor directory")
}

/// Time each enabled script segment; `false` when one failed its trial run.
fn check_plugin_performance(
    loaded_config: &Result<config::Config>,
    discovery: &crate::plugin::PluginDiscovery,
) -> bool {
    output::section("Plugin performance");

    let cfg = match loaded_config {
        Ok(cfg) => cfg,
        Err(err) => {
            output::detail(format_args!("Skipped: config unavailable ({err})."));
            return true;
        }
    };

    let enabled_plugin_segments = enabled_plugin_segments(cfg, discovery);

    if enabled_plugin_segments.is_empty() {
        output::detail("No enabled plugin segments to time.");
        return true;
    }

    let mut all_ran = true;
    for (segment, plugin) in enabled_plugin_segments {
        all_ran &= print_plugin_performance_hint(segment, plugin, cfg);
    }
    all_ran
}

fn enabled_plugin_segments<'a>(
    cfg: &'a crate::config::Config,
    discovery: &'a crate::plugin::PluginDiscovery,
) -> Vec<(&'a str, &'a crate::plugin::DiscoveredPlugin)> {
    let segment_index = plugin_segment_index(discovery);

    cfg.ui
        .enabled_segments
        .iter()
        .filter_map(|segment| {
            segment_index
                .get(segment.as_str())
                .map(|plugin| (segment.as_str(), *plugin))
        })
        .collect()
}

fn plugin_segment_index(
    discovery: &crate::plugin::PluginDiscovery,
) -> HashMap<&str, &crate::plugin::DiscoveredPlugin> {
    let mut segment_index = HashMap::new();

    for plugin in &discovery.plugins {
        if matches!(plugin.source, crate::plugin::PluginSource::FirstParty) {
            continue;
        }
        for segment in &plugin.manifest.provided_segments {
            segment_index.entry(segment.as_str()).or_insert(plugin);
        }
    }

    segment_index
}

/// The script a plugin segment's manifest names.
fn plugin_segment_script(
    segment: &str,
    plugin: &crate::plugin::DiscoveredPlugin,
) -> std::result::Result<std::path::PathBuf, String> {
    let root = plugin
        .root
        .as_deref()
        .ok_or_else(|| "built-in segments have no file".to_owned())?;
    let manifest = plugin
        .script_segments
        .iter()
        .find_map(|(name, manifest)| (name.as_str() == segment).then_some(manifest))
        .ok_or_else(|| format!("no segment manifest for '{segment}'"))?;
    manifest
        .command
        .resolve(root)
        .map_err(|err| err.to_string())
}

fn print_plugin_performance_hint(
    segment: &str,
    plugin: &crate::plugin::DiscoveredPlugin,
    cfg: &config::Config,
) -> bool {
    if plugin.manifest.id.as_str() == segment {
        output::step(segment);
    } else {
        output::step(format_args!("{segment} (plugin {})", plugin.manifest.id));
    }
    let segment_path = match plugin_segment_script(segment, plugin) {
        Ok(path) => path,
        Err(reason) => {
            output::warn(format_args!("cannot inspect the script ({reason})"));
            return true;
        }
    };
    match std::fs::read_to_string(&segment_path) {
        Ok(content) => {
            let suspects = slow_pattern_reasons(&content);
            if !suspects.is_empty() {
                output::finding(crate::error::with_items(
                    format_args!(
                        "possible slowdown source; if your prompt feels slow, disable `{segment}` first to confirm this segment is responsible"
                    ),
                    &suspects,
                ));
            }
        }
        Err(error) => output::finding(format_args!("cannot inspect the script ({error})")),
    }
    print_script_trial(segment, plugin, &segment_path, cfg)
}

/// Run a script segment once with the runner's rules and complete the open
/// check with the time it took. `false` when the check failed.
#[optimize(size)]
fn print_script_trial(
    segment: &str,
    plugin: &crate::plugin::DiscoveredPlugin,
    script: &std::path::Path,
    cfg: &config::Config,
) -> bool {
    use super::script_run::{EMPTY_OUTPUT, Outcome, run_trial};
    use crate::plugin::SegmentName;

    let complete = |status: Status, message: String| {
        match status {
            Status::Ok => output::ok(message),
            Status::Warn => output::warn(message),
            Status::Fail => output::fail(message),
            Status::Info => output::plain(message),
        }
        !matches!(status, Status::Fail)
    };
    let Some(root) = plugin.root.as_deref() else {
        return true;
    };
    let Ok(name) = SegmentName::new(segment) else {
        return true;
    };
    let Some(manifest) = plugin.script_segments.get(&name) else {
        return true;
    };
    let resolved = match config::plugin_segments::resolve(&name, manifest, cfg.plugin.get(&name)) {
        Ok(resolved) => resolved,
        Err(error) => return complete(Status::Fail, error.to_string()),
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| root.to_path_buf());
    let timeout_ms = resolved.timeout_ms.get();
    let trial = match run_trial(script, root, manifest, &resolved, &cwd, cfg.ui.show_icons) {
        Ok(trial) => trial,
        Err(error) => return complete(Status::Fail, format!("cannot run ({error})")),
    };
    let millis = trial.elapsed.as_millis();
    let (status, message) = match &trial.outcome {
        Outcome::Shown { text, variant } => (
            Status::Ok,
            format!(
                "ran in {millis} ms (timeout_ms {timeout_ms}); shows {:?}{}",
                crate::template::sanitize_control_chars(text),
                variant
                    .as_ref()
                    .map_or_else(String::new, |v| format!(" with variant {v}"))
            ),
        ),
        Outcome::Hidden(reason) if reason == EMPTY_OUTPUT => (
            Status::Ok,
            format!("ran in {millis} ms (timeout_ms {timeout_ms}); segment hidden: {reason}"),
        ),
        Outcome::Hidden(reason) => (
            Status::Warn,
            format!("ran in {millis} ms (timeout_ms {timeout_ms}); segment hidden: {reason}"),
        ),
        Outcome::TimedOut => (
            Status::Fail,
            format!("killed after timeout_ms {timeout_ms}; the segment is hidden"),
        ),
    };
    if matches!(trial.outcome, Outcome::Shown { .. })
        && trial.elapsed.as_millis().saturating_mul(2) > u128::from(timeout_ms)
    {
        output::detail("hint: more than half of timeout_ms; speed the script up or lower its cost");
    }
    complete(status, message)
}

/// Reasons the command words of `content` suggest a slow prompt segment.
/// Comment lines and trailing comments are ignored, and a pattern matches a
/// whole word (or a URL scheme), not a substring of an identifier.
fn slow_pattern_reasons(content: &str) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    for line in content.lines() {
        let code = line
            .split_once(" #")
            .map_or(line, |(code, _comment)| code)
            .trim_start();
        if code.starts_with('#') {
            continue;
        }
        for word in code
            .split(|c: char| {
                c.is_whitespace()
                    || matches!(c, ';' | '|' | '&' | '(' | ')' | '`' | '"' | '\'' | '$')
            })
            .filter(|word| !word.is_empty())
        {
            for (pattern, reason) in SLOW_PATTERN_HINTS {
                let hit = if *pattern == "http" {
                    word.starts_with("http://") || word.starts_with("https://")
                } else {
                    word == *pattern
                };
                if hit && !reasons.contains(reason) {
                    reasons.push(*reason);
                }
            }
        }
    }
    reasons
}

fn check_binaries() -> bool {
    output::section("System");
    output::step("Agent binary");
    let agent = agent_binary();
    match Command::new(&agent).arg("--version").output() {
        Ok(probe) if probe.status.success() => {
            check_path_agent(&agent, &probe.stdout);
            output::ok(format_args!("Found ({})", agent.display()));
            true
        }
        Ok(probe) => {
            output::fail(format_args!(
                "Found ({}), but `gpy-agent --version` failed ({})",
                agent.display(),
                probe.status
            ));
            let stderr = String::from_utf8_lossy(&probe.stderr);
            if let Some(line) = stderr.lines().map(str::trim).find(|line| !line.is_empty()) {
                output::detail(format_args!("Diagnostic: {line}"));
            }
            output::detail(
                "Remediation: Reinstall gpy-agent, and check that the first gpy-agent in your PATH (`command -v gpy-agent`) is GPY's agent.",
            );
            false
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            output::fail("Not found in PATH");
            output::detail(
                "Remediation: Ensure gpy-agent is installed and your PATH includes its location.",
            );
            false
        }
        Err(err) => {
            output::fail(format_args!("Could not run gpy-agent: {err}"));
            output::detail(
                "Remediation: Reinstall gpy-agent, and check that the first gpy-agent in your PATH (`command -v gpy-agent`) is executable.",
            );
            false
        }
    }
}

/// The agent check's verdict from a probe of its socket. A refused or absent
/// socket and a load-shedding agent only warn; an agent that holds its socket
/// without answering is wedged, and every shell prompt would time out on it.
fn report_agent_probe(probe: &StatusProbe, socket_path: &std::path::Path) -> bool {
    match probe {
        StatusProbe::Answered(_) => {
            output::ok("Running");
            true
        }
        StatusProbe::NotListening(_) => {
            output::warn_fix("Not running", "gpy start");
            output::detail("Hint: Start the agent with `gpy start` or just use your prompt.");
            true
        }
        StatusProbe::Busy => {
            output::warn("Running but too busy to answer");
            true
        }
        StatusProbe::NoReply(err) => {
            output::fail(format_args!("Not answering on {}", socket_path.display()));
            output::detail(format_args!("Diagnostic: {err}"));
            output::detail("Remediation: run `gpy restart`.");
            false
        }
        StatusProbe::Failed(err) => {
            output::warn(format_args!("Could not check the agent: {err}"));
            true
        }
    }
}

#[cfg(test)]
mod tests {

    use super::{check_segments, slow_pattern_reasons};

    #[test]
    fn check_segments_accepts_builtins_and_rejects_unknown_names() {
        let discovery = crate::plugin::PluginDiscovery::default();
        let builtins = vec!["git".to_owned(), "directory".to_owned()];
        assert!(check_segments(&builtins, &discovery));

        let with_typo = vec!["git".to_owned(), "gti".to_owned()];
        assert!(!check_segments(&with_typo, &discovery));
    }

    #[test]
    fn slow_patterns_ignore_comments_and_identifiers() {
        let script = "# no network here: curl, wget and http are not used\n\
                      node_count=3 # docker is not called\n\
                      echo \"$node_count\"\n";
        assert_eq!(slow_pattern_reasons(script), Vec::<&str>::new());
    }

    #[test]
    fn slow_patterns_flag_command_words_once_per_reason() {
        let script = "out=$(curl -s https://example.com | wget -q -)\n\
                      git status; python3 -c 'pass'\n";
        assert_eq!(
            slow_pattern_reasons(script),
            vec!["network call", "subprocess git call", "interpreter spawn"]
        );
    }

    /// A plugin `demo` below `parent` with one private script segment, `run.sh`.
    #[cfg(unix)]
    fn demo_plugin(parent: &std::path::Path) -> std::path::PathBuf {
        let plugin = parent.join("demo");
        std::fs::create_dir_all(plugin.join("segments")).expect("segments");
        std::fs::write(plugin.join("segments/demo.toml"), "command = \"run.sh\"\n")
            .expect("segment");
        std::fs::write(plugin.join("run.sh"), "echo hi\n").expect("script");
        for dir in [parent, &plugin, &plugin.join("segments")] {
            set_mode(dir, 0o755);
        }
        set_mode(&plugin.join("run.sh"), 0o644);
        plugin
    }

    #[cfg(unix)]
    fn set_mode(path: &std::path::Path, bits: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).expect("chmod");
    }

    /// What discovery reports for the segment of [`demo_plugin`].
    #[cfg(unix)]
    fn demo_diagnostic(plugin: &std::path::Path) -> Option<crate::plugin::PluginDiagnostic> {
        use crate::plugin::{PluginDiagnostic, PluginSource, ScriptSegmentManifest, SegmentName};

        let segment = SegmentName::new("demo").expect("segment name");
        ScriptSegmentManifest::load(plugin, &segment)
            .err()
            .map(|error| PluginDiagnostic {
                plugin_dir: plugin.to_path_buf(),
                source: PluginSource::Bundled,
                message: error.to_string(),
            })
    }

    #[cfg(unix)]
    #[test]
    fn group_writable_script_diagnostic_is_recognised() {
        use super::is_shared_writable;
        use crate::plugin::{PluginDiagnostic, PluginSource};

        let temp = tempfile::TempDir::new().expect("tempdir");
        let plugin = demo_plugin(temp.path());
        assert!(demo_diagnostic(&plugin).is_none(), "private script loads");

        set_mode(&plugin.join("run.sh"), 0o664);
        assert!(is_shared_writable(
            &demo_diagnostic(&plugin).expect("shared script")
        ));

        let other = PluginDiagnostic {
            plugin_dir: plugin,
            source: PluginSource::Bundled,
            message: "missing field `id`".to_owned(),
        };
        assert!(!is_shared_writable(&other));
    }

    /// `chmod` on the plugin does not help when a directory above it is shared.
    #[cfg(unix)]
    #[test]
    fn only_a_shared_directory_above_the_plugin_is_an_ancestor_refusal() {
        use super::is_ancestor_refusal;

        let temp = tempfile::TempDir::new().expect("tempdir");
        let plugin = demo_plugin(temp.path());

        set_mode(&plugin.join("run.sh"), 0o664);
        assert!(!is_ancestor_refusal(
            &demo_diagnostic(&plugin).expect("shared script")
        ));

        set_mode(&plugin.join("run.sh"), 0o644);
        // 0775 passes when the user's primary group is private.
        set_mode(temp.path(), 0o777);
        assert!(is_ancestor_refusal(
            &demo_diagnostic(&plugin).expect("shared parent")
        ));
    }
}
