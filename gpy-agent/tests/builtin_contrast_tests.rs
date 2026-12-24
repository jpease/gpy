//! Text on every colored segment is readable in each builtin theme and palette.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "helpers fail the test on an unreadable theme or palette"
)]

use gpy_agent::palette::PaletteConfig;
use gpy_agent::template::{Color, Palette};
use std::path::{Path, PathBuf};

/// WCAG's minimum for large text and interface components.
const MIN_CONTRAST: f64 = 3.0;

fn config_files(kind: &str) -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../config")
        .join(kind);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .map(|path| (stem(&path), std::fs::read_to_string(&path).expect("read")))
        .collect();
    files.sort();
    files
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|name| name.to_str())
        .expect("UTF-8 file name")
        .to_owned()
}

type Rgb = [u8; 3];

/// WCAG relative luminance.
fn luminance(color: Rgb) -> f64 {
    let [red, green, blue] = color.map(|channel| {
        let share = f64::from(channel) / 255.0_f64;
        if share <= 0.039_28_f64 {
            share / 12.92_f64
        } else {
            ((share + 0.055_f64) / 1.055_f64).powf(2.4_f64)
        }
    });
    0.0722_f64.mul_add(blue, 0.2126_f64.mul_add(red, 0.7152_f64 * green))
}

fn contrast(text: Rgb, background: Rgb) -> f64 {
    let (text_lum, bg_lum) = (luminance(text), luminance(background));
    (text_lum.max(bg_lum) + 0.05_f64) / (text_lum.min(bg_lum) + 0.05_f64)
}

/// `(where, text role, background role)` for each colored background of a theme.
/// A variant without its own text color uses the segment's. A segment with a
/// transparent `bg_color` draws its roles as text on the terminal background.
fn colored_pairs(content: &str) -> Vec<(String, String, String)> {
    let theme: toml::Table = toml::from_str(content).expect("theme parses");
    let segments = theme.get("segments").and_then(toml::Value::as_table);
    let mut pairs = Vec::new();
    for (segment, keys) in segments.expect("theme has segments") {
        let get = |key: &str| keys.get(key).and_then(toml::Value::as_str);
        if get("bg_color") == Some("transparent") {
            continue;
        }
        for key in keys.as_table().expect("segment table").keys() {
            let Some(variant) = key.strip_suffix("bg_color") else {
                continue;
            };
            let bg = get(key).expect("a color is a string");
            if bg == "transparent" {
                continue;
            }
            let text = get(&format!("{variant}text_color"))
                .or_else(|| get("text_color"))
                .unwrap_or_else(|| panic!("{segment}.{key} has no text color"));
            pairs.push((format!("{segment}.{key}"), text.to_owned(), bg.to_owned()));
        }
    }
    pairs
}

fn rgb(palette: &Palette, role: &str) -> Option<Rgb> {
    match palette.get(role) {
        Some(Color::Rgb { r, g, b }) => Some([r, g, b]),
        _ => None,
    }
}

#[test]
fn text_on_colored_segments_is_readable_in_every_builtin_theme_and_palette() {
    let themes = config_files("themes");
    let mut unreadable = Vec::new();
    let mut checked_palettes = 0_usize;
    for (palette_name, content) in config_files("palettes") {
        let palette = toml::from_str::<PaletteConfig>(&content)
            .unwrap_or_else(|e| panic!("{palette_name} parses: {e}"))
            .to_template_palette();
        // `default` and `starship` name the terminal's own colors.
        if rgb(&palette, "black").is_none() {
            assert!(
                ["default", "starship"].contains(&palette_name.as_str()),
                "{palette_name} defines no RGB black"
            );
            continue;
        }
        checked_palettes += 1_usize;
        for (theme_name, theme) in &themes {
            let pairs = colored_pairs(theme);
            assert!(
                theme_name == "starship" || pairs.len() > 20,
                "{theme_name}: found only {} colored segments",
                pairs.len()
            );
            for (at, text, bg) in pairs {
                let color = |role: &str| {
                    rgb(&palette, role).unwrap_or_else(|| panic!("{palette_name}: no RGB {role}"))
                };
                let ratio = contrast(color(&text), color(&bg));
                if ratio < MIN_CONTRAST {
                    unreadable.push(format!(
                        "{theme_name} + {palette_name}: {at}: {text} on {bg} is {ratio:.1}:1"
                    ));
                }
            }
        }
    }
    assert!(checked_palettes > 0_usize, "no palette was checked");
    assert!(
        unreadable.is_empty(),
        "below {MIN_CONTRAST}:1:\n{}",
        unreadable.join("\n")
    );
}
