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
use std::fmt::Write as _;
use std::io::{IsTerminal, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// A fact worth knowing that needs no action; never counted as a warning.
    Info,
}

impl Status {
    const fn glyph(self) -> &'static str {
        match self {
            Self::Ok => "\x1b[32m✓\x1b[0m",
            Self::Fail => "\x1b[31m✗\x1b[0m",
            Self::Warn => "\x1b[33m!\x1b[0m",
            Self::Info => "\x1b[36mi\x1b[0m",
        }
    }

    const fn ascii(self) -> &'static str {
        match self {
            Self::Ok => "ok:",
            Self::Fail => "FAIL:",
            Self::Warn => "warn:",
            Self::Info => "info:",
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

/// Whether stdout takes colour: a terminal, with `NO_COLOR` unset and
/// `TERM` not `dumb`.
static COLOR_ALLOWED: LazyLock<bool> = LazyLock::new(|| {
    std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
});

/// A text style for [`style`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Section headings and the summary's lead.
    Bold,
    /// Values at their default: present, but not what to look at.
    Dim,
    /// The command to run, as with `Remediation:` lines.
    Fix,
}

/// `text` in `kind` when stdout takes colour, else unchanged.
#[must_use]
pub fn style(kind: Style, text: &str) -> String {
    if !*COLOR_ALLOWED {
        return text.to_owned();
    }
    let open = match kind {
        Style::Bold => "\x1b[1m",
        Style::Dim => "\x1b[2m",
        Style::Fix => REMEDIATION_STYLE,
    };
    format!("{open}{text}{STYLE_RESET}")
}

const fn pick(status: Status, glyphs: bool) -> &'static str {
    if glyphs {
        status.glyph()
    } else {
        status.ascii()
    }
}

/// The bullet for a list item: `·` on a terminal that takes glyphs, else `-`.
#[must_use]
pub fn bullet() -> &'static str {
    if std::io::stdout().is_terminal() && *GLYPHS_ALLOWED {
        "·"
    } else {
        "-"
    }
}

/// `text` with every line after the first that starts with `- ` shown as a
/// list item one level under `level`; the first line, and any other line, is
/// kept as written. This is how a warning carries its items.
#[must_use]
pub fn itemized(text: &str, level: usize) -> String {
    let mut lines = text.lines();
    let mut shown = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        shown.push('\n');
        match line.strip_prefix("- ") {
            Some(item) => {
                let _ = write!(
                    shown,
                    "{}{} {item}",
                    indent(level.saturating_add(1)),
                    bullet()
                );
            }
            None => shown.push_str(line),
        }
    }
    shown
}

/// The marker for `status` on stdout.
#[must_use]
pub fn marker(status: Status) -> &'static str {
    pick(status, std::io::stdout().is_terminal() && *GLYPHS_ALLOWED)
}

/// A warning printed on stdout while a report was being collected, for its
/// closing summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// What was found, led by the check it came from when one was open.
    pub text: String,
    /// The command that clears it, when there is one.
    pub fix: Option<String>,
}

/// Warnings printed on stdout while a report is being collected. `None`
/// outside a report.
static WARNING_LOG: Mutex<Option<Vec<Warning>>> = Mutex::new(None);

/// The check opened by [`step`] and not yet completed. Its result line comes
/// first, so findings printed meanwhile wait in `lines` and follow it.
struct Pending {
    label: String,
    /// Indentation of the result line: one level inside a section, none outside.
    base: usize,
    lines: Vec<String>,
    /// How many warnings were printed under this check.
    warned: usize,
    /// How many warnings the report held when the check opened.
    first_warning: usize,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

/// Whether a [`section`] is open, so its checks are indented under it.
static SECTION_OPEN: AtomicBool = AtomicBool::new(false);

/// Start collecting the warnings printed on stdout, for [`take_warnings`].
pub fn collect_warnings() {
    *WARNING_LOG.lock_or_recover() = Some(Vec::new());
}

/// Stop collecting and return the warnings printed since [`collect_warnings`].
#[must_use]
pub fn take_warnings() -> Vec<Warning> {
    WARNING_LOG.lock_or_recover().take().unwrap_or_default()
}

fn record_warning(message: &str, fix: Option<&str>) {
    let open_check = PENDING
        .lock_or_recover()
        .as_ref()
        .map(|pending| pending.label.clone());
    if let Some(log) = WARNING_LOG.lock_or_recover().as_mut() {
        // The headline and its list items; any other detail stays in the report.
        let mut lines = message.lines();
        let mut kept = lines.next().unwrap_or_default().trim().to_owned();
        for item in lines.filter(|line| line.starts_with("- ")) {
            kept.push('\n');
            kept.push_str(item);
        }
        log.push(Warning {
            text: open_check.map_or_else(|| kept.clone(), |check| format!("{check}: {kept}")),
            fix: fix.map(str::to_owned),
        });
    }
}

/// Whether a check opened by [`step`] is waiting for its result.
#[must_use]
pub fn check_open() -> bool {
    PENDING.lock_or_recover().is_some()
}

/// How many warnings the open check has printed so far.
#[must_use]
pub fn pending_warnings() -> usize {
    PENDING
        .lock_or_recover()
        .as_ref()
        .map_or(0, |pending| pending.warned)
}

/// Give `fix` to every warning the open check printed that has none.
pub fn fix_pending(fix: impl Display) {
    let first = PENDING
        .lock_or_recover()
        .as_ref()
        .map_or(0, |pending| pending.first_warning);
    if let Some(log) = WARNING_LOG.lock_or_recover().as_mut() {
        for warning in log.iter_mut().skip(first).filter(|w| w.fix.is_none()) {
            warning.fix = Some(fix.to_string());
        }
    }
}

/// Print the open check, if any, as a bare line: it was never completed.
fn flush_pending() {
    let Some(pending) = PENDING.lock_or_recover().take() else {
        return;
    };
    println!("{}{}", indent(pending.base), pending.label);
    for line in &pending.lines {
        println!("{line}");
    }
}

/// Print `text` as the result of the open check: `<marker> <check>: <text>`,
/// then the findings that waited. A passed check with a warning among them
/// shows the warning marker. Without an open check, print `<marker> <text>`.
fn complete(status: Option<Status>, text: &str) {
    let Some(pending) = PENDING.lock_or_recover().take() else {
        let shown = itemized(text, 0);
        match status {
            Some(result) => println!("{} {shown}", marker(result)),
            None => println!("{shown}"),
        }
        return;
    };
    let body = itemized(text, pending.base);
    let shown = match status {
        Some(Status::Ok) if pending.warned > 0 => Some(Status::Warn),
        other => other,
    };
    let lead = indent(pending.base);
    match shown {
        Some(result) => println!("{lead}{} {}: {body}", marker(result), pending.label),
        None => println!("{lead}{}: {body}", pending.label),
    }
    for line in &pending.lines {
        println!("{line}");
    }
}

/// Print a line nested `depth` levels, or one level deeper under the open
/// check's result line when a check is open. `warned` counts it as a warning
/// of that check.
fn emit(depth: usize, warned: bool, render: impl FnOnce(usize) -> String) {
    let mut guard = PENDING.lock_or_recover();
    if let Some(pending) = guard.as_mut() {
        let level = depth.saturating_add(pending.base);
        pending.lines.push(render(level));
        pending.warned = pending.warned.saturating_add(usize::from(warned));
    } else {
        drop(guard);
        println!("{}", render(depth));
    }
}

/// Print a passed check.
pub fn ok(message: impl Display) {
    complete(Some(Status::Ok), &message.to_string());
}

/// Print a failed check.
pub fn fail(message: impl Display) {
    complete(Some(Status::Fail), &message.to_string());
}

/// Print a neutral result: a fact that is neither a pass nor a problem, such
/// as a check that was skipped or a shell that is not set up.
pub fn info(message: impl Display) {
    complete(Some(Status::Info), &message.to_string());
}

/// Print a warning on stdout. It completes the open check, if any.
pub fn warn(message: impl Display) {
    let text = message.to_string();
    record_warning(&text, None);
    complete(Some(Status::Warn), &text);
}

/// [`warn`], and name the command that clears the warning in a closing
/// summary.
pub fn warn_fix(message: impl Display, fix: impl Display) {
    let text = message.to_string();
    record_warning(&text, Some(&fix.to_string()));
    complete(Some(Status::Warn), &text);
}

/// Print a warning about something found while the open check runs, under
/// that check's result line; [`warn`] when no check is open.
pub fn finding(message: impl Display) {
    let text = message.to_string();
    record_warning(&text, None);
    let open = PENDING.lock_or_recover().is_some();
    emit(usize::from(open), true, |level| {
        format!(
            "{}{} {}",
            indent(level),
            marker(Status::Warn),
            itemized(&text, level)
        )
    });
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
    SECTION_OPEN.store(false, Ordering::Relaxed);
    let text = title.to_string();
    println!("{text}\n{}\n", underline(&text));
}

/// Print a bracketed group label such as `[Agent]`.
pub fn section(title: impl Display) {
    flush_pending();
    SECTION_OPEN.store(true, Ordering::Relaxed);
    println!("{}", style(Style::Bold, &format!("[{title}]")));
}

/// Print an empty line.
pub fn blank() {
    flush_pending();
    println!();
}

/// Print `message` at column 0 without a marker.
pub fn plain(message: impl Display) {
    complete(None, &message.to_string());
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

/// Open a check named `label`. Its result line, `<marker> <label>: <result>`,
/// is printed when [`ok`], [`fail`], [`warn`] or [`plain`] completes it;
/// anything printed in between follows that line.
pub fn step(label: impl Display) {
    flush_pending();
    let first_warning = WARNING_LOG.lock_or_recover().as_ref().map_or(0, Vec::len);
    *PENDING.lock_or_recover() = Some(Pending {
        label: label.to_string(),
        base: usize::from(SECTION_OPEN.load(Ordering::Relaxed)),
        lines: Vec::new(),
        warned: 0,
        first_warning,
    });
}

/// Print `message` indented one level.
pub fn detail(message: impl Display) {
    detail_at(1, message);
}

/// Print `message` indented `depth` levels.
pub fn detail_at(depth: usize, message: impl Display) {
    let styled = std::io::stdout().is_terminal() && *GLYPHS_ALLOWED;
    let text = message.to_string();
    emit(depth, false, |level| render_detail(level, &text, styled));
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
    detail_status_fix(depth, status, message, None);
}

/// [`detail_status`] that, for a warning, names the command that clears it in
/// a closing summary.
pub fn detail_status_fix(depth: usize, status: Status, message: impl Display, fix: Option<&str>) {
    let text = message.to_string();
    if status == Status::Warn {
        record_warning(&text, fix);
    }
    emit(depth, status == Status::Warn, |level| {
        format!(
            "{}{} {}",
            indent(level),
            marker(status),
            itemized(&text, level)
        )
    });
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
