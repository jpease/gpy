//! Oneshot request handling without the background agent (CLI non-daemon mode).

use crate::Result;
use crate::config::types::DetectionMode;
use crate::config::{Config, loader::load_config};
use crate::formatter::{
    DirectoryEnv, Format, IsFirst, IsLast, RenderContext, SegmentPosition, create_formatter,
};
use crate::ipc::{LanguageInfo, Response};
use crate::language::DetectedLanguage;
use crate::language::detector::Detector;
use crate::language::display::background_display_info;
use crate::template::{Color, Palette};
use crate::theme::{ThemeConfig, load::load_theme};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The kind of oneshot request; serializes as `snake_case` (`"git_status"`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OneshotKind {
    /// Git repository status.
    GitStatus,
    /// Language detection for a directory.
    LanguageDetect,
    /// Current directory rendering.
    Directory,
    /// Command duration rendering.
    Duration,
    /// Prompt character rendering.
    Character,
    /// Status (exit-status pill) rendering.
    ExitStatus,
}

/// Oneshot request as parsed from CLI args or JSON.
#[derive(Debug, Serialize, Deserialize)]
pub struct OneshotRequest {
    /// Which handler should serve this request.
    #[serde(rename = "type")]
    pub request_type: OneshotKind,
    /// Working directory the request applies to (empty for path-less requests).
    pub path: String,
    /// Output format; defaults to `json`.
    #[serde(default)]
    pub format: Format,
    /// Whether this is the last agent-rendered segment in the prompt.
    #[serde(default)]
    pub is_last: bool,
    /// Whether this is the first agent-rendered segment in the prompt.
    #[serde(default)]
    pub is_first: bool,
    /// Whether to render in benchmark mode.
    #[serde(default)]
    pub benchmark_mode: bool,
    /// Duration in milliseconds for `duration` requests; 0 for all other operations.
    #[serde(default)]
    pub duration_ms: u64,
    /// Whether the last command succeeded; `None` (non-character/status requests) means `false`.
    #[serde(default)]
    pub success: Option<bool>,
}

/// Empty language list response body.
const EMPTY_LANGUAGES_JSON: &str = "{\"languages\":[]}";

/// Handle a parsed oneshot request in-process.
///
/// # Errors
/// Returns an error if no theme loads, or if the requested detection or rendering fails.
pub fn handle_oneshot_request(request: &OneshotRequest) -> Result<String> {
    let _timer = git_total_timer(request);
    let (config, theme) = load_config_and_theme(request)?;
    let Some(response) = response_for(request, &config, &theme)? else {
        return Ok(empty_language_output(request.format));
    };
    let palette = crate::palette::active_palette(&config);
    render_response(request, &response, &config, &theme, palette, None)
}

/// Render the git status at `request.path`, after a segment with background
/// `prev_bg`, for a caller that already loaded the config, the theme (see
/// [`configured_theme`]) and the palette, so none is read again. Returns
/// the text and the background the pill is drawn with, for the segment
/// after it: the colour of the status's state, `None` when there is no
/// status to draw. Serves git status whatever `request.request_type` says,
/// so a binary that calls only this links no other request kind's code.
///
/// # Errors
/// Returns an error if reading the repository or rendering fails.
#[cfg(unix)]
pub(crate) fn render_git<'a>(
    request: &OneshotRequest,
    config: &Config,
    theme: &'a ThemeConfig,
    palette: Palette,
    prev_bg: Option<Color>,
) -> Result<(String, Option<&'a str>)> {
    let _timer = crate::profiling::Timer::new("git_total");
    let response = git_response(request, config)?;
    // `git_response` already hid the upstream when configured.
    let bg = match &response {
        Response::RepositoryStatus(repo) => Some(
            theme
                .segments
                .git
                .get_bg_color(crate::theme::GitState::from_status(repo)),
        ),
        _ => None,
    };
    let text = render_response(request, &response, config, theme, palette, prev_bg)?;
    Ok((text, bg))
}

/// The `git_total` profiling timer, for git requests only.
fn git_total_timer(request: &OneshotRequest) -> Option<crate::profiling::Timer> {
    (request.request_type == OneshotKind::GitStatus)
        .then(|| crate::profiling::Timer::new("git_total"))
}

/// Format `response` in the format and chain position `request` asks for,
/// after a segment with background `prev_bg`.
/// Knows nothing of how the response was built, so it is shared by every
/// entry point without tying one request kind's code to another's.
fn render_response(
    request: &OneshotRequest,
    response: &Response,
    config: &Config,
    theme: &ThemeConfig,
    palette: Palette,
    prev_bg: Option<Color>,
) -> Result<String> {
    let format = request.format;
    let directory = DirectoryEnv::for_response(response, format, &config.ui.directory);
    let ctx = RenderContext::new(config, theme, request_position(request))
        .with_palette(palette)
        .with_prev_colors(None, prev_bg)
        .with_directory(&directory);
    create_formatter(format).render(response, &ctx)
}

/// Parse a JSON oneshot request and handle it (test/schema entry point).
///
/// # Errors
/// Returns an error on invalid JSON or if [`handle_oneshot_request`] fails.
pub(super) fn handle_oneshot(request: &str) -> Result<String> {
    let parsed: OneshotRequest = serde_json::from_str(request)?;

    handle_oneshot_request(&parsed)
}

/// Build the response a request asks for; `None` means there is nothing to
/// render (no languages detected or language detection disabled).
fn response_for(
    request: &OneshotRequest,
    config: &Config,
    theme: &ThemeConfig,
) -> Result<Option<Response>> {
    Ok(match request.request_type {
        OneshotKind::GitStatus => Some(git_response(request, config)?),
        OneshotKind::LanguageDetect => language_response(request, config, theme),
        OneshotKind::Directory => Some(Response::Directory {
            cwd: request.path.clone(),
            read_only: crate::fs_util::directory_is_read_only(Path::new(&request.path)),
        }),
        OneshotKind::Duration => Some(Response::Duration {
            duration_ms: request.duration_ms,
        }),
        OneshotKind::Character => Some(Response::Character {
            success: request.success.unwrap_or(false),
        }),
        OneshotKind::ExitStatus => Some(Response::ExitStatus {
            success: request.success.unwrap_or(false),
        }),
    })
}

/// Git status for the requested path, or the error response the agent would send.
fn git_response(request: &OneshotRequest, config: &Config) -> Result<Response> {
    crate::language::version::set_version_cache_ttl(config.language.cache_ttl_hours.get());

    // `skip_paths` gates the repository root, like the agent. Resolved from the
    // canonical path (best effort), as with the IPC `SafePath`, so `~/` and
    // symlinked entries apply here too. An empty list skips no root, so none
    // is looked for.
    let request_path = Path::new(&request.path);
    let git_allowed = config.segment_enabled("git")
        && (config.git.skip_paths.is_empty() || {
            let canonical_request_path =
                std::fs::canonicalize(request_path).unwrap_or_else(|_| request_path.to_path_buf());
            crate::git::find_repo_root(&canonical_request_path)
                .is_none_or(|root| config.git_enabled_for(&root))
        });
    if !git_allowed {
        return Ok(Response::Error {
            message: "Git segment disabled via config".to_owned(),
        });
    }

    let _t = crate::profiling::Timer::new("git_load_repository");
    let Some(crate::git::CompleteStatus { status, .. }) =
        crate::git::native::NativeGitBackend::get_complete_status(
            request_path,
            config.git.max_ahead_behind,
            config.git.stash_enabled,
            std::time::Duration::from_secs(config.git.timeout_seconds.get()),
        )?
    else {
        return Ok(Response::Error {
            message: "Not in a git repository".to_owned(),
        });
    };

    Ok(Response::RepositoryStatus(if config.git.show_upstream {
        status
    } else {
        status.without_upstream()
    }))
}

/// Detected languages for the requested path, or `None` when there are none to show.
fn language_response(
    request: &OneshotRequest,
    config: &Config,
    theme: &ThemeConfig,
) -> Option<Response> {
    let languages = detect_languages(Path::new(&request.path), config, theme);
    (!languages.is_empty()).then_some(Response::Language { languages })
}

/// The display entries of the project holding `path`, detected and probed in
/// this process as the agent's language handler would for a shell
/// forwarding no virtualenv: a bounded detection, then one version probe
/// per language shown when `language.show_versions` is on, each bounded by
/// its own timeout. Empty when the language segment is off or nothing is
/// detected.
fn detect_languages(path: &Path, config: &Config, theme: &ThemeConfig) -> Vec<LanguageInfo> {
    if !config.segment_enabled("language") {
        return Vec::new();
    }
    let project = scan_project(path, config.language.detection_mode);
    if project.detected.is_empty() {
        return Vec::new();
    }
    background_display_info(
        &project.detected,
        theme,
        &config.language,
        &project.root,
        None,
    )
}

/// A project and the languages detected in it, without versions.
pub(crate) struct ScannedProject {
    pub(crate) root: PathBuf,
    pub(crate) detected: Vec<DetectedLanguage>,
}

/// Scan the project holding `path`, whose root is resolved like the agent's
/// language handler does, so the answers match. Starts no process.
pub(crate) fn scan_project(path: &Path, mode: DetectionMode) -> ScannedProject {
    let root = crate::language::project_root(path).into_path();
    let detected = Detector::detect_directory_bounded(&root, mode);
    ScannedProject { root, detected }
}

/// The output for a language request with nothing to show.
fn empty_language_output(format: Format) -> String {
    if Format::is_json(format) {
        EMPTY_LANGUAGES_JSON.to_owned()
    } else {
        String::new()
    }
}

/// Load config (falling back to defaults) and the theme the request renders with.
///
/// The theme file is read only when something consumes it: non-JSON output, or
/// the language list, whose JSON carries theme-derived colors and icons. A theme
/// that fails to load falls back to the `default` theme, as in the agent.
/// Benchmark-mode JSON git requests skip all config and theme file I/O.
///
/// # Errors
/// Returns an error if neither the configured nor the `default` theme loads.
fn load_config_and_theme(request: &OneshotRequest) -> Result<(Config, ThemeConfig)> {
    let json = Format::is_json(request.format);
    if request.benchmark_mode && json && request.request_type == OneshotKind::GitStatus {
        return Ok((Config::default(), ThemeConfig::default()));
    }

    let config = load_config().unwrap_or_else(|e| {
        crate::debug::warn_fallback("Config loading", "using defaults", &e);
        Config::default()
    });

    let theme_consumed = match request.request_type {
        OneshotKind::LanguageDetect => config.segment_enabled("language"),
        _ => !json,
    };
    let theme = if theme_consumed {
        theme_or_default(&config, |error| warn_theme_fallback(&config, &error))?
    } else {
        ThemeConfig::default()
    };

    Ok((config, theme))
}

/// The configured theme, else the `default` one; `on_fallback` gets the
/// configured theme's load failure before `default` is tried.
fn theme_or_default(
    config: &Config,
    on_fallback: impl FnOnce(crate::Error),
) -> Result<ThemeConfig> {
    load_theme(config.ui.theme.as_str()).or_else(|error| {
        on_fallback(error);
        load_theme("default")
    })
}

/// Warn that the configured theme failed with `error` and `default` stands in.
fn warn_theme_fallback(config: &Config, error: &crate::Error) {
    let theme_name = &config.ui.theme;
    crate::debug::warn_fallback(
        &format!("Theme '{theme_name}' loading"),
        "using default",
        error,
    );
}

/// The theme a `gpy prompt` renders with: the configured one, else the
/// `default` one, with the same warning a oneshot raises for the fallback.
/// `gpy prompt` loads it before it knows which path draws the prompt, and
/// every path renders with it, so the warning is raised here, once per prompt.
///
/// # Errors
/// Returns an error if neither the configured nor the `default` theme loads.
#[cfg(unix)]
pub(crate) fn configured_theme(config: &Config) -> Result<ThemeConfig> {
    theme_or_default(config, |error| warn_theme_fallback(config, &error))
}

/// The chain position a oneshot request asks for.
fn request_position(request: &OneshotRequest) -> SegmentPosition {
    SegmentPosition::new(
        IsLast::from(request.is_last),
        IsFirst::from(request.is_first),
    )
}

#[cfg(test)]
mod tests {

    use super::handle_oneshot;

    /// A oneshot request with an invalid format must fail, not render as JSON.
    #[test]
    fn handle_oneshot_rejects_invalid_format_end_to_end() {
        let request = serde_json::json!({
            "type": "directory",
            "path": ".",
            "format": "not-a-real-format",
        })
        .to_string();

        let err = handle_oneshot(&request)
            .expect_err("a oneshot request with an invalid format must fail");

        assert!(
            err.to_string().contains("not-a-real-format"),
            "error should name the unrecognized format, got: {err}"
        );
    }

    /// A theme name no builtin, user file or plugin provides, used by one
    /// test only so its warning text is unique in the test process.
    #[cfg(unix)]
    const MISSING_THEME: &str = "gpy-oneshot-fallback-test-no-such-theme-7f3a9c";

    #[cfg(unix)]
    #[test]
    fn configured_theme_falls_back_to_default_and_warns_once_when_the_theme_is_missing() {
        use crate::config::{Config, types::ThemeName};

        let mut config = Config::default();
        config.ui.theme =
            ThemeName::new(MISSING_THEME.to_owned()).expect("the name is a safe theme name");

        let (theme, lines) = crate::debug::capture_warnings(|| {
            super::configured_theme(&config).expect("the default theme must stand in")
        });

        let default_theme = super::load_theme("default").expect("the default theme loads");
        assert_eq!(
            theme.ui.get_prompt_close_delimiter(),
            default_theme.ui.get_prompt_close_delimiter(),
            "the fallback must be the `default` theme"
        );

        let [warning] = lines.as_slice() else {
            panic!("expected exactly one warning, got {lines:?}");
        };
        assert!(
            warning.contains(&format!("Theme '{MISSING_THEME}'")),
            "the warning must name the configured theme: {warning}"
        );
        assert!(warning.contains("failed"), "{warning}");
        assert!(
            warning.contains("using default"),
            "the warning must say the default is used: {warning}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn configured_theme_raises_no_warning_when_the_configured_theme_loads() {
        let config = crate::config::Config::default();

        let (result, lines) = crate::debug::capture_warnings(|| super::configured_theme(&config));

        result.expect("the default theme loads");
        assert!(lines.is_empty(), "no fallback, no warning: {lines:?}");
    }
}
