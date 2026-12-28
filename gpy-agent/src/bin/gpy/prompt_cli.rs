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
    /// Fish asks for the transient line of the prompt just submitted: print
    /// only that, after the 0x1F byte
    #[arg(long = "final")]
    final_line: bool,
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
    parse_fast_from(std::env::args_os().skip(1))
}

/// [`parse_fast`] over `args`, the command line after the program name.
fn parse_fast_from(args: impl Iterator<Item = std::ffi::OsString>) -> Option<PromptCmd> {
    let mut command_line = args.peekable();
    if command_line.peek()?.as_os_str() != "prompt" {
        return None;
    }
    PromptOnly::try_parse_from(command_line)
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
        final_line,
        exit,
    } = prompt;
    if exit {
        gpy_agent::prompt::exit(pid);
        return Ok(ExitCode::SUCCESS);
    }
    gpy_agent::interrupt::end_children_on_interrupt();
    let args = gpy_agent::prompt::PromptArgs {
        status,
        duration_ms,
        pid,
        cmd,
        instance,
        hook_start_us,
        final_line,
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

#[cfg(test)]
mod tests {
    use super::{PromptCmd, parse_fast_from};
    use clap::Parser;
    use std::ffi::OsString;

    /// The fast parse of `gpy <line>`, `line` split at whitespace.
    fn fast(line: &str) -> Option<PromptCmd> {
        parse_fast_from(line.split_whitespace().map(OsString::from))
    }

    /// The full CLI's parse of `gpy <line>`, as `gpy prompt`'s arguments.
    fn full(line: &str) -> PromptCmd {
        let argv = std::iter::once("gpy").chain(line.split_whitespace());
        match crate::Cli::try_parse_from(argv) {
            Ok(crate::Cli {
                command: crate::Commands::Prompt(prompt),
            }) => prompt,
            other => panic!("the full CLI did not parse `{line}` as `gpy prompt`: {other:?}"),
        }
    }

    /// Every command line the shell integrations pass parses to the same
    /// arguments on the fast path as through the full CLI, and a command
    /// line the fast path cannot parse is left to the full CLI to report.
    #[test]
    fn fast_parse_agrees_with_the_full_cli() {
        let accepted = [
            // Bash and Zsh, no command timed.
            "prompt bash --status 0 --pid 4242 --cmd 7 --instance a1b2 \
             --shell-version 5.2.37(1)-release",
            // Under `GPY_PROFILE`, after a timed command.
            "prompt zsh --status 130 --pid 4242 --cmd 8 --instance a1b2 --shell-version 5.9 \
             --duration-ms 1500 --hook-start-us 1765000000123456",
            // Fish before its integration has set an instance or a count.
            "prompt fish --status 0 --pid 4242 --shell-version 4.0.2",
            "prompt fish --status 1 --pid 4242 --shell-version 4.0.2 --instance a1b2 --cmd 3 \
             --duration-ms 12 --hook-start-us 1765000000123456",
            "prompt fish --status 0 --pid 4242 --shell-version 4.2.0 --instance a1b2 --cmd 3 \
             --final",
            "prompt bash --exit --pid 4242",
            "prompt zsh --exit --pid 4242",
            "prompt fish --exit --pid 4242",
            "prompt bash --status=2 --pid=4242 --cmd=7 --instance=a1b2 \
             --shell-version=5.2.37(1)-release --duration-ms=1500",
        ];
        for line in accepted {
            let quick = fast(line).unwrap_or_else(|| panic!("fast parse rejected `{line}`"));
            assert_eq!(
                format!("{quick:?}"),
                format!("{:?}", full(line)),
                "`{line}`"
            );
        }

        let left_to_the_full_cli = [
            "prompt --help",
            "prompt bash --pid 4242 --no-such-flag",
            "prompt bash --status 0 --pid",
            "doctor",
        ];
        for line in left_to_the_full_cli {
            assert!(fast(line).is_none(), "fast parse accepted `{line}`");
        }
    }
}
