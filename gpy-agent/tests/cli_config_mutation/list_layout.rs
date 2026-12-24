//! `gpy enable` and `gpy disable` keep the comments and line layout of a
//! hand-formatted `ui.enabled_segments` list.

use super::{isolated_dirs, run_gpy, stderr_of, write_xdg_config};
use std::fs;

const LIST: &str = r#"[ui]
# order matters
enabled_segments = [
  "clock",      # wall time, keep first
  # "duration", # too noisy at work, re-enable at home
  "language",
  "git",        # must stay last
]
"#;

/// Run `gpy args` against a config holding `before` and return the file after.
fn config_after(before: &str, args: &[&str]) -> String {
    let (temp, home, xdg) = isolated_dirs();
    let path = write_xdg_config(&xdg, before);
    let output = run_gpy(args, &home, &xdg, None, temp.path());
    assert!(output.status.success(), "{args:?}: {}", stderr_of(&output));
    fs::read_to_string(path).unwrap()
}

#[test]
fn enable_appends_one_line_to_a_commented_list() {
    let expected = LIST.replace("# must stay last\n", "# must stay last\n  \"status\",\n");
    assert_eq!(config_after(LIST, &["enable", "status"]), expected);
}

#[test]
fn enable_inserts_a_line_at_the_canonical_position() {
    let expected = LIST.replace("  \"git\",", "  \"directory\",\n  \"git\",");
    assert_eq!(config_after(LIST, &["enable", "directory"]), expected);
}

#[test]
fn disable_drops_the_line_and_keeps_the_next_comment() {
    let expected = LIST.replace("  \"clock\",      # wall time, keep first\n", "");
    assert_eq!(config_after(LIST, &["disable", "clock"]), expected);
}

#[test]
fn disable_of_the_last_element_keeps_the_bracket_on_its_own_line() {
    let expected = LIST.replace("  \"git\",        # must stay last\n", "");
    assert_eq!(config_after(LIST, &["disable", "git"]), expected);
}

#[test]
fn enable_of_an_enabled_segment_leaves_the_file_alone() {
    assert_eq!(config_after(LIST, &["enable", "git"]), LIST);
}

#[test]
fn enable_keeps_a_one_line_list_on_one_line() {
    assert_eq!(
        config_after(
            "[ui]\nenabled_segments = [\"clock\", \"git\"]\n",
            &["enable", "status"]
        ),
        "[ui]\nenabled_segments = [\"clock\", \"git\", \"status\"]\n"
    );
}
