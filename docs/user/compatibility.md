# Compatibility

## Operating systems

| System | Support |
|---|---|
| macOS 11+ | Apple Silicon and Intel. CI runs Apple Silicon only. |
| Linux | x86_64 and aarch64, with [glibc 2.31 or newer](../INSTALL.md#linux). CI runs x86_64 only. |
| Windows, through WSL | Yes, see [Windows (WSL)](../INSTALL.md#windows-wsl). |
| Windows, native | The `gpy` command only. The prompt needs Unix sockets. |

What CI runs is listed under
[CI coverage by platform](../dev/testing.md#ci-coverage-by-platform).

## Shells

| Shell | Version | Notes |
|---|---|---|
| Fish | 3.6 or later | CI runs Fish 4. The transient prompt needs 4.2. |
| Zsh | 5.8 or later | CI runs 5.9; 5.8 itself is untested. |
| Bash | 4.4 or later | 5.0 or later recommended. CI runs Bash 5. macOS ships 3.2, which is [too old](bash-limitations.md#macos-ships-an-older-bash). |

### Shell feature matrix

All shells show the same built-in segments and pick up configuration and theme
changes. They differ here:

| Feature | Fish | Zsh | Bash |
|---|---|---|---|
| Idle prompt updates by itself | Yes | Yes | No, at the next prompt |
| Transient prompt (a submitted prompt shrinks to one line) | 4.2+ | Yes | No |
| Clock in the scrollback | When Enter was pressed (4.2+) | When Enter was pressed | When the prompt was drawn |
| Command duration | Milliseconds | Milliseconds | Depends on the [version](bash-limitations.md#command-duration) |
| After an agent restart, reconnects | At once | At once | At the next prompt |

## Terminals

GPY draws 24-bit color. In Apple Terminal and on the Linux console, which lack it,
GPY uses 256 colors. For any other terminal without 24-bit color, set
[`GPY_COLOR_DEPTH`](environment-variables.md#gpy_color_depth). Each terminal gets
its own setting, even when they share one agent.

Icons need a [Nerd Font](../INSTALL.md#icons-and-nerd-fonts).

## Without the agent

The prompt still works when no agent is running: `gpy prompt` does the git and
language work itself. That is slower, and an idle prompt does not update.

If the agent is running but answers too late, the prompt leaves that segment out
this once and does not recompute it. See
[A segment is missing](troubleshooting.md#a-segment-is-missing).
