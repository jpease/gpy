use super::super::*;
use super::{Config, SegmentPosition, ThemeConfig, ctx, plain_text};

/// A rebase with every kind of change, a diverged branch and a stash.
fn busy_status() -> crate::git::RepositoryStatus {
    crate::git::RepositoryStatus {
        branch: "main".to_owned(),
        ahead: 2,
        behind: 1,
        ahead_capped: false,
        behind_capped: false,
        staged: 1,
        unstaged: 2,
        untracked: 3,
        conflicts: 4,
        state: crate::git::RepositoryState::Rebasing,
        stash_count: 5,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    }
}

/// `status` drawn with the `[segments.git]` table `git`.
fn draw(git: &str, status: crate::git::RepositoryStatus, dialect: PromptDialect) -> String {
    let mut theme = ThemeConfig::default();
    theme.segments.git = toml::from_str(git).expect("git table");
    let config = Config::default();
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    PromptFormatter::new(dialect)
        .render(&Response::RepositoryStatus(status), &rc)
        .expect("render")
}

/// Every drawn character with the SGR parameters in effect.
fn styled_chars(ansi: &str) -> Vec<(String, char)> {
    let mut out = Vec::new();
    let mut sgr = String::new();
    let mut chars = ansi.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            sgr = chars
                .by_ref()
                .skip(1)
                .take_while(|escape| *escape != 'm')
                .collect();
        } else {
            out.push((sgr.clone(), c));
        }
    }
    out
}

#[test]
fn each_text_color_key_recolors_only_its_own_element() {
    const FORMAT: &str =
        "format = '[$symbol $branch $state $ahead_behind $status $stash]($style)'\n";
    let chars = |keys: &str, conflicts| {
        let status = crate::git::RepositoryStatus {
            conflicts,
            ..busy_status()
        };
        styled_chars(&draw(
            &format!("{FORMAT}{keys}"),
            status,
            PromptDialect::Ansi,
        ))
    };
    // `$state` is empty while there are conflicts.
    for (key, element, conflicts) in [
        ("branch_text_color", "main", 4),
        ("state_text_color", "↻ REBASING", 0),
        ("arrows_text_color", "↑2↓1", 4),
        ("staged_text_color", "✚1", 4),
        ("unstaged_text_color", "✱2", 4),
        ("untracked_text_color", "?3", 4),
        ("conflicts_indicator_text_color", "✖4", 4),
    ] {
        let plain = chars("", conflicts);
        let colored = chars(&format!("{key} = \"#010203\"\n"), conflicts);
        assert_eq!(colored.len(), plain.len(), "{key} changed the text");
        let changed: Vec<&(String, char)> = colored
            .iter()
            .zip(&plain)
            .filter_map(|(now, before)| (now != before).then_some(now))
            .collect();
        assert_eq!(
            changed.iter().map(|(_, c)| c).collect::<String>(),
            element,
            "{key}"
        );
        assert!(
            changed.iter().all(|(sgr, _)| sgr == "38;2;1;2;3;40"),
            "{key} keeps the background: {changed:?}"
        );
    }
}

#[test]
fn a_colored_element_keeps_the_state_attributes() {
    let status = crate::git::RepositoryStatus {
        conflicts: 0,
        state: crate::git::RepositoryState::Dirty,
        ..busy_status()
    };
    let got = draw(
        "format = '[$status]($style)'\nstaged_text_color = \"#010203\"\n[git_style]\nmodified = \"bold\"\n",
        status,
        PromptDialect::Ansi,
    );
    assert_eq!(
        got,
        "\x1b[1;38;2;1;2;3;40m✚1\x1b[1;37;40m✱2\x1b[1;37;40m?3\x1b[0m"
    );
}

/// The `starship` theme spells its status style out instead of using `$style`.
#[test]
fn a_text_color_key_overrides_a_literal_group_style() {
    let status = crate::git::RepositoryStatus {
        untracked: 0,
        conflicts: 0,
        ..busy_status()
    };
    let got = draw(
        "format = '([\\[$status$ahead_behind\\]](bold red) )'\nstaged_text_color = \"green\"\n",
        status,
        PromptDialect::Ansi,
    );
    let red = |text: &str| format!("\x1b[1;31m{text}");
    assert_eq!(
        got,
        format!(
            "{}\x1b[1;32m✚1{}{}{}\x1b[0m ",
            red("["),
            red("✱2"),
            red("↑2↓1"),
            red("]")
        )
    );
}

#[test]
fn a_colored_element_is_marked_zero_width_in_each_dialect() {
    let git = "format = '[$status]($style)'\nstaged_text_color = \"#010203\"\n";
    let status = crate::git::RepositoryStatus {
        untracked: 0,
        conflicts: 0,
        ..busy_status()
    };
    let draw_in = |dialect| draw(git, status.clone(), dialect);
    let ansi = draw_in(PromptDialect::Ansi);
    assert_eq!(plain_text(&ansi), "✚1✱2");
    assert_eq!(ansi, "\x1b[38;2;1;2;3;40m✚1\x1b[37;40m✱2\x1b[0m");
    assert_eq!(
        draw_in(PromptDialect::ZshPrompt),
        "%{\x1b[38;2;1;2;3;40m%}✚1%{\x1b[37;40m%}✱2%{\x1b[0m%}"
    );
    assert_eq!(
        draw_in(PromptDialect::BashPrompt),
        "\\[\x1b[38;2;1;2;3;40m\\]✚1\\[\x1b[37;40m\\]✱2\\[\x1b[0m\\]"
    );
}

#[test]
fn git_without_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, theme) = ctx();
    assert!(theme.segments.git.format.is_none());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let status = crate::git::RepositoryStatus {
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
    };
    let response = Response::RepositoryStatus(status);
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "no format → empty");
}

#[test]
fn git_malformed_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.git.format = Some("on [$branch(green)".to_owned()); // unbalanced
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let status = crate::git::RepositoryStatus {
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
    };
    let response = Response::RepositoryStatus(status);
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "broken format → silent empty");
}

#[test]
fn format_some_renders_via_engine() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.git.format = Some("on [$branch](bold green)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let status = crate::git::RepositoryStatus {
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
    };
    let response = Response::RepositoryStatus(status);
    let got = formatter.render(&response, &rc).expect("render");
    // "on " is literal; "main" is bold green; one trailing reset.
    assert_eq!(got, "on \x1b[1;32mmain\x1b[0m");
}

#[test]
fn style_indirection_renders_via_engine() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.git.format = Some("[$branch]($style)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let status = crate::git::RepositoryStatus {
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
    };
    let response = Response::RepositoryStatus(status);
    let got = formatter.render(&response, &rc).expect("render");
    assert!(got.contains("main"), "expected branch name, got {got:?}");
    assert!(
        got.contains('\u{1b}'),
        "expected an ANSI escape, got {got:?}"
    );
}

#[test]
fn git_format_resolves_through_attached_palette() {
    use crate::template::{Color, Palette};
    use std::collections::HashMap;

    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.git.format = Some("[$branch](fg:accent)".to_owned());
    let mut map = HashMap::new();
    map.insert(
        "accent".to_owned(),
        Color::Rgb {
            r: 10,
            g: 20,
            b: 30,
        },
    );
    let rc =
        RenderContext::new(&config, &theme, SegmentPosition::LAST).with_palette(Palette::new(map));
    let status = crate::git::RepositoryStatus {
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
    };
    let response = Response::RepositoryStatus(status);
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "\x1b[38;2;10;20;30mmain\x1b[0m");
}
