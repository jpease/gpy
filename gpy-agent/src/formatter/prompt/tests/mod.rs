#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

use super::*;
use crate::config::Config;
use crate::formatter::SegmentPosition;
use crate::theme::ThemeConfig;

fn ctx() -> (Config, ThemeConfig) {
    (Config::default(), ThemeConfig::default())
}

fn rust_response() -> Response {
    Response::Language {
        languages: vec![LanguageInfo {
            name: "Rust".to_owned(),
            version: Some("1.75.0".to_owned()),
            color: crate::config::types::ColorSpec::new("#dea584").unwrap(),
        }],
    }
}

/// The bundled default theme, whose pills all come from agent-side formats.
fn bundled_default_theme() -> ThemeConfig {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../config/themes/default.toml");
    crate::theme::load::load_theme_from_path(std::path::Path::new(path)).expect("default theme")
}

/// Rendered text with the SGR sequences removed.
fn plain_text(ansi: &str) -> String {
    let mut text = String::new();
    let mut chars = ansi.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for escape_char in chars.by_ref() {
                if escape_char == 'm' {
                    break;
                }
            }
        } else {
            text.push(c);
        }
    }
    text
}

const OPEN_CAP: char = '\u{e0ba}';
const CLOSE_CAP: char = '\u{e0bc}';
const LAST_CAP: char = '\u{e0b4}';

/// Plain text of `response` rendered with the default theme at `position`.
fn default_theme_text(
    response: &Response,
    theme: &ThemeConfig,
    position: SegmentPosition,
) -> String {
    let config = Config::default();
    let rc = RenderContext::new(&config, theme, position);
    let ansi = PromptFormatter::default()
        .render(response, &rc)
        .expect("render");
    plain_text(&ansi)
}

mod git;
mod language;
mod rendering;
mod segments;
