# Bash

GPY needs Bash 4.4 or later. Bash shows the same segments as Fish and Zsh, drawn
by the same `gpy prompt` command and about as fast ([measurements](performance-vs-starship.md#whole-prompt-per-shell)).
Four things differ:

- An idle prompt does not update by itself.
- There is no transient prompt.
- Command duration depends on the Bash version.
- The clock shows when the prompt was drawn.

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
| 4.4 | Milliseconds with GNU `date`, whole seconds with the macOS or BSD `date` |

## macOS ships an older Bash

macOS's `/bin/bash` is 3.2. There GPY prints one line when the shell starts and
leaves your prompt as it was. To get a current Bash:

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
