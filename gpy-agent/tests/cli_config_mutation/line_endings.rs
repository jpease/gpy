//! Commands that save `config.toml` keep its line endings and byte order mark,
//! and do not write it when no value changes.

use super::{isolated_dirs, run_gpy, stderr_of, write_xdg_config};
use std::fs;

const CRLF: &str = "# mine\r\n[ui]\r\ntheme = 'default' # c\r\nenabled_segments = [\"git\"]\r\n";

/// Run `gpy args` against a config holding `before` and return the file after.
fn config_after(before: &str, args: &[&str]) -> String {
    let (temp, home, xdg) = isolated_dirs();
    let path = write_xdg_config(&xdg, before);
    let output = run_gpy(args, &home, &xdg, None, temp.path());
    assert!(output.status.success(), "{args:?}: {}", stderr_of(&output));
    fs::read_to_string(path).unwrap()
}

fn bare_lf(text: &str) -> usize {
    text.matches('\n')
        .count()
        .saturating_sub(text.matches("\r\n").count())
}

#[test]
fn a_command_that_changes_no_value_leaves_a_crlf_file_alone() {
    for args in [
        &["enable", "git"][..],
        &["config", "set", "ui.theme", "default"][..],
    ] {
        assert_eq!(config_after(CRLF, args), CRLF, "{args:?}");
    }
}

#[test]
fn an_edit_of_a_crlf_file_changes_only_that_value() {
    assert_eq!(
        config_after(CRLF, &["config", "set", "ui.theme", "text"]),
        CRLF.replace("'default'", "\"text\"")
    );
}

#[test]
fn a_table_added_to_a_crlf_file_ends_its_lines_in_crlf() {
    let written = config_after(CRLF, &["config", "set", "git.timeout_seconds", "3"]);
    assert!(written.contains("[git]\r\n"), "{written:?}");
    assert_eq!(bare_lf(&written), 0, "{written:?}");
}

#[test]
fn a_table_added_to_an_lf_file_adds_no_carriage_return() {
    let written = config_after(
        &CRLF.replace('\r', ""),
        &["config", "set", "git.timeout_seconds", "3"],
    );
    assert!(!written.contains('\r'), "{written:?}");
}

#[test]
fn a_byte_order_mark_survives_an_edit() {
    let before = format!("\u{feff}{CRLF}");
    assert_eq!(
        config_after(&before, &["config", "set", "ui.theme", "text"]),
        before.replace("'default'", "\"text\"")
    );
    assert_eq!(config_after(&before, &["enable", "git"]), before);
}

#[test]
fn enable_keeps_the_comments_and_crlf_of_a_multi_line_list() {
    let before =
        "[ui]\r\nenabled_segments = [\r\n  \"clock\", # first\r\n  # off\r\n  \"git\",\r\n]\r\n";
    assert_eq!(
        config_after(before, &["enable", "status"]),
        before.replace("\"git\",\r\n", "\"git\",\r\n  \"status\",\r\n")
    );
}
