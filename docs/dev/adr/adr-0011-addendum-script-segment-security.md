# ADR-0011 Addendum: Script Segment Security

## Status

Accepted (2026-10-27). The security design of the script segments of [ADR-0011](adr-0011-plugin-shell-coverage.md). It governs where it differs from Decision item 5 there.

Superseded in part by [ADR-0014](adr-0014-gpy-prompt-renders-every-prompt.md) (0.12.0): one runner child started by `gpy prompt` replaced the three in-shell adapters, and the cache moved from shell variables to a per-shell file. The rules below are the ones `gpy prompt` applies.

## Context

A review of the proof of concept found these defects (reproduced on macOS). Each rule below answers one.

| Defect | Rule |
|---|---|
| A newline and an escape sequence in a directory name reached the prompt through a line-based cache file | Sanitize output once, at the runner; no line-framed cache |
| A new shell showed the cache of an earlier one with the same PID | A shell's first prompt removes every file left at its PID |
| The cache directory could be under `/tmp` | State lives only in the private runtime directory |
| `${!n}` with `n='a[$(cmd)]'` ran `cmd`, as did Zsh `${(P)n}` | Validate every name before indirect expansion |
| An unquoted name list expanded as a glob and ran code from a file name | Never split lists where they can glob |
| `[[:cntrl:]]` kept C1 characters under some locales | Strip by byte range under `LC_ALL=C` |
| One strip pass joined the remaining bytes into a new CSI (`c2 c2 9b 9b` became `c2 9b`) | Strip C0, then hide the segment if C1 remains |
| Raw output ran `$(…)` from `PS1` and `PROMPT` | Escape for the shell that draws it |
| An absolute or `..` script path left the plugin root | Canonicalize and require containment |

## Decision

### Trust model

- **Who installs.** The user does, by placing a plugin in the user plugin root (`$XDG_CONFIG_HOME/gpy/plugins/`) or using a bundled one, and enabling one of its segments. GPY downloads nothing and verifies nothing about what the code does.
- **What runs.** Each enabled segment's `command`, and its `require_command` if set, runs as the user once per command that passes its triggers, in every directory the user enters. That includes untrusted ones (a cloned repository, an unpacked archive), whose names and files reach the script. Installing a script plugin means trusting it like a shell startup file, in all three shells. A plugin whose segments are not enabled is discovered and validated, never run.
- **Tooling.** `gpy plugin validate` never runs a script; it lints it with `shellcheck -s sh` or `dash -n`. `gpy doctor` runs enabled segments under the runner's rules to time them.
- **What the script sees.** A clean environment:
  - Each when set: `PATH` without empty, `.` or other relative entries, `HOME`, `USER`, `LOGNAME`, `LANG`, every `LC_*`, `TERM`, `TZ` and `TMPDIR`. Relative `PATH` entries are dropped so that a planted `git` in an untrusted directory does not run.
  - The names the manifest declares in `env`, when the shell exports them.
  - The `GPY_*` inputs and `GPY_OPT_*` settings, which GPY sets itself, so a user-exported value of the same name never reaches the script.

  Cloud credentials, tokens, `SSH_AUTH_SOCK` and exported shell functions are absent unless declared. This keeps the cache key complete and credentials out of scripts by default. It is not a confidentiality boundary: a script running as the user can still read `~/.aws` and `~/.ssh` and find the SSH agent socket.
- **Values stay out of argv.** Values reach the script through its environment, so other users cannot read them with `ps`. The maintainer accepted about 1 ms per run for this.
- **Process rules.** stdin is `/dev/null` and stderr is discarded. The working directory is the plugin root, or `$PWD` when the segment declares `pwd`. The interpreter is `/bin/sh` by absolute path (on macOS, the shell `/private/var/select/sh` points to), never a `sh` found on `PATH`. `require_command` follows the same rules as `command`.
- **Process group and timeout.** `require_command` and `command` run in one new process group under one deadline of at most 500 ms. All due segments start together, at most 40 per prompt. On timeout or Ctrl-C the group gets TERM, CONT, then KILL after a 50 ms grace; members left after a normal exit are killed the same way. The runner never waits for end of file on the output pipe.
- **Scan.** File, folder and extension triggers run in a child with a 30 ms deadline, killed with SIGKILL. Names are matched literally.
- **Ctrl-C.** The runner is the first Bash 4 or later on `PATH`, else `/bin/bash`; with no Bash, script segments are disabled. It runs with `-p`, so it sources no startup file and imports no function. With Bash 3.2 (stock macOS only), Ctrl-C during a slow script waits for the timeout.
- **Circuit breaker.** Two consecutive scan timeouts, or two consecutive run timeouts or over-cap outputs, disable the segment for that shell with one line on stderr. A new shell, the reload doorbell or a replaced script resets it.

GPY does not protect the user from the script. It protects the shell and the terminal from the script's output and the manifest's names, and keeps directory names out of shell code.

### Output is sanitized once

The runner processes output before GPY stores or draws it. Raw output is never stored.

1. **Cap** at 4096 bytes. Larger output hides the segment; it is not truncated.
2. **Split.** Line 1 is the text, line 2 an optional colour variant; the rest is ignored. Output must not contain NUL.
3. **Variant.** Used only if it matches `^[a-z0-9_]{1,32}$`, because it becomes part of a variable name.
4. **Strip, then check.** Under `LC_ALL=C`, strip C0 controls and DEL (U+0000 to U+001F, U+007F) from the text. If a UTF-8 C1 control (U+0080 to U+009F) remains, hide the segment. C1 is never stripped, because removing bytes can join their neighbours into one.
5. **Escape** when drawing: `\`, `$` and backticks in Bash; those and `%` in Zsh; nothing in Fish, which prints its prompt literally. The same applies to the segment's icon.

A lone byte `0x80` to `0x9F` that is not part of a UTF-8 sequence is kept. A UTF-8 terminal should treat it as invalid input (not verified).

### Manifest names

- Segment names match `^[a-z0-9_-]+$`; the variable token is the name with `-` turned into `_`, and colliding tokens are rejected.
- `env` and `require_env` names match `^[A-Za-z_][A-Za-z0-9_]*$` (ASCII), setting keys `^[a-z_][a-z0-9_]{0,63}$`, and `inputs` comes from a fixed list.
- GPY and the runner check a name again before using it in a variable name. `__gpy_*` names in the user's environment count as unset.
- Theme validation rejects a theme in which two plugin fields would set the same variable.
- Manifest text the CLI prints is escaped or stripped of controls.

### Script containment

A plugin cannot be sandboxed from its own scripts. Containment makes sure the files GPY runs are the ones the plugin ships, so a manifest cannot name `/bin/rm` or another file in the user's home.

- `command` and `require_command` are relative paths without `..`, and must resolve through symlinks to a regular file inside the canonical plugin root.
- The script, every directory up to the plugin root, the manifests and `plugin.toml` must be owned by the user or root and not be group- or world-writable.
- No ancestor of the plugin root may let another user replace the root. On macOS, ACLs count too. The exact rules are in the [security model](../security-model.md#script-segment-mechanism).
- `gpy prompt` checks all of this again on every prompt that lists the segment, then runs the canonical path. Swapping the file between check and run takes the user's own or root's access, which is outside this design.

### State on disk

`gpy prompt` keeps each shell's script cache and breaker counters in `<runtime root>/refresh-throttle/<pid>.scripts`, mode `0600` in an owner-only directory, never under `/tmp`. The file holds the sanitized, unescaped text and the cache key, which includes the values of declared inputs and `env` names. It is removed when the shell exits, or later by another shell's first prompt once its owner is gone.

## Consequences

Not covered:

- A malicious plugin, or a benign script that runs repository-local tools on an untrusted checkout: `git` there may run hooks or `core.fsmonitor` (inferred, not tested).
- CPU, memory, file and process limits beyond the timeout. A script in `$PWD` can write to the repository.
- Text a script writes to `/dev/tty`.
- Unicode format characters such as bidi controls, which can reorder or disguise neighbouring prompt text. Agent-rendered text has the same gap.
- A `setsid` or daemonizing escapee, and zombies in a container whose PID 1 does not reap (run with `--init`).
- The circuit breaker is a lever: a directory that makes a benign script time out twice hides its segment for the session.

Scripts that rely on an inherited variable must declare it in `env`. Output holding a C1 control is hidden, where the agent would strip it.

## References

- [ADR-0011](adr-0011-plugin-shell-coverage.md); [SECURITY.md](../../../SECURITY.md#script-segment-trust-model); [Plugin Framework](../plugins.md#script-segments)
- `gpy-agent/src/prompt/script.rs`, `gpy-agent/src/prompt/g_runner.bash`, `gpy-agent/src/plugin/script.rs`
