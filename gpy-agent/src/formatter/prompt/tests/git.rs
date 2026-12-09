use super::super::*;
use super::{SegmentPosition, ctx};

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
