# ADR-0011: Plugin Segments Across Shells

## Status

Accepted (2026-10) and amended the same month: script segments (option G below) became a core feature, and timeout, kill and scan measurements settled their rules.

Superseded in part by [ADR-0014](adr-0014-gpy-prompt-renders-every-prompt.md): `gpy prompt` replaced the per-shell loaders, adapters, runners and in-shell cache, and `.fish` file plugins are rejected since 0.12.0. The current rules are in [Plugin Framework](../plugins.md#script-segments) and the [script segment security addendum](adr-0011-addendum-script-segment-security.md).

## Context

Plugin segments were Fish files (`entry_type = "file"`, the `api_version = "v1"` contract) that only Fish loaded. Bash and Zsh dropped an enabled plugin segment with no message, and `gpy doctor` still ended `ok: All checks passed.`. Only Fish users could write a plugin, so the lack of requests from Bash and Zsh users said nothing about demand.

The designs compared:

- **D**: port the loader, so each shell sources a segment file in its own language.
- **E**: `entry_type = "command"`, a program run on every prompt.
- **E-cached**: the agent runs the command off the request path, caches it and repaints.
- **F**: a declarative trigger and template, rendered by the agent.
- **G**: one POSIX `sh` script per segment and a small manifest, run and cached by each shell, with no agent involvement.

Prior art, read 2026-10-23: [Starship custom commands](https://starship.rs/config/#custom-commands) have a declarative trigger, a timeout and, since v1.20, escaped output (unescaped output could execute in the shell). [Powerlevel10k](https://github.com/romkatv/powerlevel10k) user segments are Zsh functions, the model for D, and can show only while a matching command is typed.

### Measurements

`username`, `hostname`, `clock`, `duration` and `directory` were rewritten as D, E and G plugins and compared with the built-ins (2026-10-23, macOS arm64, agent up). All three plugin designs drew the same prompts; differences from the built-ins came from themes' `format` templates, which plugin pills do not use, from icon handling and from one clock rollover.

| All five segments | Render, Bash / Zsh / Fish (ms) | External programs per prompt | Author maintains |
|---|---|---|---|
| Built-in | 35.88 / 13.13 / 20.67 | 4 / 0 / 4 | Rust, shell and IPC code |
| D | 7.31 / 5.34 / 4.30 | 0 / 0 / 1 | a Bash/Zsh file and a Fish file |
| G, cache hit where possible | 15.92 / 11.21 / 10.48 | 2 | one script and a manifest |
| E | 40.04 / 30.76 / 27.37 | 6 | one script and a manifest |

A G cache hit cost 1.5 to 2.8 ms for one segment; a run cost 5.8 to 8.7 ms. A cached value edited in place showed 3.1 to 4.4 s later at a 5 s TTL and one Enter per second.

Findings that shaped the decision:

- A raw `$(…)` in segment output ran from `PS1` in Bash and `PROMPT` in Zsh until escaped.
- Bash 3.2 `read -t` takes no fractions, Fish `read` has no timeout and macOS has no `timeout(1)`.
- Killing a timed-out `sh` does not bound the prompt: an orphaned child holds the pipe, so the runner must kill the process group and never wait for end of file.
- A `stat` on a hung NFS mount blocks any in-shell trigger check and ignores Ctrl-C, so file triggers need a child process with a deadline.

## Decision

Accepted by the maintainer (2026-10). Approving the direction does not approve the work: each change that crosses a boundary in item 9 needs review in its own PR.

1. **Until G ships, option B**: say in the docs, `gpy plugin` output and `gpy enable` that Fish-file plugin segments load in Fish only.
2. **G is a core feature.** One POSIX script and a manifest per segment serve all three shells, with no GPY internals and no agent. It is the plugin format and also runs GPY's own static segments:
   - Move `username` and/or `hostname` onto G, one or two built-ins at most, provided prompts match the built-in in the `default` and `text` themes and render no slower. `directory` and `duration` stay built in because their input changes every directory or command. The clock stays native because it is a live prompt token.
   - A G plugin has its own `entry_type` (`script`), and `min_gpy_version` becomes enforced.
3. **Cache on by default, with a short TTL, in shell variables.**
   - A segment is due on the first prompt, after a command, or when `PWD` changed. It never runs on a repaint, an empty Enter, the SIGURG doorbell or SIGWINCH.
   - The manifest sets `ttl_secs` (default 5; `0` runs on every due prompt), and the user may override it. A segment that depends only on stable inputs sets a TTL longer than a session.
   - The cache key is the plugin id and version, the segment, the script path, the resolved settings and the values of declared inputs and `env` names. Without `pwd` among the inputs a result is reused for the session; with it, per folder. There is no device scope.
   - Runs happen in the interactive shell, never in a render subshell, which would lose the cache.
4. **Typed plugin settings and a user override.** The segment manifest declares each setting as `bool`, `int` or `string` with a default, range or choices and description; `ttl_secs` and `timeout_ms` are reserved. The user overrides them in `config.toml` under `[plugin.<segment>]`, because settings are behaviour and would be lost on a theme switch. Theme `[segments.<id>]` keeps style keys only. This is a MAJOR schema change under `gpy-agent/SCHEMA_EVOLUTION.md`, made without a shim because GPY was unannounced.
5. **Trust model and hardening.** The user installs a plugin and enables its segment; GPY downloads nothing. The script then runs as the user in every directory entered, including untrusted ones. It gets a clean environment plus declared names; manifest names are validated before any indirect expansion; output is capped at 4096 bytes, stripped of control characters and escaped for the shell; script paths must stay inside the plugin root. The [addendum](adr-0011-addendum-script-segment-security.md) holds the rules and governs where it differs.
6. **Timeouts, kill rules and scan bound.** The runner is pure shell.
   - `timeout_ms` is at most 500, and the user may only lower it. All due segments start together and each is killed `timeout_ms` after that shared start.
   - On timeout or Ctrl-C the script's process group gets TERM, then CONT, then KILL after a 50 ms grace. Leftovers of a normal exit are killed the same way.
   - Two consecutive timeouts or cap overflows disable the segment for that shell.
   - File, folder and extension triggers run in one child with a 30 ms deadline, killed with SIGKILL. On Linux the search stops at the mount holding `$PWD`.
   - Accepted gaps: a `setsid` escapee survives, a container whose PID 1 does not reap collects zombies (run with `--init`), and a `stat` in uninterruptible sleep may outlive the scan child.
7. **Performance.** One G segment passes the Zsh render target even on a cache hit and every target on a run (`benchmarks/perf-budgets.json`). The clean environment missed the +0.5 ms bar, at about +1 ms per run, and the maintainer chose it anyway. `ci-bench` gets a G scenario with a budget per shell.
8. **Triggers.** Every condition must hold. Files and folders are searched from the working directory upwards; extensions in the working directory only; `require_command` runs last. The names are `require_files`, `require_folders`, `require_extensions`, `require_env` and `require_command`, deliberately unlike Starship's `detect_*`, which mean "any one" in the working directory only. The Starship importer therefore skips `[custom.*]` with a warning.
9. **Approval boundaries** the work crosses: external process execution (the shells run scripts, `require_command` and the scan child; the CLI lints scripts and `doctor` times them), file path validation (script containment), the Fish shell integration contract, and configuration schema structure.
10. **Later, not measured:** `show_on_command = "kubectl|helm"`, showing a segment only while the typed command matches. Bash offers no supported way to redraw while typing.

E-cached is not pursued: it matched a G cache hit but needs agent process execution and a new IPC message, and serves stale values without the agent. F cannot express four of the five segments.

## Alternatives Considered

- **A, Fish only with a documentation note.** Free, but contradicts the cross-shell premise and keeps the silent drop.
- **B, documentation and messages.** A mitigation, not cross-shell support.
- **C, a `gpy doctor` warning per plugin segment.** Either flags installed but unused shells or misses a Fish user who also runs Bash.
- **D, port the loader.** The cheapest and always fresh, but authors maintain two files and use GPY internals. Deferred until a segment must be fresh and fork-free on every prompt.
- **E, a command on every prompt.** Rejected for its per-prompt cost.
- **F, trigger and template in the agent.** Each segment that needs logic needs new agent code, which makes it a built-in again.

## Consequences

### Positive

- One script per segment renders in Bash, Zsh and Fish without GPY internals or the agent.
- A segment runs at most once per command and stays within one TTL of fresh.
- Plugin settings are typed and validated at load, and overrides survive theme switches.

### Negative

- A segment that must be fresh and fork-free on every prompt has no plugin route until D is taken up.
- A run costs one `sh`, about 6 to 9 ms, so output is stale up to the TTL unless the segment pays that on every command.
- Plugin code runs from Bash and Zsh as well as Fish, in untrusted directories, so the hardening in item 5 is required.
- Plugin segments are pills without theme `format` templates, and the clock cannot be a plugin.

## References

- [Plugin Framework](../plugins.md); [CLI Reference: Plugin Commands](../../user/cli-reference.md#plugin-commands); [SECURITY.md](../../../SECURITY.md); [Schema Evolution](../../../gpy-agent/SCHEMA_EVOLUTION.md)
- [ADR-0007](adr-0007-sigurg-doorbell-notifications.md) (SIGURG repaint); [ADR-0009](adr-0009-deferred-language-version-probes.md) (commands kept off the request path)
- Starship: [custom commands](https://starship.rs/config/#custom-commands), [config schema](https://starship.rs/config-schema.json)
- Powerlevel10k: [README](https://github.com/romkatv/powerlevel10k)
