//! Line styles for CLI output.
//!
//! Status markers are ANSI-colored `✓`/`✗`/`!` on an interactive terminal and
//! ASCII (`ok:`, `FAIL:`, `warn:`) when the stream is not a TTY, `NO_COLOR` is
//! set, `TERM=dumb`, or `ui.show_icons = false`. Single-action confirmations
//! print plain text and do not use markers. Under the same conditions a
//! `Remediation:` detail line is bold cyan, so the action stands out.
//!
//! Every report shares one layout: a [`heading`] (or [`section`]) at column 0,
//! then [`detail`] lines indented one [`INDENT`] per nesting depth.

#![expect(clippy::print_stdout, reason = "the one writer of command output")]

use crate::sync_ext::MutexExt as _;
use std::fmt::Display;
use std::io::{IsTerminal, Write as _};
use std::sync::{LazyLock, Mutex};

/// Outcome a status line reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// A check passed.
    Ok,
    /// A check failed.
    Fail,
    /// Something needs attention but did not fail.
    Warn,
}

impl Status {
    const fn glyph(self) -> &'static str {
        match self {
            Self::Ok => "\x1b[32m✓\x1b[0m",
            Self::Fail => "\x1b[31m✗\x1b[0m",
            Self::Warn => "\x1b[33m!\x1b[0m",
        }
    }

    const fn ascii(self) -> &'static str {
        match self {
            Self::Ok => "ok:",
            Self::Fail => "FAIL:",
            Self::Warn => "warn:",
        }
    }
}

/// Whether the environment and config allow emoji, independent of the stream.
static GLYPHS_ALLOWED: LazyLock<bool> = LazyLock::new(|| {
    std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
        && crate::commands::utils::read_config()
            .ok()
            .is_none_or(|config| config.ui.show_icons)
});

const fn pick(status: Status, glyphs: bool) -> &'static str {
    if glyphs {
        status.glyph()
    } else {
        status.ascii()
    }
}

/// The marker for `status` on stdout.
#[must_use]
pub fn marker(status: Status) -> &'static str {
    pick(status, std::io::stdout().is_terminal() && *GLYPHS_ALLOWED)
}

/// Warnings printed on stdout while a report is being collected, for its
/// closing summary. `None` outside a report.
static WARNING_LOG: Mutex<Option<WarningLog>> = Mutex::new(None);

/// What [`WARNING_LOG`] keeps: the warnings so far, and the section and open
/// step they were printed under.
#[derive(Default)]
struct WarningLog {
    section: String,
    step: Option<String>,
    entries: Vec<String>,
}

/// Start collecting the warnings printed on stdout, for [`take_warnings`].
pub fn collect_warnings() {
    *WARNING_LOG.lock_or_recover() = Some(WarningLog::default());
}

/// Stop collecting and return the warnings printed since [`collect_warnings`],
/// each as `section: step: first line` (the step is omitted when none was
/// open).
#[must_use]
pub fn take_warnings() -> Vec<String> {
    WARNING_LOG
        .lock_or_recover()
        .take()
        .map_or_else(Vec::new, |log| log.entries)
}

fn with_log(update: impl FnOnce(&mut WarningLog)) {
    if let Some(log) = WARNING_LOG.lock_or_recover().as_mut() {
        update(log);
    }
}

fn record_warning(message: &str) {
    with_log(|log| {
        let first = message.lines().next().unwrap_or_default().trim();
        let entry = match log.step.take() {
            Some(step) => format!("{}: {step}: {first}", log.section),
            None => format!("{}: {first}", log.section),
        };
        log.entries.push(entry);
    });
}

fn close_step() {
    with_log(|log| log.step = None);
}

/// Print a passed check.
pub fn ok(message: impl Display) {
    close_step();
    println!("{} {message}", marker(Status::Ok));
}

/// Print a failed check.
pub fn fail(message: impl Display) {
    close_step();
    println!("{} {message}", marker(Status::Fail));
}

/// Print a warning on stdout.
pub fn warn(message: impl Display) {
    let text = message.to_string();
    record_warning(&text);
    println!("{} {text}", marker(Status::Warn));
}

/// Print a warning on stderr.
pub fn warn_stderr(message: impl Display) {
    let marker = pick(
        Status::Warn,
        std::io::stderr().is_terminal() && *GLYPHS_ALLOWED,
    );
    eprintln!("{marker} {message}");
}

/// One level of detail indentation.
pub const INDENT: &str = "   ";

/// The leading whitespace of a line nested `depth` levels deep.
#[must_use]
pub fn indent(depth: usize) -> String {
    INDENT.repeat(depth)
}

/// An `=` rule as wide as `title`.
#[must_use]
pub fn underline(title: &str) -> String {
    "=".repeat(title.chars().count())
}

/// Print `title`, an `=` rule as wide as it, and a blank line.
pub fn heading(title: impl Display) {
    let text = title.to_string();
    println!("{text}\n{}\n", underline(&text));
}

/// Print a bracketed group label such as `[Agent]`.
pub fn section(title: impl Display) {
    let text = title.to_string();
    with_log(|log| {
        log.section.clone_from(&text);
        log.step = None;
    });
    println!("[{text}]");
}

/// Print an empty line.
pub fn blank() {
    println!();
}

/// Print `message` at column 0 without a marker.
pub fn plain(message: impl Display) {
    close_step();
    println!("{message}");
}

/// Print `text` without a trailing newline and flush, so a question or a
/// progress label stays on the line the answer or result completes.
///
/// # Errors
/// Returns the error of flushing stdout.
pub fn prompt(text: impl Display) -> std::io::Result<()> {
    print!("{text}");
    std::io::stdout().flush()
}

/// Print `label...` indented one level, leaving the line open for the result
/// that [`ok`], [`fail`], [`warn`] or [`plain`] completes.
pub fn step(label: impl Display) {
    let text = label.to_string();
    with_log(|log| log.step = Some(text.clone()));
    print!("{INDENT}{text}... ");
}

/// Print `message` indented one level.
pub fn detail(message: impl Display) {
    detail_at(1, message);
}

/// Print `message` indented `depth` levels.
pub fn detail_at(depth: usize, message: impl Display) {
    let styled = std::io::stdout().is_terminal() && *GLYPHS_ALLOWED;
    println!("{}", render_detail(depth, &message.to_string(), styled));
}

/// Bold cyan, so the action to take stands out from the diagnosis around it.
const REMEDIATION_STYLE: &str = "\x1b[1;36m";
const STYLE_RESET: &str = "\x1b[0m";

/// `message` indented `depth` levels. When `styled`, every line that starts
/// with `Remediation:` (after its own leading whitespace) is wrapped in
/// [`REMEDIATION_STYLE`], reset before the newline.
fn render_detail(depth: usize, message: &str, styled: bool) -> String {
    let body = message
        .split('\n')
        .map(|line| {
            let text = line.trim_start();
            if styled && text.starts_with("Remediation:") {
                let lead = line.strip_suffix(text).unwrap_or_default();
                format!("{lead}{REMEDIATION_STYLE}{text}{STYLE_RESET}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{}{body}", indent(depth))
}

/// Print `message` behind the marker for `status`, indented `depth` levels.
pub fn detail_status(depth: usize, status: Status, message: impl Display) {
    if status == Status::Warn {
        record_warning(&message.to_string());
    }
    println!("{}{} {message}", indent(depth), marker(status));
}

#[cfg(test)]
mod tests {
    use super::{INDENT, indent, render_detail, underline};

    #[test]
    fn underline_matches_title_width_in_characters() {
        assert_eq!(underline("Available Themes:"), "=".repeat(17));
        assert_eq!(underline("naïve"), "=====");
        assert_eq!(underline(""), "");
    }

    #[test]
    fn indent_is_one_unit_per_depth() {
        assert_eq!(indent(0), "");
        assert_eq!(indent(1), INDENT);
        assert_eq!(indent(3), INDENT.repeat(3));
    }

    #[test]
    fn remediation_is_bold_cyan_on_a_terminal_and_plain_otherwise() {
        assert_eq!(
            render_detail(1, "Remediation: run `gpy setup`.", true),
            "   \x1b[1;36mRemediation: run `gpy setup`.\x1b[0m"
        );
        assert_eq!(
            render_detail(1, "Remediation: run `gpy setup`.", false),
            "   Remediation: run `gpy setup`."
        );
    }

    #[test]
    fn only_remediation_lines_are_styled_wherever_they_sit_in_the_message() {
        assert_eq!(render_detail(1, "Diagnostic: x", true), "   Diagnostic: x");
        assert_eq!(
            render_detail(0, "Error: e\n  Remediation: do it\n  tail", true),
            "Error: e\n  \x1b[1;36mRemediation: do it\x1b[0m\n  tail"
        );
    }
}
