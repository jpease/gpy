//! Doctor check for user theme files that shadow a builtin theme.

use crate::commands::output::{self, Style};
use crate::theme::user_copy;
use std::path::Path;

/// What a user theme file is: an overlay of the builtin or a full copy of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Overlay,
    FullCopy,
}

impl Kind {
    const fn label(self) -> &'static str {
        match self {
            Self::Overlay => "overlay",
            Self::FullCopy => "full copy",
        }
    }
}

/// Validate every user theme file that shadows a builtin, other than the active one.
///
/// Overlays come first and keep receiving the builtin's changes, so they get
/// no fork hint; a full copy is a fork that `gpy theme rebase` converts to an
/// overlay.
///
/// The active theme is validated (and failed) by the configuration check, so it
/// is listed here without being reloaded. A broken inactive override only warns:
/// it affects nothing until the user switches to it, so it never fails doctor.
/// Without `verbose` a broken one shows its cause on one line; with it, the
/// whole diagnostic and the recovery options.
pub(super) fn check_theme_overrides(active_theme: Option<&str>, verbose: bool) {
    let (overlays, copies): (Vec<_>, Vec<_>) = user_copy::builtin_names()
        .filter_map(|name| user_copy::shadowing_copy(name).map(|path| (name, path)))
        .partition(|(_, path)| user_copy::is_overlay_file(path));
    let Some((_, first)) = overlays.first().or_else(|| copies.first()) else {
        return;
    };

    output::blank();
    output::section("Theme overrides");
    output::detail(format_args!(
        "Your files in {} that replace a builtin theme. An overlay sits on top of the builtin and gets its updates; a full copy is frozen and gets none.",
        first
            .parent()
            .map_or_else(String::new, crate::paths::display_home)
    ));
    for (name, path) in &overlays {
        check_override(name, path, Kind::Overlay, active_theme, verbose);
    }
    for (name, path) in &copies {
        check_override(name, path, Kind::FullCopy, active_theme, verbose);
    }
}

/// Check one override file, reporting a chain error for an overlay.
fn check_override(name: &str, path: &Path, kind: Kind, active_theme: Option<&str>, verbose: bool) {
    let active = active_theme == Some(name);
    output::step(format_args!(
        "{name} ({}{})",
        kind.label(),
        if active { ", active" } else { "" }
    ));
    if active {
        output::ok("validated above");
    } else {
        // A full copy's load error already carries `user_copy::recovery_hint`;
        // an overlay's is the chain error.
        match crate::theme::load::load_theme_file(path) {
            Ok(loaded) if loaded.chain.is_overlay() => {
                output::ok(format_args!("loaded ({})", loaded.chain));
            }
            Ok(_) => output::ok("loaded"),
            Err(err) => {
                let fix = match kind {
                    Kind::FullCopy => format!("gpy theme migrate {name}"),
                    Kind::Overlay => format!("gpy theme validate {name}"),
                };
                output::warn_fix(
                    "fails to load; inactive, so nothing breaks until you switch to it",
                    &fix,
                );
                print_load_error(&err.to_string(), verbose);
                print_fix(&fix, "rewrites keys removed by breaking changes");
                return;
            }
        }
    }
    if kind == Kind::FullCopy {
        print_fix(
            &format!("gpy theme rebase {name}"),
            "turns the fork into an overlay of the builtin",
        );
    }
}

/// `→ command  note` one level under a result line.
fn print_fix(command: &str, note: &str) {
    output::detail_at(
        2,
        format_args!(
            "→ {}  {}",
            output::style(Style::Fix, command),
            output::style(Style::Dim, note)
        ),
    );
}

/// A theme load error under its result line: the cause on one line, or with
/// `verbose` the diagnostic, remediation and recovery options as written.
fn print_load_error(text: &str, verbose: bool) {
    if !verbose {
        let cause = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("Diagnostic:"))
            .or_else(|| text.lines().next())
            .unwrap_or_default()
            .trim();
        output::detail_at(
            2,
            cause.split_once(": use ").map_or(cause, |(short, _)| short),
        );
        output::detail_at(
            2,
            output::style(
                Style::Dim,
                "`gpy doctor --verbose` shows the full diagnostic",
            ),
        );
        return;
    }
    let has_diagnostic = text
        .lines()
        .any(|line| line.trim().starts_with("Diagnostic:"));
    for line in text.lines().map(str::trim) {
        if line.is_empty()
            || (has_diagnostic && line.starts_with("Configuration error:"))
            || line.contains("overrides the builtin theme")
        {
            continue;
        }
        match line.strip_prefix("- ") {
            Some(item) => output::detail_at(3, format_args!("{} {item}", output::bullet())),
            None if line == "Recovery:" => output::detail_at(2, "Recovery options:"),
            None => output::detail_at(2, line),
        }
    }
}
