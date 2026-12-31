use super::super::*;
use super::{CLOSE_CAP, Config, SegmentPosition, bundled_default_theme, ctx, plain_text};

#[test]
fn directory_format_none_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, theme) = ctx();
    assert!(theme.segments.directory.format.is_none());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Directory {
        cwd: "/home/user/project".to_owned(),
        read_only: false,
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "no format → agent emits nothing");
}

#[test]
fn error_response_renders_empty() {
    let (config, theme) = ctx();
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Error {
        message: "x".into(),
    };
    for dialect in PromptDialect::ALL {
        let got = PromptFormatter::new(dialect)
            .render(&response, &rc)
            .expect("render");
        assert_eq!(got, "", "{dialect:?}: error must render empty");
    }
}

/// Replies with no template to fill render nothing: status and ack.
#[test]
fn non_segment_responses_render_empty() {
    let (config, theme) = ctx();
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let status = Response::AgentStatus(crate::ipc::AgentStatus {
        version: "0".into(),
        protocol_version: 1,
        watched_repos: 0,
        registered_clients: 0,
        cache_entries: 0,
        pid: None,
    });
    for dialect in PromptDialect::ALL {
        for response in [&Response::Ack, &status] {
            let got = PromptFormatter::new(dialect)
                .render(response, &rc)
                .expect("render");
            assert_eq!(got, "", "{dialect:?}: {response:?} must render empty");
        }
    }
}

/// The clock's live-time token reaches each shell unescaped; the literal around it is escaped.
#[test]
fn clock_prompt_token_is_left_for_the_shell_to_expand() {
    use crate::shell::Shell;
    let (config, mut theme) = ctx();
    theme.segments.clock.format = Some(r"[\$ $time](fg:white)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);

    let bash = PromptFormatter::new(PromptDialect::BashPrompt)
        .render(&Response::Clock { shell: Shell::Bash }, &rc)
        .expect("render bash");
    // Each span re-emits its SGR; the token is visible text outside the markers.
    assert!(bash.contains("\\\\$ \\["), "{bash:?}");
    assert!(bash.contains("\\]\\D{%-I:%M %p}\\["), "{bash:?}");

    let zsh = PromptFormatter::new(PromptDialect::ZshPrompt)
        .render(&Response::Clock { shell: Shell::Zsh }, &rc)
        .expect("render zsh");
    assert!(zsh.contains("\\$ %{"), "{zsh:?}");
    assert!(zsh.contains("%}%D{%-I:%M %p}%{"), "{zsh:?}");
}

#[test]
fn directory_text_is_escaped_per_dialect() {
    let (config, mut theme) = ctx();
    theme.segments.directory.format = Some("[$path 100%](fg:green)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Directory {
        cwd: "/w/$(echo X)".to_owned(),
        read_only: false,
    };
    let render = |dialect| {
        PromptFormatter::new(dialect)
            .render(&response, &rc)
            .expect("render")
    };
    let ansi = render(PromptDialect::Ansi);
    assert!(
        ansi.contains("m$(echo X)") && ansi.contains(" 100%"),
        "{ansi:?}"
    );
    let bash = render(PromptDialect::BashPrompt);
    assert!(
        bash.contains("\\]\\\\$(echo X)") && bash.contains(" 100%"),
        "{bash:?}"
    );
    let zsh = render(PromptDialect::ZshPrompt);
    assert!(
        zsh.contains("%}\\$(echo X)") && zsh.contains(" 100%%"),
        "{zsh:?}"
    );
}

#[test]
fn directory_format_some_renders_via_engine() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.directory.format = Some("[$path](bold green)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Directory {
        cwd: "/home/user/project".to_owned(),
        read_only: false,
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert!(
        got.contains("project") || got.contains("/home/user/project"),
        "got {got:?}"
    );
    assert!(got.contains('\x1b'), "expected ANSI escape, got {got:?}");
    assert!(
        got.ends_with("\x1b[0m"),
        "expected trailing reset, got {got:?}"
    );
}

#[test]
fn directory_malformed_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.directory.format = Some("[$path(green)".to_owned()); // unbalanced '['
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Directory {
        cwd: "/tmp".to_owned(),
        read_only: false,
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "broken format → silent fallback → empty");
}

#[test]
fn duration_format_none_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, theme) = ctx();
    assert!(theme.segments.duration.format.is_none());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Duration {
        duration_ms: 2500_u64,
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "no format → agent emits nothing");
}

#[test]
fn duration_format_some_renders_via_engine() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.duration.format = Some("[$duration]($style)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Duration {
        duration_ms: 2500_u64,
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert!(got.contains("2.500s"), "expected '2.500s' in {got:?}");
    assert!(got.contains('\x1b'), "expected ANSI escape, got {got:?}");
    assert!(
        got.ends_with("\x1b[0m"),
        "expected trailing reset, got {got:?}"
    );
}

#[test]
fn duration_malformed_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.duration.format = Some("[$duration(green)".to_owned()); // unbalanced '['
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Duration {
        duration_ms: 1000_u64,
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "broken format → silent fallback → empty");
}

#[test]
fn character_format_none_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, theme) = ctx();
    assert!(theme.segments.character.format.is_none());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Character { success: true };
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "no format → agent emits nothing");
}

#[test]
fn character_format_success_renders_symbol_with_ansi() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.character.format = Some("[$symbol]($style)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Character { success: true };
    let got = formatter.render(&response, &rc).expect("render");
    assert!(got.contains('❯'), "expected ❯ in {got:?}");
    assert!(got.contains('\x1b'), "expected ANSI escape, got {got:?}");
    assert!(
        got.contains("\x1b[32m") || got.contains("32"),
        "expected green color, got {got:?}"
    );
    assert!(
        got.ends_with("\x1b[0m"),
        "expected trailing reset, got {got:?}"
    );
}

#[test]
fn character_format_error_renders_red() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.character.format = Some("[$symbol]($style)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Character { success: false };
    let got = formatter.render(&response, &rc).expect("render");
    assert!(got.contains('❯'), "expected ❯ in {got:?}");
    assert!(
        got.contains("\x1b[31m") || got.contains("31"),
        "expected red color, got {got:?}"
    );
}

#[test]
fn character_malformed_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.character.format = Some("[$symbol(green)".to_owned()); // unbalanced '['
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let response = Response::Character { success: true };
    let got = formatter.render(&response, &rc).expect("render");
    assert_eq!(got, "", "broken format → silent fallback → empty");
}

/// An unset icon falls back to the glyph or the ASCII word, like the shells' local pill.
#[test]
fn status_pill_unset_icon_falls_back_by_show_icons() {
    let mut theme = bundled_default_theme();
    theme.segments.status.ok_icon = None;
    theme.segments.status.fail_icon = None;
    let text = |success, show_icons| {
        let mut config = Config::default();
        config.ui.show_icons = show_icons;
        let rc = RenderContext::new(&config, &theme, SegmentPosition::FIRST);
        plain_text(
            &PromptFormatter::default()
                .render(&Response::ExitStatus { success }, &rc)
                .expect("render"),
        )
    };
    assert_eq!(text(true, true), format!(" ✔ {CLOSE_CAP}"));
    assert_eq!(text(false, true), format!(" ✖ {CLOSE_CAP}"));
    assert_eq!(text(true, false), " ok ");
    assert_eq!(text(false, false), " err ");
}

/// No status `format` → the agent emits nothing and the shell draws the pill.
#[test]
fn status_without_format_emits_empty() {
    let (config, theme) = ctx();
    assert!(theme.segments.status.format.is_none());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
    let got = PromptFormatter::default()
        .render(&Response::ExitStatus { success: true }, &rc)
        .expect("render");
    assert_eq!(got, "");
}

/// The CI icon sits with the branch it reports on, apart from the local counts.
#[test]
fn bundled_git_formats_draw_ci_between_the_icon_and_the_branch() {
    let repo = Response::RepositoryStatus(crate::git::RepositoryStatus {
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
    });
    let mut config = Config::default();
    config.git.ci_enabled = true;
    config.git.icons.ci_passed = crate::config::types::Icon::new("ok").ok();
    for (name, expected) in [
        ("default", "ok  main"),
        ("text", "ok main"),
        ("starship", "ok main"),
    ] {
        let path = format!(
            "{}/../config/themes/{name}.toml",
            env!("CARGO_MANIFEST_DIR")
        );
        let theme = crate::theme::load::load_theme_from_path(std::path::Path::new(&path))
            .expect("bundled theme");
        let rc = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE)
            .with_ci(Some(crate::ci::CiState::Passed));
        let text = plain_text(
            &PromptFormatter::default()
                .render(&repo, &rc)
                .expect("render"),
        );
        assert!(text.contains(expected), "{name}: {text:?}");
    }
}
