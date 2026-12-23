//! Maps git repository state to Starship-exact template variables
//! (`git_branch`/`git_status`) so imported Starship `format` strings work verbatim.

use crate::ci::CiState;
use crate::config::defaults::BRANCH_GLYPH;
use crate::config::{Config, GitIconKind, GitIconSet, GitIcons};
use crate::formatter::chrome::SegmentChrome;
use crate::formatter::separator::Glyphs;
use crate::formatter::{SegmentPosition, truncate_branch};
use crate::git::RepositoryStatus;
use crate::template::{Color, StyledPiece, VariableResolver, parse_color};
use crate::theme::{GitState, GitTextElement, ThemeConfig};
use std::sync::LazyLock;

/// The built-in icon tables with no `[git.icons]` overrides, the fallback for
/// an icon that `ui.show_icons = false` has to drop.
static BUILTIN_ICONS: LazyLock<GitIcons> = LazyLock::new(GitIcons::default);

/// Resolves Starship-exact git variable names from repository state.
pub struct GitResolver<'a> {
    status: &'a RepositoryStatus,
    config: &'a Config,
    theme: &'a ThemeConfig,
    state: GitState,
    chrome: SegmentChrome<'a>,
    ci: Option<CiState>,
}

impl<'a> GitResolver<'a> {
    /// Build a resolver for one git segment render, styled for `state`.
    #[must_use]
    pub fn new(
        status: &'a RepositoryStatus,
        state: GitState,
        config: &'a Config,
        theme: &'a ThemeConfig,
        pos: SegmentPosition,
    ) -> Self {
        let git_theme = &theme.segments.git;
        // Git formats have no `$attr` slot, so the state's attribute leads `$style`.
        let chrome = SegmentChrome::pill(
            pos,
            Glyphs::from(&config.ui),
            git_theme.state_color(state),
            git_theme.get_bg_color(state),
        )
        .with_attrs(git_theme.get_style(state));
        Self {
            status,
            config,
            theme,
            state,
            chrome,
            ci: None,
        }
    }

    /// Attach the CI state of the checked-out commit.
    #[must_use]
    pub const fn with_ci(mut self, state: Option<CiState>) -> Self {
        self.ci = state;
        self
    }

    /// CI state icon, or `None` without a result or with `git.ci_enabled` off.
    fn ci(&self) -> Option<String> {
        let state = self.ci.filter(|_| self.config.git.ci_enabled)?;
        Some(self.icon(GitIconKind::Ci(state), None).to_owned())
    }

    /// Branch glyph (unless the theme turns `nerd_font_defaults` off), or the
    /// detached-HEAD indicator when detached.
    fn symbol(&self) -> Option<String> {
        if !self.config.ui.show_icons {
            return None;
        }
        if self.status.detached {
            return Some(self.glyph(GitIconKind::Detached).to_owned());
        }
        self.theme
            .ui
            .nerd_font_defaults
            .then(|| BRANCH_GLYPH.to_owned())
    }

    /// The `[git.icons]` icon for `kind`, else the default for `git.icon_set`.
    fn glyph(&self, kind: GitIconKind) -> &str {
        self.config.git.icons.glyph(kind, self.config.git.icon_set)
    }

    /// The icon drawn for `kind`: a theme override (`theme_icon`) over `[git.icons]`
    /// over the `git.icon_set` default. With `ui.show_icons = false` private-use
    /// (Nerd Font) text is dropped and the built-in Unicode glyph stands in.
    fn icon<'s>(&'s self, kind: GitIconKind, theme_icon: Option<&'s str>) -> &'s str {
        let glyphs = Glyphs::from(&self.config.ui);
        theme_icon
            .and_then(|icon| glyphs.icon(icon))
            .or_else(|| glyphs.icon(self.glyph(kind)))
            .unwrap_or_else(|| BUILTIN_ICONS.glyph(kind, GitIconSet::Unicode))
    }

    /// In-progress-operation indicator (e.g. `↻ REBASING 3/5`); `None` unless [`GitState::InProgress`].
    fn state(&self) -> Option<String> {
        if self.state != GitState::InProgress {
            return None;
        }
        let mut text = String::new();
        if self.config.ui.show_icons {
            text.push_str(self.glyph(GitIconKind::InProgress));
            text.push(' ');
        }
        text.push_str(&self.status.state.as_str().to_uppercase());
        if let Some(progress) = self.status.rebase_progress {
            text.push_str(
                &[
                    " ",
                    &progress.step.to_string(),
                    "/",
                    &progress.total.to_string(),
                ]
                .concat(),
            );
        }
        Some(text)
    }

    /// Stash indicator (e.g. `≡2`), or `None` when there are no stashed changesets.
    fn stash(&self) -> Option<String> {
        if self.status.stash_count == 0 {
            return None;
        }
        let icon = self.icon(
            GitIconKind::Stash,
            self.theme.segments.git.stash_icon.as_deref(),
        );
        let mut text = icon.to_owned();
        text.push_str(&self.status.stash_count.to_string());
        Some(text)
    }

    /// The change categories with a non-zero count, in Starship's order, each
    /// with its icon. Per icon, a theme `[segments.git]` `*_icon` wins over
    /// `[git.icons]`, which wins over the built-in default for `git.icon_set`.
    fn status_categories(&self) -> impl Iterator<Item = (GitTextElement, &str, u32)> {
        let git_theme = &self.theme.segments.git;
        [
            (
                GitTextElement::Staged,
                self.status.staged,
                git_theme.staged_icon.as_deref(),
                GitIconKind::Staged,
            ),
            (
                GitTextElement::Unstaged,
                self.status.unstaged,
                git_theme.unstaged_icon.as_deref(),
                GitIconKind::Unstaged,
            ),
            (
                GitTextElement::Untracked,
                self.status.untracked,
                git_theme.untracked_icon.as_deref(),
                GitIconKind::Untracked,
            ),
            (
                GitTextElement::ConflictsIndicator,
                self.status.conflicts,
                git_theme.conflicts_icon.as_deref(),
                GitIconKind::Conflicts,
            ),
        ]
        .into_iter()
        .filter(|(_, count, ..)| *count > 0)
        .map(|(element, count, theme_icon, kind)| (element, self.icon(kind, theme_icon), count))
    }

    /// Append one change category to `text`: its icon, and its count unless
    /// the theme hides counts.
    fn push_category(&self, text: &mut String, icon: &str, count: u32) {
        text.push_str(icon);
        if self.theme.segments.git.show_counts() {
            text.push_str(&count.to_string());
        }
    }

    /// Composed dirty/staged/untracked indicators, or `None` when clean.
    fn status_text(&self) -> Option<String> {
        let mut text = String::new();
        for (_, icon, count) in self.status_categories() {
            self.push_category(&mut text, icon, count);
        }
        (!text.is_empty()).then_some(text)
    }

    /// The theme's own color for `element`, if it sets one.
    fn element_color(&self, element: GitTextElement) -> Option<Color> {
        let color = self.theme.segments.git.element_text_color(element)?;
        // A `ColorSpec` always parses; validation rejected anything else.
        parse_color(color).ok()
    }

    /// `$status` with one piece per change category, or `None` when the theme
    /// colors none of them.
    fn status_pieces(&self) -> Option<Vec<StyledPiece>> {
        let git_theme = &self.theme.segments.git;
        [
            GitTextElement::Staged,
            GitTextElement::Unstaged,
            GitTextElement::Untracked,
            GitTextElement::ConflictsIndicator,
        ]
        .into_iter()
        .any(|element| git_theme.element_text_color(element).is_some())
        .then(|| {
            self.status_categories()
                .map(|(element, icon, count)| {
                    let mut text = String::new();
                    self.push_category(&mut text, icon, count);
                    StyledPiece {
                        text,
                        fg: self.element_color(element),
                    }
                })
                .collect()
        })
    }

    /// Ahead/behind indicator (e.g. `↑2↓1`), or `None`. A failed last query
    /// replaces the counts with `↑?` (the configured ahead glyph, a literal `?`).
    fn ahead_behind(&self) -> Option<String> {
        if self.status.stale_error {
            return Some([self.icon(GitIconKind::Ahead, None), "?"].concat());
        }
        let mut text = String::new();
        for (count, capped, icon) in [
            (
                self.status.ahead,
                self.status.ahead_capped,
                self.icon(GitIconKind::Ahead, None),
            ),
            (
                self.status.behind,
                self.status.behind_capped,
                self.icon(GitIconKind::Behind, None),
            ),
        ] {
            if count > 0 {
                let suffix = if capped { "+" } else { "" };
                text.push_str(icon);
                text.push_str(&count.to_string());
                text.push_str(suffix);
            }
        }
        (!text.is_empty()).then_some(text)
    }
}

impl VariableResolver for GitResolver<'_> {
    fn resolve(&self, name: &str) -> Option<String> {
        match name {
            "symbol" => self.symbol(),
            "branch" => {
                if !self.theme.segments.git.show_branch() {
                    return None;
                }
                let max = self.config.git.max_branch_length.get();
                let display = truncate_branch(&self.status.branch, max);
                (!display.is_empty()).then_some(display)
            }
            "status" => self.status_text(),
            "ahead_behind" => self
                .theme
                .segments
                .git
                .show_ahead_behind()
                .then(|| self.ahead_behind())
                .flatten(),
            "state" => self.state(),
            "ci" => self.ci(),
            "stash" => self
                .theme
                .segments
                .git
                .show_stash()
                .then(|| self.stash())
                .flatten(),
            _ => self.chrome.resolve(name),
        }
    }

    fn resolve_pieces(&self, name: &str) -> Option<Vec<StyledPiece>> {
        let element = match name {
            "status" => return self.status_pieces(),
            "branch" => GitTextElement::Branch,
            "ahead_behind" => GitTextElement::Arrows,
            "state" => GitTextElement::State,
            _ => return None,
        };
        let fg = self.element_color(element)?;
        let text = self.resolve(name)?;
        Some(vec![StyledPiece { text, fg: Some(fg) }])
    }
}

#[cfg(test)]
mod tests {

    use super::GitResolver;
    use crate::config::{Config, GitIconSet};
    use crate::formatter::{IsFirst, IsLast, SegmentPosition};
    use crate::git::{RepositoryState, RepositoryStatus};
    use crate::template::VariableResolver;
    use crate::theme::{GitState, ThemeConfig};

    fn status() -> RepositoryStatus {
        RepositoryStatus {
            branch: "main".to_owned(),
            ahead: 2,
            behind: 0,
            ahead_capped: false,
            behind_capped: false,
            staged: 1,
            unstaged: 0,
            untracked: 3,
            conflicts: 0,
            state: RepositoryState::Clean,
            stash_count: 0,
            detached: false,
            stale_error: false,
            rebase_progress: None,
        }
    }

    #[test]
    fn ci_draws_the_states_icon_only_with_the_feature_on() {
        use crate::ci::CiState::{Failed, Passed, Running, Warnings};
        let (mut config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolved = |shown: &Config, state| {
            GitResolver::new(&st, GitState::Clean, shown, &theme, SegmentPosition::MIDDLE)
                .with_ci(state)
                .resolve("ci")
        };
        assert_eq!(resolved(&config, Some(Failed)), None, "off by default");

        config.git.ci_enabled = true;
        assert_eq!(resolved(&config, None), None, "no result draws nothing");
        for (state, unicode, nerd_font) in [
            (Passed, "✓", "\u{f058}"),
            (Warnings, "!", "\u{f071}"),
            (Failed, "✗", "\u{f057}"),
            (Running, "●", "\u{f192}"),
        ] {
            config.git.icon_set = crate::config::GitIconSet::Unicode;
            assert_eq!(resolved(&config, Some(state)).as_deref(), Some(unicode));
            config.git.icon_set = crate::config::GitIconSet::NerdFont;
            assert_eq!(resolved(&config, Some(state)).as_deref(), Some(nerd_font));
        }
        config.ui.show_icons = false;
        assert_eq!(resolved(&config, Some(Passed)).as_deref(), Some("✓"));
        config.git.icons.ci_passed = crate::config::types::Icon::new("ok").ok();
        assert_eq!(resolved(&config, Some(Passed)).as_deref(), Some("ok"));
    }

    #[test]
    fn exposes_branch_and_ahead_behind() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("branch"), Some("main".to_owned()));
        assert!(resolver.resolve("ahead_behind").is_some());
        assert!(resolver.resolve("status").is_some());
        assert!(resolver.resolve("style").is_some());
    }

    #[test]
    fn ahead_behind_marks_capped_counts_with_plus() {
        let mut st = status();
        st.ahead = 2;
        st.ahead_capped = true;
        st.behind = 100;
        st.behind_capped = true;
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(
            resolver.resolve("ahead_behind"),
            Some(format!(
                "{}2+{}100+",
                config
                    .git
                    .icons
                    .glyph(crate::config::GitIconKind::Ahead, config.git.icon_set),
                config
                    .git
                    .icons
                    .glyph(crate::config::GitIconKind::Behind, config.git.icon_set),
            ))
        );
    }

    #[test]
    fn ahead_behind_uncapped_has_no_plus() {
        let mut st = status();
        st.ahead = 2;
        st.ahead_capped = false;
        st.behind = 1;
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        let text = resolver.resolve("ahead_behind").unwrap_or_default();
        assert!(!text.is_empty() && !text.contains('+'), "got {text:?}");
    }

    #[test]
    fn clean_repo_has_empty_status_and_ahead_behind() {
        let mut st = status();
        st.ahead = 0;
        st.staged = 0;
        st.untracked = 0;
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("status"), None);
        assert_eq!(resolver.resolve("ahead_behind"), None);
    }

    /// A hidden `(…)` group is decided by `resolve`, so both must agree.
    #[test]
    fn status_pieces_join_to_the_resolved_text() {
        let config = Config::default();
        let without_counts: ThemeConfig = toml::from_str(
            "[segments.git]\nuntracked_text_color = \"red\"\nconflicts_icon = \"\"\nshow_counts = false\n",
        )
        .unwrap();
        let mut with_counts = without_counts.clone();
        with_counts.segments.git.show_counts = None;
        for theme in [&without_counts, &with_counts] {
            for mask in 0_u32..16 {
                let mut st = status();
                [st.staged, st.unstaged, st.untracked, st.conflicts] =
                    [mask & 1, mask & 2, mask & 4, mask & 8];
                let resolver = GitResolver::new(
                    &st,
                    GitState::Modified,
                    &config,
                    theme,
                    SegmentPosition::MIDDLE,
                );
                let joined: String = resolver
                    .resolve_pieces("status")
                    .expect("a status key is set")
                    .into_iter()
                    .map(|piece| piece.text)
                    .collect();
                assert_eq!(joined, resolver.resolve("status").unwrap_or_default());
            }
        }
    }

    #[test]
    fn pieces_are_none_without_a_key_for_the_variable() {
        let (config, st) = (Config::default(), status());
        let plain = ThemeConfig::default();
        let branch_colored: ThemeConfig =
            toml::from_str("[segments.git]\nbranch_text_color = \"red\"\n").unwrap();
        let pieces = |theme: &ThemeConfig, name| {
            GitResolver::new(
                &st,
                GitState::Modified,
                &config,
                theme,
                SegmentPosition::MIDDLE,
            )
            .resolve_pieces(name)
            .is_some()
        };
        for name in ["branch", "status", "ahead_behind", "state", "symbol"] {
            assert!(!pieces(&plain, name), "{name}");
        }
        assert!(pieces(&branch_colored, "branch"));
        assert!(!pieces(&branch_colored, "status"));
        assert!(!pieces(&branch_colored, "symbol"));
    }

    #[test]
    fn unknown_variable_is_none() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("nonsuch"), None);
    }

    #[test]
    fn sep_close_is_half_circle_when_last() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::Yes, IsFirst::No),
        );
        assert_eq!(resolver.resolve("sep_close"), Some("\u{e0b4}".to_owned()));
    }

    #[test]
    fn sep_close_is_triangle_when_not_last() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("sep_close"), Some("\u{e0bc}".to_owned()));
    }

    #[test]
    fn sep_gap_is_space_when_not_last() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("sep_gap"), Some(" ".to_owned()));
    }

    #[test]
    fn sep_gap_is_none_when_last() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::Yes, IsFirst::No),
        );
        assert_eq!(resolver.resolve("sep_gap"), None);
    }

    #[test]
    fn bg_is_some_for_clean_state() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert!(
            resolver.resolve("bg").is_some(),
            "bg should be non-None for git segment"
        );
    }

    #[test]
    fn sep_open_is_none_when_first() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::Yes),
        );
        assert_eq!(resolver.resolve("sep_open"), None);
    }

    #[test]
    fn sep_open_is_glyph_when_not_first() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("sep_open"), Some("\u{e0ba}".to_owned()));
    }

    #[test]
    fn default_status_uses_config_icons_with_counts() {
        // Default icons: ✚ staged, ? untracked.
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("status"), Some("✚1?3".to_owned()));
    }

    #[test]
    fn theme_status_icons_override_and_show_counts_false_suppresses_counts() {
        // Theme overrides icons and drops counts: symbols-only like `+?`.
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme.segments.git.show_counts = Some(false);
        theme.segments.git.staged_icon = Some("+".to_owned());
        theme.segments.git.untracked_icon = Some("?".to_owned());
        let st = status();
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("status"), Some("+?".to_owned()));
    }

    #[test]
    fn state_empty_when_not_in_progress() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        for state in [
            GitState::Clean,
            GitState::AheadBehind,
            GitState::UntrackedOnly,
            GitState::Modified,
            GitState::Conflicts,
        ] {
            let resolver = GitResolver::new(
                &st,
                state,
                &config,
                &theme,
                SegmentPosition::new(IsLast::No, IsFirst::No),
            );
            assert_eq!(
                resolver.resolve("state"),
                None,
                "state should be empty for {state:?}"
            );
        }
    }

    #[test]
    fn state_renders_label_for_rebasing_with_progress() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.state = RepositoryState::Rebasing;
        st.rebase_progress = Some(crate::git::RebaseProgress { step: 3, total: 5 });
        let resolver = GitResolver::new(
            &st,
            GitState::InProgress,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("state"), Some("↻ REBASING 3/5".to_owned()));
    }

    #[test]
    fn state_renders_label_without_progress_for_non_interactive_rebase() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.state = RepositoryState::Rebasing;
        st.rebase_progress = None;
        let resolver = GitResolver::new(
            &st,
            GitState::InProgress,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("state"), Some("↻ REBASING".to_owned()));
    }

    #[test]
    fn state_renders_label_for_applying() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.state = RepositoryState::Applying;
        st.rebase_progress = None;
        let resolver = GitResolver::new(
            &st,
            GitState::InProgress,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("state"), Some("↻ APPLYING".to_owned()));
    }

    #[test]
    fn stash_empty_when_zero() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        assert_eq!(st.stash_count, 0);
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("stash"), None);
    }

    #[test]
    fn stash_renders_icon_and_count() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.stash_count = 2;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("stash"), Some("≡2".to_owned()));
    }

    #[test]
    fn stash_theme_icon_overrides_config_default() {
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme.segments.git.stash_icon = Some("$".to_owned());
        let mut st = status();
        st.stash_count = 1;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("stash"), Some("$1".to_owned()));
    }

    #[test]
    fn show_branch_false_suppresses_branch() {
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme.segments.git.show_branch = Some(false);
        let st = status();
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("branch"), None);
        assert!(resolver.resolve("ahead_behind").is_some());
    }

    #[test]
    fn show_ahead_behind_false_suppresses_arrows() {
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme.segments.git.show_ahead_behind = Some(false);
        let st = status();
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("ahead_behind"), None);
        assert_eq!(resolver.resolve("branch"), Some("main".to_owned()));
    }

    #[test]
    fn stale_error_replaces_counts_with_ahead_glyph_and_question_mark() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.behind = 3;
        st.behind_capped = true;
        st.stale_error = true;
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        let ahead = config
            .git
            .icons
            .glyph(crate::config::GitIconKind::Ahead, config.git.icon_set);
        assert_eq!(resolver.resolve("ahead_behind"), Some(format!("{ahead}?")));
        assert_eq!(resolver.resolve("branch"), Some("main".to_owned()));
    }

    #[test]
    fn stale_error_marks_a_repo_with_no_upstream_counts() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.ahead = 0;
        st.stale_error = true;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert!(
            resolver
                .resolve("ahead_behind")
                .is_some_and(|text| text.ends_with('?'))
        );
    }

    #[test]
    fn stale_error_stays_hidden_when_ahead_behind_is_hidden() {
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme.segments.git.show_ahead_behind = Some(false);
        let mut st = status();
        st.stale_error = true;
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("ahead_behind"), None);
    }

    #[test]
    fn show_stash_false_suppresses_stash() {
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme.segments.git.show_stash = Some(false);
        let mut st = status();
        st.stash_count = 2;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("stash"), None);
    }

    #[test]
    fn content_visibility_flags_default_to_shown_when_unset() {
        // Default `GitTheme` leaves these `None`, i.e. always on.
        let (config, theme) = (Config::default(), ThemeConfig::default());
        assert_eq!(theme.segments.git.show_branch, None);
        assert_eq!(theme.segments.git.show_ahead_behind, None);
        assert_eq!(theme.segments.git.show_stash, None);
        let mut st = status();
        st.stash_count = 1;
        let resolver = GitResolver::new(
            &st,
            GitState::AheadBehind,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("branch"), Some("main".to_owned()));
        assert!(resolver.resolve("ahead_behind").is_some());
        assert!(resolver.resolve("stash").is_some());
    }

    #[test]
    fn symbol_uses_detached_glyph_when_detached() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.detached = true;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("symbol"), Some("➦".to_owned()));
    }

    #[test]
    fn symbol_uses_nerd_font_detached_glyph_when_icon_set_is_nerd_font() {
        let mut config = Config::default();
        config.git.icon_set = crate::config::GitIconSet::NerdFont;
        let theme = ThemeConfig::default();
        let mut st = status();
        st.detached = true;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("symbol"), Some("\u{f126}".to_owned()));
    }

    #[test]
    fn explicit_icon_equal_to_unicode_default_wins_under_nerd_font() {
        let mut config = Config::default();
        config.git.icon_set = crate::config::GitIconSet::NerdFont;
        config.git.icons.stash = Some(crate::config::types::Icon::new("≡").expect("icon"));
        let theme = ThemeConfig::default();
        let mut st = status();
        st.stash_count = 2;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("stash"), Some("≡2".to_owned()));
    }

    #[test]
    fn unset_icon_uses_icon_set_default() {
        let mut config = Config::default();
        config.git.icon_set = crate::config::GitIconSet::NerdFont;
        let theme = ThemeConfig::default();
        let mut st = status();
        st.stash_count = 2;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("stash"), Some("\u{f187}2".to_owned()));
    }

    #[test]
    fn private_use_git_icons_fall_back_to_unicode_when_icons_disabled() {
        let mut config = Config::default();
        config.git.icon_set = crate::config::GitIconSet::NerdFont;
        config.ui.show_icons = false;
        let mut theme = ThemeConfig::default();
        theme.segments.git.staged_icon = Some("\u{f055}".to_owned());
        let mut st = status();
        st.stash_count = 2;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        let drawn = format!(
            "{}{}",
            resolver.resolve("stash").unwrap_or_default(),
            resolver.resolve("status").unwrap_or_default()
        );
        assert!(
            !drawn
                .chars()
                .any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c)),
            "private-use glyph leaked with icons disabled: {drawn:?}"
        );
        assert_eq!(resolver.resolve("stash"), Some("≡2".to_owned()));
    }

    #[test]
    fn branch_renders_bare_sha_when_detached_no_head_prefix() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.detached = true;
        st.branch = "a1b2c3d".to_owned();
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        let branch = resolver.resolve("branch").expect("branch should resolve");
        assert!(
            !branch.contains("HEAD@"),
            "branch must not carry the legacy HEAD@ prefix, got {branch:?}"
        );
        assert_eq!(branch, "a1b2c3d");
    }

    #[test]
    fn style_has_no_attr_prefix_when_git_style_unset() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        let resolver = GitResolver::new(
            &st,
            GitState::Conflicts,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        let style = resolver.resolve("style").expect("style should resolve");
        assert!(
            style.starts_with("fg:"),
            "expected no attr prefix, got {style:?}"
        );
    }

    #[test]
    fn style_includes_git_style_attr_when_set() {
        let config = Config::default();
        let mut theme = ThemeConfig::default();
        theme
            .segments
            .git
            .git_style
            .insert("conflicts".to_owned(), "bold".to_owned());
        let st = status();
        let resolver = GitResolver::new(
            &st,
            GitState::Conflicts,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        let style = resolver.resolve("style").expect("style should resolve");
        assert!(
            style.starts_with("bold fg:"),
            "expected bold attr prefix, got {style:?}"
        );
    }

    #[test]
    fn symbol_uses_default_branch_glyph_when_not_detached() {
        let (config, theme, st) = (Config::default(), ThemeConfig::default(), status());
        assert!(!st.detached);
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(resolver.resolve("symbol"), Some("\u{e0a0}".to_owned()));
    }

    #[test]
    fn symbol_none_when_icons_disabled() {
        let mut config = Config::default();
        config.ui.show_icons = false;
        let theme = ThemeConfig::default();
        let mut st = status();
        st.detached = true;
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(
            resolver.resolve("symbol"),
            None,
            "symbol must be suppressed when icons are disabled, detached or not"
        );
    }

    #[test]
    fn nerd_font_defaults_off_drops_only_the_branch_glyph() {
        let mut theme = ThemeConfig::default();
        theme.ui.nerd_font_defaults = false;
        let symbol = |detached, icon_set| {
            let mut config = Config::default();
            config.git.icon_set = icon_set;
            let mut st = status();
            st.detached = detached;
            GitResolver::new(
                &st,
                GitState::Clean,
                &config,
                &theme,
                SegmentPosition::MIDDLE,
            )
            .resolve("symbol")
        };
        assert_eq!(symbol(false, GitIconSet::Unicode), None);
        assert_eq!(symbol(true, GitIconSet::Unicode).as_deref(), Some("➦"));
        assert_eq!(
            symbol(true, GitIconSet::NerdFont).as_deref(),
            Some("\u{f126}"),
            "the user asked for this glyph"
        );
    }

    #[test]
    fn branch_unaffected_by_detached_flag_for_normal_branch_name() {
        let (config, theme) = (Config::default(), ThemeConfig::default());
        let mut st = status();
        st.detached = true;
        st.branch = "main".to_owned();
        let resolver = GitResolver::new(
            &st,
            GitState::Clean,
            &config,
            &theme,
            SegmentPosition::new(IsLast::No, IsFirst::No),
        );
        assert_eq!(
            resolver.resolve("branch"),
            Some("main".to_owned()),
            "branch should render the underlying name regardless of detached flag"
        );
    }
}
