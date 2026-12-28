//! Template-rendered ANSI prompt formatter. Segments without a `format` (or
//! whose template errors) emit nothing, which [`PromptFormatter::try_render`]
//! tells from a template that rendered to nothing; [`PromptDialect`] selects
//! text escaping.

use crate::Result;
use crate::formatter::character_resolver::CharacterResolver;
use crate::formatter::clock_resolver::ClockResolver;
use crate::formatter::directory_resolver::DirectoryResolver;
use crate::formatter::duration_resolver::DurationResolver;
use crate::formatter::git_resolver::GitResolver;
use crate::formatter::language_resolver::{LanguageResolver, drawn_languages};
use crate::formatter::status_resolver::StatusResolver;
use crate::formatter::{Formatter, IsFirst, IsLast, PromptDialect, RenderContext, SegmentPosition};
use crate::ipc::{LanguageInfo, Response};
use crate::template::{Span, VariableResolver};

/// A segment's template output before any shell's escaping: the styled spans
/// of each pill, in order (the language segment draws one per language).
/// Evaluating a template reads no dialect, so one evaluation serves them all.
#[derive(Debug)]
struct Evaluated(Vec<Vec<Span>>);

impl Evaluated {
    /// The segment's text as `dialect` spells it, each pill encoded by itself.
    fn encode(&self, dialect: PromptDialect) -> String {
        self.0.iter().map(|pill| dialect.encode(pill)).collect()
    }
}

/// Format responses as ANSI-rendered prompt segments in one [`PromptDialect`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptFormatter {
    dialect: PromptDialect,
}

impl PromptFormatter {
    /// A formatter that encodes segment text for `dialect`.
    #[must_use]
    pub const fn new(dialect: PromptDialect) -> Self {
        Self { dialect }
    }

    /// Render `response`'s segment: `Some(text)` when its template rendered,
    /// to nothing included, and `None` when there is nothing to render it
    /// with: no `format`, a template error (warned), or a response that is
    /// no segment.
    pub(crate) fn try_render(self, response: &Response, ctx: &RenderContext<'_>) -> Option<String> {
        Self::evaluate(response, ctx).map(|segment| segment.encode(self.dialect))
    }

    /// `response`'s segment in every dialect, from one evaluation of its
    /// template; empty where there is nothing to render it with, as
    /// [`Formatter::render`] gives it.
    pub(crate) fn render_each_dialect(
        response: &Response,
        ctx: &RenderContext<'_>,
    ) -> Vec<(PromptDialect, String)> {
        let evaluated = Self::evaluate(response, ctx);
        PromptDialect::ALL
            .iter()
            .map(|&dialect| {
                let text = evaluated
                    .as_ref()
                    .map_or_else(String::new, |segment| segment.encode(dialect));
                (dialect, text)
            })
            .collect()
    }

    /// [`Self::try_render`] up to the encoding.
    fn evaluate(response: &Response, ctx: &RenderContext<'_>) -> Option<Evaluated> {
        let segments = &ctx.theme.segments;
        let (config, theme, pos) = (ctx.config, ctx.theme, ctx.position);
        match response {
            Response::RepositoryStatus(repo) => {
                render_resolved("git segment", segments.git.format.as_deref(), ctx, || {
                    let state = crate::theme::GitState::from_status(repo);
                    GitResolver::new(repo, state, config, theme, pos).with_ci(ctx.ci)
                })
            }
            Response::Language { languages } => render_segment(
                "language segment",
                segments.language.format.as_deref(),
                |f| render_languages_via_template(languages, ctx, f),
            ),
            Response::Directory { cwd, read_only } => render_resolved(
                "directory segment",
                segments.directory.format.as_deref(),
                ctx,
                || DirectoryResolver::new(cwd, *read_only, ctx.directory, config, theme, pos),
            ),
            Response::Clock { shell } => render_resolved(
                "clock segment",
                segments.clock.format.as_deref(),
                ctx,
                || ClockResolver::new(*shell, config, theme, pos),
            ),
            Response::Duration { duration_ms } => render_resolved(
                "duration segment",
                segments.duration.format.as_deref(),
                ctx,
                || DurationResolver::new(*duration_ms, config, theme, pos),
            ),
            Response::Character { success } => render_resolved(
                "character segment",
                segments.character.format.as_deref(),
                ctx,
                || CharacterResolver::new(*success, config, theme, pos),
            ),
            Response::ExitStatus { success } => render_resolved(
                "status segment",
                segments.status.format.as_deref(),
                ctx,
                || StatusResolver::new(*success, config, theme, pos),
            ),
            // The reply is printed verbatim into the prompt, so protocol JSON must never reach it.
            Response::Error { message } => {
                crate::debug_log!("formatter", "omitting segment after error: {message}");
                None
            }
            Response::Ack | Response::AgentStatus(_) => None,
        }
    }
}

impl Formatter for PromptFormatter {
    fn render(&self, response: &Response, ctx: &RenderContext<'_>) -> Result<String> {
        Ok(self.try_render(response, ctx).unwrap_or_default())
    }
}

/// Render the segment whose variables `resolver` supplies; the resolver is only
/// built when `format` is set.
fn render_resolved<R: VariableResolver>(
    component: &str,
    format: Option<&str>,
    ctx: &RenderContext<'_>,
    resolver: impl FnOnce() -> R,
) -> Option<Evaluated> {
    render_segment(component, format, |f| {
        render_via_template(&resolver(), ctx, f).map(|spans| Evaluated(vec![spans]))
    })
}

/// Render `resolver` with `format`, inheriting `ctx`'s prev colors and palette.
fn render_via_template(
    resolver: &dyn VariableResolver,
    ctx: &RenderContext<'_>,
    format: &str,
) -> crate::template::Result<Vec<Span>> {
    render_with_prev_bg(resolver, ctx, ctx.prev_bg.clone(), format)
}

/// [`render_via_template`] with `prev_bg` overriding `ctx`'s previous background.
fn render_with_prev_bg(
    resolver: &dyn VariableResolver,
    ctx: &RenderContext<'_>,
    prev_bg: Option<crate::template::Color>,
    format: &str,
) -> crate::template::Result<Vec<Span>> {
    use crate::template::{EvalContext, render};

    let template_ctx = EvalContext::new(resolver)
        .with_prev_colors(ctx.prev_fg.clone(), prev_bg)
        .with_palette(ctx.palette.clone());
    render(format, &template_ctx)
}

/// Downgrade a template error to no segment (never break the live prompt),
/// surfacing it via [`crate::debug::warn_fallback`] for `gpy doctor`.
fn render_or_warn<T>(component: &str, result: crate::template::Result<T>) -> Option<T> {
    match result {
        Ok(rendered) => Some(rendered),
        Err(error) => {
            crate::debug::warn_fallback(component, "emitting empty segment", &error);
            None
        }
    }
}

/// No format → `None`; template error → `None` + `warn_fallback`; a
/// template that rendered, to nothing included → its text.
fn render_segment<T>(
    component: &str,
    format: Option<&str>,
    build: impl FnOnce(&str) -> crate::template::Result<T>,
) -> Option<T> {
    render_or_warn(component, build(format?))
}

/// Render the [`drawn_languages`], with a warning when one was left out.
///
/// # Errors
/// Returns the first failure when no language renders.
fn render_languages_via_template(
    languages: &[LanguageInfo],
    ctx: &RenderContext<'_>,
    format: &str,
) -> crate::template::Result<Evaluated> {
    let (drawn, failure) = drawn_languages(ctx.config, ctx.theme, &ctx.palette, languages);
    if let Some(error) = failure {
        if drawn.is_empty() {
            return Err(error);
        }
        crate::debug::warn_fallback(
            "language segment",
            "leaving out the languages that failed",
            &error,
        );
    }
    render_language_pills(&drawn, ctx, format)
}

/// Render each language independently, one pill each.
fn render_language_pills(
    selected: &[&LanguageInfo],
    ctx: &RenderContext<'_>,
    format: &str,
) -> crate::template::Result<Evaluated> {
    let last_index = selected.len().saturating_sub(1);
    let mut pills = Vec::with_capacity(selected.len());
    // Pill N's `prev_bg` is pill N-1's background (its language color).
    let mut prev_bg = ctx.prev_bg.clone();
    for (index, lang) in selected.iter().enumerate() {
        // Only the first pill inherits `is_first`, only the last `is_last`.
        let pill_position = SegmentPosition::new(
            if index == last_index {
                ctx.position.is_last
            } else {
                IsLast::No
            },
            if index == 0 {
                ctx.position.is_first
            } else {
                IsFirst::No
            },
        );
        let resolver = LanguageResolver::new(lang, ctx.config, ctx.theme, pill_position);
        pills.push(render_with_prev_bg(
            &resolver,
            ctx,
            prev_bg.clone(),
            format,
        )?);
        if let Ok(color) = crate::template::parse_color(lang.color.as_str()) {
            prev_bg = Some(color);
        }
    }
    Ok(Evaluated(pills))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pill_tests;
