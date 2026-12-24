# Bash

Bash shows the same segments as Fish and Zsh, drawn by the same `gpy prompt` command
and about as fast ([measurements](performance-vs-starship.md#whole-prompt-per-shell)).
Three things differ:

- An idle prompt does not update by itself.
- There is no transient prompt.
- Command duration depends on the Bash version.

[Compatibility](compatibility.md#shell-feature-matrix) has all shells side by side.

## Live updates

When a file changes while you sit at a prompt, press Enter to see the new state. Bash
cannot redraw a prompt it has already printed. The agent has done the git work by then,
so that next prompt does not wait for it. Config and theme changes, and reconnecting
after an agent restart, also happen at the next prompt.

GPY installs no `SIGURG` trap in Bash, so the agent's refresh signal never interrupts a
command or `wait`.

## Command duration

| Bash | Precision |
|---|---|
| 5.0 and later | Milliseconds |
| 4.x | Milliseconds with GNU `date`, whole seconds with the macOS or BSD `date` |
| 3.2 | None; the segment stays hidden |

macOS ships Bash 3.2. To get a current one:

```bash
brew install bash
echo "$(brew --prefix)/bin/bash" | sudo tee -a /etc/shells
chsh -s "$(brew --prefix)/bin/bash"
```

Zsh also comes with macOS and has none of these limits: `chsh -s /bin/zsh`, then
`gpy setup --shell zsh`.

## Transient prompt and clock

Fish 4.2+ and Zsh shrink a submitted prompt to `<time> ❯ <command>`. Bash keeps the
whole prompt. The clock in a Bash prompt shows when the prompt was drawn, where the
other two show when you pressed Enter.

## Known issues

**Subshell lines are not timed (Bash before 4.4).** After `(sleep 5)` the duration
segment shows nothing, and script segments that refresh per command keep their last
result. After `(sleep 5) && true`, only `true` is timed. These versions rely on a
`DEBUG` trap, which Bash does not run for a subshell. Bash 4.4 and later use `PS0`.

**`PIPESTATUS` is reset at the prompt (Bash 3.2).** `false | true` followed by
`echo "${PIPESTATUS[@]}"` on the next line prints `0`. Read `PIPESTATUS` on the same
line as the pipeline, or upgrade.
