//! Tests for `ThemeManager` functionality
//!
//! # Test Isolation
//!
//! These tests point the process-global `XDG_CONFIG_HOME` (and related keys)
//! at temp directories through [`EnvGuard`], and run `#[serial]` so no two
//! tests observe each other's environment.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

#[path = "../common/env_guard.rs"]
mod env_guard;
#[path = "../common/sigurg.rs"]
mod sigurg;
#[path = "../common/wait.rs"]
mod wait;

use env_guard::EnvGuard;
use gpy_agent::theme::ThemeManager;
use serial_test::serial;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;
use wait::wait_until;

/// The prompt values of `manager`'s theme under the default config.
fn values(manager: &ThemeManager) -> HashMap<String, String> {
    gpy_agent::theme::export::prompt_shell_values(
        &manager.get(),
        &gpy_agent::config::Config::default(),
        &gpy_agent::template::Palette::default(),
    )
}

// Helper to create a test theme file
fn create_test_theme_toml(dir: &Path, theme_name: &str, content: &str) -> PathBuf {
    let themes_dir = dir.join("themes");
    fs::create_dir_all(&themes_dir).unwrap();

    let theme_path = themes_dir.join(format!("{theme_name}.toml"));
    fs::write(&theme_path, content).unwrap();

    theme_path
}

const MINIMAL_THEME: &str = r##"
[ui]
root_prompt_icon = "#"

[segments.character]
success_symbol = "❯"
[segments.clock]
bg_color = "blue"
text_color = "white"

[segments.directory]
bg_color = "cyan"
text_color = "black"

[segments.duration]
bg_color = "yellow"
text_color = "black"
show_if_exceeds_ms = 5000

[segments.status]
ok_bg_color = "green"
ok_text_color = "white"
fail_bg_color = "red"
fail_text_color = "white"

[segments.git]
clean_bg_color = "green"
clean_text_color = "black"
dirty_bg_color = "yellow"
dirty_text_color = "black"

[segments.language]
bg_color = "magenta"
text_color = "white"
"##;

const CUSTOM_THEME: &str = r#"
[ui]
root_prompt_icon = "⚡"
root_prompt_color = "red"

[segments.character]
success_symbol = "→"
success_color = "cyan"
[segments.clock]
bg_color = "magenta"
text_color = "yellow"
time_format = "%H:%M:%S"
show_seconds = true

[segments.directory]
bg_color = "blue"
text_color = "white"

[segments.duration]
bg_color = "bright_yellow"
text_color = "black"
show_if_exceeds_ms = 1000
icon = "⏱"

[segments.status]
ok_bg_color = "green"
ok_text_color = "white"
ok_icon = "✓"
fail_bg_color = "red"
fail_text_color = "white"
fail_icon = "✗"

[segments.git]
clean_bg_color = "green"
clean_text_color = "black"
dirty_bg_color = "yellow"
dirty_text_color = "black"

[segments.language]
bg_color = "magenta"
text_color = "white"
"#;

const PLUGIN_SEGMENT_THEME: &str = r##"
[ui]
root_prompt_icon = "⚡"

[segments.character]
success_symbol = "→"
[segments.clock]
bg_color = "black"
text_color = "white"

[segments.directory]
bg_color = "blue"
text_color = "white"

[segments.duration]
bg_color = "yellow"
text_color = "black"
show_if_exceeds_ms = 1000

[segments.status]
ok_bg_color = "green"
ok_text_color = "white"
fail_bg_color = "red"
fail_text_color = "white"

[segments.git]
clean_bg_color = "green"
clean_text_color = "black"
dirty_bg_color = "yellow"
dirty_text_color = "black"

[segments.language]
bg_color = "magenta"
text_color = "white"

[segments.k8s]
bg_color = "#073642"
text_color = "white"
icon = "⎈"
prod_bg_color = "#326ce5"
prod_text_color = "#aaaaaa"

[segments.my-seg]
bg_color = "cyan"
text_color = "black"
"##;

mod loading;
mod reload;
mod values;
