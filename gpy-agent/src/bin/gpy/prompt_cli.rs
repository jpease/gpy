//! `gpy prompt`: its arguments, the fast parse that skips the full CLI, and
//! the command itself.

use clap::Parser;
use gpy_agent::Result;
use std::process::ExitCode;

/// `gpy prompt`'s arguments, shared by `Commands::Prompt` and the
/// [`PromptOnly`] fast path.
#[derive(clap::Args, Debug)]
pub(crate) struct PromptCmd {
    /// Shell to render for
    #[arg(value_enum)]
    shell: gpy_agent::prompt::Dialect,
    /// Exit status of the last command
    #[arg(long, allow_negative_numbers = true, default_value_t = 0)]
    status: i32,
    /// Duration of the command that just ran, in milliseconds (omit when
    /// none ran)
    #[arg(long)]
    duration_ms: Option<u64>,
    /// PID of the shell (names its session and refresh-throttle stamps)
    #[arg(long)]
    pid: u32,
    /// A token that changes with every command the shell ran
    #[arg(long, default_value = "")]
    cmd: String,
    /// A token the shell integration draws once when it loads: another
    /// one at the same PID is a new shell (`exec`, a recycled PID)
    #[arg(long, default_value = "")]
    instance: String,
    /// The shell's version, for its registration with the agent
    #[arg(long, default_value = "")]
    shell_version: String,
    /// Epoch microseconds just before the shell ran `gpy`; read only
    /// under `GPY_PROFILE`, to time this process's startup
    #[arg(long)]
    hook_start_us: Option<u64>,
    /// The shell is exiting: unregister it and print nothing
    #[arg(long)]
    exit: bool,
}

/// `gpy prompt` alone, parsed without building the whole CLI tree: it runs
/// on every prompt. Any parse error, `--help` included, falls back to the
/// full parse so messages and exit codes stay those of the full CLI.
#[derive(Parser, Debug)]
#[command(name = "prompt", disable_version_flag = true)]
struct PromptOnly {
    #[command(flatten)]
    args: PromptCmd,
}

/// `gpy prompt ...` parsed by [`PromptOnly`]; `None` for any other command
/// or any parse error, which the full parse then reports.
pub(crate) fn parse_fast() -> Option<PromptCmd> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != "prompt" {
        return None;
    }
    PromptOnly::try_parse_from(std::env::args_os().skip(1))
        .ok()
        .map(|only| only.args)
}

/// Run `gpy prompt`: print the prompt, or unregister the shell with `--exit`.
///
/// # Errors
/// Propagates theme loading and stdout failures.
pub(crate) fn run(prompt: PromptCmd) -> Result<ExitCode> {
    let PromptCmd {
        shell,
        status,
        duration_ms,
        pid,
        cmd,
        instance,
        shell_version,
        hook_start_us,
        exit,
    } = prompt;
    if exit {
        gpy_agent::prompt::exit(pid);
        return Ok(ExitCode::SUCCESS);
    }
    let args = gpy_agent::prompt::PromptArgs {
        status,
        duration_ms,
        pid,
        cmd,
        instance,
        hook_start_us,
    };
    let rendered = gpy_agent::prompt::render(shell, args, &shell_version)?;
    let mut out = rendered.prompt;
    if shell != gpy_agent::prompt::Dialect::Bash {
        out.push('\u{1f}');
        out.push_str(&rendered.tail);
    }
    std::io::Write::write_all(&mut std::io::stdout().lock(), out.as_bytes())?;
    Ok(ExitCode::SUCCESS)
}
