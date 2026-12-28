use super::super::*;
use super::{
    CLOSE_CAP, Config, LAST_CAP, OPEN_CAP, SegmentPosition, ThemeConfig, bundled_default_theme,
    default_theme_text, rust_response,
};

/// `render_or_warn` must neither propagate the error nor panic, and must
/// not pass a failure off as a template that rendered to nothing.
#[test]
fn render_or_warn_takes_warn_and_empty_branch_on_error() {
    let error = crate::template::TemplateError::Unbalanced {
        delimiter: '[',
        position: 3,
    };
    let got: Option<String> = render_or_warn("directory segment", Err(error));
    assert_eq!(got, None, "an error yields no segment");
}

#[test]
fn render_or_warn_passes_through_ok_value_unchanged() {
    let got = render_or_warn("directory segment", Ok("rendered".to_owned()));
    assert_eq!(
        got.as_deref(),
        Some("rendered"),
        "Ok(value) must pass through unchanged"
    );
    assert_eq!(
        render_or_warn("status segment", Ok(String::new())).as_deref(),
        Some(""),
        "a template that rendered to nothing is not a failure"
    );
}

/// Every templated `Response` variant with a position-independent payload.
fn separator_bearing_responses() -> Vec<Response> {
    use crate::shell::Shell;
    vec![
        Response::RepositoryStatus(crate::git::RepositoryStatus {
            branch: "main".to_owned(),
            ahead: 0,
            behind: 0,
            ahead_capped: false,
            behind_capped: false,
            staged: 0,
            unstaged: 0,
            untracked: 0,
            conflicts: 0,
            state: crate::git::RepositoryState::Clean,
            stash_count: 0,
            detached: false,
            stale_error: false,
            rebase_progress: None,
        }),
        rust_response(),
        Response::Directory {
            cwd: "/home/user/project".to_owned(),
            read_only: false,
        },
        Response::Clock { shell: Shell::Fish },
        Response::Duration { duration_ms: 5000 },
        Response::Character { success: true },
    ]
}

/// Default theme with a `$sep_close` character format so every variant can draw caps.
fn default_theme_with_terminal_caps() -> ThemeConfig {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../config/themes/default.toml");
    let mut theme = crate::theme::load::load_theme_from_path(std::path::Path::new(path))
        .expect("default theme");
    let cap = "([$sep_close](fg:white bg:default))";
    theme.segments.character.format = Some(format!("[$symbol](fg:green){cap}"));
    theme
}

fn has_private_use(text: &str) -> bool {
    text.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c))
}

/// `ui.show_icons = false` must emit no Nerd Font caps.
#[test]
fn show_icons_false_renders_no_private_use_glyphs() {
    use crate::formatter::{Format, create_formatter};
    let theme = default_theme_with_terminal_caps();
    let formatter = create_formatter(Format::Ansi);
    let positions = [
        SegmentPosition::FIRST,
        SegmentPosition::MIDDLE,
        SegmentPosition::LAST,
        SegmentPosition::ONLY,
    ];
    for show_icons in [true, false] {
        let mut config = Config::default();
        config.ui.show_icons = show_icons;
        for response in separator_bearing_responses() {
            for position in positions {
                let rc = RenderContext::new(&config, &theme, position);
                let out = formatter.render(&response, &rc).expect("render");
                assert!(
                    !out.is_empty(),
                    "{response:?} at {position:?} must render something"
                );
                if !show_icons {
                    assert!(
                        !has_private_use(&out),
                        "show_icons=false: {response:?} at {position:?} leaked a \
                             private-use glyph: {out:?}"
                    );
                }
            }
            // Control: with icons on, the cap is really drawn at LAST.
            if show_icons {
                let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
                let out = formatter.render(&response, &rc).expect("render");
                assert!(
                    has_private_use(&out),
                    "show_icons=true control: {response:?} at LAST drew no cap: {out:?}"
                );
            }
        }
    }
}

/// Status draws the same pill as the clock: one leading space inside it, no
/// opening cap when first, the cap otherwise.
#[test]
fn default_theme_pills_have_one_leading_space_and_position_caps() {
    let theme = bundled_default_theme();
    let ok_icon = theme.segments.status.ok_icon.as_deref().unwrap().to_owned();
    let responses = [(Response::ExitStatus { success: true }, ok_icon)];
    for (response, content) in &responses {
        let at = |position| default_theme_text(response, &theme, position);
        assert_eq!(
            at(SegmentPosition::FIRST),
            format!(" {content} {CLOSE_CAP}"),
            "{response:?} first: no opening cap"
        );
        assert_eq!(
            at(SegmentPosition::MIDDLE),
            format!("{OPEN_CAP} {content} {CLOSE_CAP}"),
            "{response:?} middle: opening cap"
        );
        assert_eq!(
            at(SegmentPosition::LAST),
            format!("{OPEN_CAP} {content}{LAST_CAP}"),
            "{response:?} last: closing half circle"
        );
        assert_eq!(
            at(SegmentPosition::ONLY),
            format!(" {content}{LAST_CAP}"),
            "{response:?} only: no opening cap, closing half circle"
        );
    }
}

/// The pill's colors follow the outcome: ok_* on success, fail_* otherwise.
#[test]
fn status_pill_colors_follow_the_exit_outcome() {
    let mut theme = bundled_default_theme();
    theme.segments.status.ok_bg_color = crate::config::types::ColorSpec::new("cyan").unwrap();
    theme.segments.status.fail_bg_color = crate::config::types::ColorSpec::new("magenta").unwrap();
    let config = Config::default();
    let render = |success| {
        let rc = RenderContext::new(&config, &theme, SegmentPosition::ONLY);
        PromptFormatter::default()
            .render(&Response::ExitStatus { success }, &rc)
            .expect("render")
    };
    // 46 = cyan background, 45 = magenta background.
    assert!(render(true).contains("46"), "ok bg: {:?}", render(true));
    assert!(render(false).contains("45"), "fail bg: {:?}", render(false));
}
