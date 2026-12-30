# ADR-0014: Every Prompt Through `gpy prompt`

## Status

Accepted (2026-11). Shipped in 0.12.0.

Supersedes in part [ADR-0001](adr-0001-hybrid-rust-fish-architecture.md), [ADR-0002](adr-0002-unix-domain-sockets-for-ipc.md), [ADR-0006](adr-0006-async-terminal-updates.md), [ADR-0007](adr-0007-sigurg-doorbell-notifications.md), [ADR-0008](adr-0008-fail-fast-on-panic.md), [ADR-0011](adr-0011-plugin-shell-coverage.md), its [addendum](adr-0011-addendum-script-segment-security.md) and [ADR-0012](adr-0012-theme-overlays.md).

## Context

Bash, Zsh and Fish each had their own renderer, segment files, IPC client, caches, agent supervisor and script-segment runner, all in shell code, so a rule could be written three times. `gpy-agent theme export` wrote the theme into files the renderers sourced, and Bash and Fish needed `socat` or `nc` to reach the agent.

## Decision

One `gpy prompt <shell>` process draws every prompt in all three shells. There is no opt-in and no shell renderer behind it.

The shell files (`bash/gpy.bash`, `zsh/gpy.zsh`, `fish/conf.d/gpy_init.fish`, `fish/functions/fish_prompt.fish`) only:

- time and count commands;
- call `gpy prompt` and assign or print its output, or show a bare `❯ ` when the binary is missing or fails;
- repaint on the agent's SIGURG (Zsh and Fish) and swap in the transient line;
- call `gpy prompt <shell> --exit` when the shell exits.

`gpy prompt` (`gpy-agent/src/prompt/`):

- reads `config.toml` and the theme on every prompt;
- draws the built-in segments, the prompt character and the transient line;
- reads git and language segments from the instant prompt cache, asks the agent on a miss, and does the work in process when the agent is disabled or unreachable;
- runs script segments through one embedded Bash runner, `g_runner.bash`, for all three shells;
- keeps each shell's lifecycle: starts the agent, registers the shell, reports directory changes, restarts a dead agent, consumes the `.reload` and `.reregister` flags, and unregisters on exit. Its per-shell state is in `<runtime root>/refresh-throttle/<pid>.*`.

Removed: `gpy-agent theme export` and its cache files, the `socat`/`nc` dependency, `.fish` file plugins (`entry_type = "file"` is rejected), the `gpy-prompt-reload` and `gpy-prompt-debug` functions, and the `core/` and `segments/` shell trees (`gpy setup` deletes installed copies).

[Architecture](../architecture.md) describes the current design.

## Consequences

### Positive

- One implementation of rendering, lifecycle and script execution.
- A config or theme edit shows at the next prompt.
- On macOS against 0.11.0, Bash prompts went from 14.7 to 4.4 ms; Fish stayed at about 3.3 ms.

### Negative

- On the same comparison, Zsh prompts went from 2.2 to 3.9 ms.
- State that lived in shell variables, including the script-segment cache, is now in files in the runtime directory.
- Script segments see a declared `env` name only when it is exported.
- File plugins, the shell functions and `theme export` were removed without a compatibility path.
