//! Which enabled segments draw, decided before any is placed: a pill's caps
//! depend on whether it is first or last among the segments with text, so a
//! segment that will draw nothing must take no place. And the background
//! each drawn segment leaves for the next one's chevron.

use super::Render;
use super::language::Plan;
use super::pill::Place;
use crate::cache::InstantPromptCache;
use crate::ipc::Response;
use std::cell::OnceCell;

/// A middle segment: what a render that only asks whether there is text uses.
pub(super) const MIDDLE: Place = Place {
    is_last: false,
    is_first: false,
};

/// What one render works out while deciding which segments draw, kept for
/// drawing them.
#[derive(Debug, Default)]
pub(super) struct Memo {
    /// What the language segment draws.
    pub(super) language: OnceCell<Plan>,
    /// The status template's text at a middle place; see
    /// [`Render::status_template`].
    status: OnceCell<Option<String>>,
    /// The clock template's, likewise.
    clock: OnceCell<Option<String>>,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "segment visibility lives in its own submodule of the prompt"
)]
impl Render<'_> {
    /// `__gpy_segment_would_render`: detect, then omit.
    pub(super) fn would_render(&self, segment: &str) -> bool {
        let segments = &self.theme.segments;
        match segment {
            // Without a `format` a templated segment draws nothing.
            "directory" => segments.directory.format.is_some(),
            // A template that rendered to nothing hides the segment; a
            // missing or failed one leaves the local pill.
            "clock" => self.clock_template() != Some(""),
            "status" => self.status_template() != Some(""),
            "duration" => {
                segments.duration.format.is_some()
                    && self
                        .args
                        .duration_ms
                        .is_some_and(|ms| ms >= self.duration_threshold())
            }
            // Drawn from the cache, the agent or, when it is off, down or
            // refuses, the in-process oneshot; never for a repository
            // `git.skip_paths` excludes, which all three leave empty.
            "git" => {
                segments.git.format.is_some()
                    && self
                        .git_root
                        .as_deref()
                        .is_some_and(|root| self.config.git_enabled_for(root))
            }
            "language" => self.would_render_language(),
            _ => self
                .scripts
                .as_ref()
                .is_some_and(|scripts| scripts.visible(segment)),
        }
    }

    /// What the theme's `status` template renders at a middle place: `None`
    /// when the theme has none or it fails (warned once, here). Whether the
    /// text is empty does not depend on the place, and the segment does no
    /// I/O, so this decides the segment's presence before it is placed.
    pub(super) fn status_template(&self) -> Option<&str> {
        self.memo
            .status
            .get_or_init(|| {
                let success = self.args.status == 0_i32;
                self.vars.is_set("__status_format").then(|| {
                    self.try_render_response(&Response::ExitStatus { success }, MIDDLE, "")
                })?
            })
            .as_deref()
    }

    /// [`Self::status_template`] for the `clock` segment.
    pub(super) fn clock_template(&self) -> Option<&str> {
        self.memo
            .clock
            .get_or_init(|| {
                let shell = self.dialect.shell();
                self.vars
                    .is_set("__clock_format")
                    .then(|| self.try_render_response(&Response::Clock { shell }, MIDDLE, ""))?
            })
            .as_deref()
    }

    /// `__duration_threshold_ms`, default 100.
    fn duration_threshold(&self) -> u64 {
        self.vars
            .or_nonempty("__duration_threshold_ms", "100")
            .parse()
            .unwrap_or(100)
    }

    /// `__gpy_segment_bg`: the background the next chevron starts from, for
    /// a segment drawn from the cache or with a fixed colour. The agent
    /// records the colour of a git pill and of the last language pill
    /// beside their entries; without a record the theme's plain one stands.
    pub(super) fn segment_bg(&self, segment: &str) -> String {
        let var = |name: &str, default: &str| self.vars.or_nonempty(name, default).to_owned();
        let recorded = |file: crate::Result<std::path::PathBuf>| {
            file.ok()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .filter(|bg| !bg.is_empty())
        };
        let dialect = self.dialect.prompt_dialect();
        match segment {
            "git" => self
                .git_root
                .as_deref()
                .and_then(|root| {
                    recorded(InstantPromptCache::cache_file_for_dir(
                        root, "git_bg", None, dialect,
                    ))
                })
                .unwrap_or_else(|| var("__color_git_clean_bg", "")),
            "language" => self
                .lang_key()
                .and_then(|key| {
                    recorded(InstantPromptCache::scoped_file_for_dir(
                        &key,
                        "lang_bg",
                        None,
                        &self.reader.scope,
                        dialect,
                    ))
                })
                .unwrap_or_else(|| var("__color_language_bg", "")),
            "directory" => var("__color_directory_bg", ""),
            "duration" => var("__color_duration_bg", ""),
            "clock" => var("__color_clock_bg", ""),
            "status" if self.args.status == 0_i32 => var("__color_status_ok_bg", "green"),
            "status" => var("__color_status_fail_bg", "red"),
            _ => self.scripts.as_ref().map_or_else(String::new, |scripts| {
                scripts.bg(&self.vars, &self.theme.segments.plugin, segment)
            }),
        }
    }
}
