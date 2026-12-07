//! Doctor check for user theme files that shadow a builtin theme.

use crate::commands::output::{self, Status, Style};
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
/// Each file is one result line (`default: full copy, active`) with its path,
/// and under it what was found. Overlays come first and keep receiving the
/// builtin's changes, so they get no note about being frozen; a full copy is
/// frozen, and `gpy theme rebase` converts it to an overlay.
///
/// The active theme is validated (and failed) by the configuration check, so it
/// is listed here without being reloaded. A broken inactive override only warns:
/// it affects nothing until the user switches to it, so it never fails doctor.
/// Without `verbose` a broken one shows its cause; with it, the whole
/// diagnostic and the recovery options.
pub(super) fn check_theme_overrides(active_theme: Option<&str>, verbose: bool) {
    let (overlays, copies): (Vec<_>, Vec<_>) = user_copy::builtin_names()
        .filter_map(|name| user_copy::shadowing_copy(name).map(|path| (name, path)))
        .partition(|(_, path)| user_copy::is_overlay_file(path));
    if overlays.is_empty() && copies.is_empty() {
        return;
    }

    output::blank();
    output::section("Theme overrides");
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
    output::step(name);
    output::detail(format_args!("Path: {}", crate::paths::display_home(path)));
    let state = if active { "active" } else { "inactive" };
    // A full copy's load error already carries `user_copy::recovery_hint`;
    // an overlay's is the chain error.
    let load = if active {
        Ok(None)
    } else {
        crate::theme::load::load_theme_file(path).map(Some)
    };
    match load {
        Err(err) => {
            let (fix, note) = match kind {
                Kind::FullCopy => (
                    format!("gpy theme migrate {name}"),
                    "rewrites keys removed by breaking changes",
                ),
                Kind::Overlay => (
                    format!("gpy theme validate {name}"),
                    "shows what breaks the overlay",
                ),
            };
            print_load_error(&err.to_string(), &fix, note, verbose);
            output::warn_fix(
                format_args!("{}, {state}, fails to load", kind.label()),
                &fix,
            );
        }
        Ok(found) => {
            if kind == Kind::FullCopy {
                output::detail_status(1, Status::Info, "Frozen, so it gets no builtin updates");
                print_fix(
                    &format!("gpy theme rebase {name}"),
                    "makes it an overlay of the builtin",
                );
            }
            match found {
                Some(theme) if theme.chain.is_overlay() => {
                    output::ok(format_args!("{}, {state} ({})", kind.label(), theme.chain));
                }
                _ => output::ok(format_args!("{}, {state}", kind.label())),
            }
        }
    }
}

/// `→ command  note`, one level under the finding it fixes.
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

/// A theme load error under its result line. Without `verbose`, the cause and
/// the fix with a `note` on what it does; with it, also what was expected,
/// the remediation and the recovery options as a list.
fn print_load_error(text: &str, fix: &str, note: &str, verbose: bool) {
    let diagnostic = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("Diagnostic:"))
        .unwrap_or_else(|| text.lines().next().unwrap_or_default())
        .trim();
    let (cause, accepted) = diagnostic
        .split_once(": use ")
        .map_or((diagnostic, None), |(head, values)| (head, Some(values)));
    output::detail(cause);
    if !verbose {
        print_fix(fix, note);
        output::detail(output::style(
            Style::Dim,
            "`gpy doctor --verbose` shows the full diagnostic and recovery options",
        ));
        return;
    }
    if let Some(values) = accepted {
        output::detail(format_args!("Expected: {values}"));
    }
    for line in text.lines().map(str::trim) {
        if line.is_empty()
            || line.starts_with("Configuration error:")
            || line.starts_with("Diagnostic:")
            || line.contains("overrides the builtin theme")
        {
            continue;
        }
        match line.strip_prefix("- ") {
            Some(item) if item.starts_with(&format!("`{fix}`")) => {
                output::detail_at(2, format_args!("{} {item} (suggested)", output::bullet()));
            }
            Some(item) => output::detail_at(2, format_args!("{} {item}", output::bullet())),
            None => output::detail(line),
        }
    }
}
