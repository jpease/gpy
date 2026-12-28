//! [`Render`] units that need no shell, agent or files: the root prompt.

use super::link::Link;
use super::vars::ShellVars;
use super::{Dialect, PromptArgs, Render};
use crate::config::Config;
use crate::ipc::Response;
use crate::template::Palette;
use crate::theme::ThemeConfig;
use std::collections::HashMap;
use std::path::PathBuf;

/// Draw a prompt with no segments, as root or not, for exit `status`.
fn draw(theme: &ThemeConfig, is_root: bool, status: i32) -> (String, String) {
    let mut config = Config::default();
    config.ui.enabled_segments.clear();
    config.ui.transient_prompt = false;
    let vars = ShellVars::new(HashMap::from([
        ("__icon_root_prompt".to_owned(), "#".to_owned()),
        ("__root_prompt_color".to_owned(), "magenta".to_owned()),
        ("__gpy_add_newline".to_owned(), "0".to_owned()),
    ]));
    let mut render = Render {
        dialect: Dialect::Fish,
        link: Link::new(false, 1),
        config: &config,
        theme,
        palette: Palette::default(),
        vars,
        args: PromptArgs {
            status,
            duration_ms: None,
            pid: 1,
            cmd: String::new(),
            instance: String::new(),
            hook_start_us: None,
            final_line: false,
        },
        pwd: PathBuf::from("/"),
        canonical: None,
        git_root: None,
        reader: super::language::Reader::default(),
        memo: super::visible::Memo::default(),
        slow_probes: std::cell::RefCell::default(),
        scripts: None,
        oneshot_used: false,
        is_root,
        phases: &super::phases::Phases::off(),
    };
    let character = render.render_response(
        &Response::Character {
            success: status == 0_i32,
        },
        super::pill::Place {
            is_last: true,
            is_first: false,
        },
        "black",
    );
    (render.prompt().prompt, character)
}

/// Draw `segments` after a command that exited with `status`, in `/`, with
/// the values `theme` exports to the shells and no leading newline.
fn draw_segments(theme: &ThemeConfig, segments: &[&str], status: i32) -> String {
    draw_with_icons(theme, segments, status, false)
}

/// [`draw_segments`] with `ui.show_icons` as given: the caps are icons.
fn draw_with_icons(theme: &ThemeConfig, segments: &[&str], status: i32, icons: bool) -> String {
    let mut config = Config::default();
    config.ui.enabled_segments = segments.iter().map(|&name| name.to_owned()).collect();
    config.ui.transient_prompt = false;
    config.ui.show_icons = icons;
    let palette = Palette::default();
    let mut values = crate::theme::export::prompt_shell_values(theme, &config, &palette);
    values.insert("__gpy_add_newline".to_owned(), "0".to_owned());
    let mut render = Render {
        dialect: Dialect::Fish,
        link: Link::new(false, 1),
        config: &config,
        theme,
        palette,
        vars: ShellVars::new(values),
        args: PromptArgs {
            status,
            duration_ms: None,
            pid: 1,
            cmd: String::new(),
            instance: String::new(),
            hook_start_us: None,
            final_line: false,
        },
        pwd: PathBuf::from("/"),
        canonical: None,
        git_root: None,
        reader: super::language::Reader::default(),
        memo: super::visible::Memo::default(),
        slow_probes: std::cell::RefCell::default(),
        scripts: None,
        oneshot_used: false,
        is_root: false,
        phases: &super::phases::Phases::off(),
    };
    render.prompt().prompt
}

/// The default theme with `[segments.status]` taking `format`, and an
/// empty `ok_icon`.
fn theme_with_status(format: &str) -> ThemeConfig {
    let mut theme = (*crate::theme::ThemeManager::builtin("default")
        .expect("the default builtin theme loads")
        .get())
    .clone();
    theme.segments.status.format = Some(format.to_owned());
    theme.segments.status.ok_icon = Some(String::new().parse().expect("an empty icon"));
    theme
}

/// A status format whose conditional group holds only the symbol.
const QUIET_STATUS: &str = "([ $symbol]($style))";

/// A `status` template that renders to nothing draws nothing: no blank
/// pill after a successful command, and the failure symbol after a failed
/// one.
#[test]
fn a_status_format_that_renders_to_nothing_hides_the_segment() {
    let theme = theme_with_status(QUIET_STATUS);

    let ok = draw_segments(&theme, &["status"], 0);
    assert_eq!(ok, draw_segments(&theme, &[], 0), "a blank pill was drawn");

    let failed = draw_segments(&theme, &["status"], 1);
    assert_ne!(failed, draw_segments(&theme, &[], 1));
    assert!(failed.contains("err"), "no failure symbol: {failed:?}");
}

/// A `status` template that fails still shows the exit status, as the
/// local pill, and warns once.
#[test]
fn a_status_format_that_fails_draws_the_local_pill_and_warns_once() {
    let theme = theme_with_status("[$symbol](nope)");

    let (drawn, warnings) =
        crate::debug::capture_warnings(|| draw_segments(&theme, &["status"], 1));

    assert_ne!(drawn, draw_segments(&theme, &[], 1), "nothing drawn");
    assert!(drawn.contains("err"), "no failure symbol: {drawn:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

/// A hidden `status` takes no place: the segment before it is the last one
/// and closes with the last-segment cap.
#[test]
fn a_hidden_status_leaves_the_last_cap_to_its_neighbour() {
    let theme = theme_with_status(QUIET_STATUS);

    let hidden = draw_with_icons(&theme, &["directory", "status"], 0, true);

    assert_eq!(hidden, draw_with_icons(&theme, &["directory"], 0, true));
    assert!(hidden.contains('\u{e0b4}'), "no last cap: {hidden:?}");
}

/// As root the prompt ends in the theme's root symbol in its root colour
/// (`__icon_root_prompt`, `__root_prompt_color`), never the `character`
/// segment; otherwise the `character` segment is the whole tail.
#[test]
fn root_draws_the_root_symbol_instead_of_the_character() {
    let theme = crate::theme::ThemeManager::builtin("default")
        .expect("the default builtin theme loads")
        .get();
    for status in [0_i32, 1_i32] {
        let (root, character) = draw(&theme, true, status);
        assert!(
            root.ends_with("\u{1b}[35;49m# \u{1b}[0m"),
            "root prompt (exit {status}) should end in a magenta `#`: {root:?}"
        );
        assert!(
            !character.is_empty() && !root.contains(&character),
            "root prompt (exit {status}) should not draw the character segment {character:?}: {root:?}"
        );

        let (user, user_character) = draw(&theme, false, status);
        assert_eq!(
            user, user_character,
            "a non-root prompt (exit {status}) is the character segment alone"
        );
        assert!(!user.contains('#'), "no root symbol for a user: {user:?}");
    }
}

#[test]
fn no_colour_drops_the_zero_width_markers_around_a_colour_only_sequence() {
    use super::Rendered;
    use crate::formatter::ColorDepth;

    let prompt = |text: &str| Rendered {
        prompt: text.to_owned(),
        tail: String::new(),
    };
    let bash = prompt("\\[\x1b[38;2;1;2;3m\\]dir\\[\x1b[0m\\]").fit(ColorDepth::Mono);
    assert_eq!(
        bash.prompt, "dir\\[\x1b[0m\\]",
        "the reset still pairs its markers"
    );
    let zsh = prompt("%{\x1b[48;2;1;2;3m%}dir").fit(ColorDepth::Mono);
    assert_eq!(zsh.prompt, "dir");
    let kept = prompt("\\[\x1b[38;2;1;2;3m\\]dir").fit(ColorDepth::Ansi16);
    assert_eq!(kept.prompt, "\\[\x1b[30m\\]dir", "{kept:?}");
}
