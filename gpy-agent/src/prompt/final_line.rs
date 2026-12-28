//! `gpy prompt --final`: the transient line Fish asks for once a command line
//! is submitted.

use super::link::Link;
use super::phases::Phases;
use super::vars::ShellVars;
use super::{Dialect, PromptArgs, Render, Rendered, clock_enabled, language, visible};
use crate::Result;
use crate::agent::oneshot;
use crate::config::Config;
use crate::formatter::ColorDepth;
use std::cell::RefCell;
use std::path::PathBuf;

/// [`Rendered::tail`] alone, without the session, the agent, the scripts or
/// any segment; empty when nothing is to be swapped in.
///
/// # Errors
/// Returns an error if neither the configured nor the `default` theme loads.
pub(super) fn tail(
    dialect: Dialect,
    args: PromptArgs,
    config: &Config,
    phases: &Phases,
) -> Result<String> {
    if !config.ui.transient_prompt {
        return Ok(String::new());
    }
    let theme = phases.time("theme_load", || oneshot::configured_theme(config))?;
    let palette = crate::palette::active_palette(config);
    let vars = ShellVars::new(crate::theme::export::prompt_shell_values(
        &theme, config, &palette,
    ));
    let render = Render {
        dialect,
        link: Link::new(false, args.pid),
        config,
        theme: &theme,
        palette,
        vars,
        args,
        pwd: PathBuf::from("/"),
        canonical: None,
        git_root: None,
        reader: language::Reader::default(),
        memo: visible::Memo::default(),
        slow_probes: RefCell::default(),
        scripts: None,
        oneshot_used: false,
        is_root: nix::unistd::geteuid().is_root(),
        phases,
    };
    let (_, symbol_alone) = render.symbols("black");
    let line = render.transient_line(&symbol_alone, clock_enabled(config));
    let rendered = Rendered {
        prompt: String::new(),
        tail: line,
    };
    Ok(rendered.fit(ColorDepth::detect()).tail)
}
