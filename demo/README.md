# Demo recordings

| Command | Records | Into |
|---|---|---|
| `just demo` | `demo.tape`, the README clip | `assets/demo.gif` |
| `just demo-gallery` | `gallery.tape`, the README and gallery screenshots | `assets/prompt.png`, `assets/gallery/` |

Take the screenshots again when a built-in theme or palette changes, and add one for each
new theme or palette, here and in [`docs/user/gallery.md`](../docs/user/gallery.md).

## Prerequisites

```bash
brew install vhs tmux zsh
```

The tapes use the font `JetBrainsMono Nerd Font Mono`. Install it, or change
`Set FontFamily`.

## How it works

`setup.fish` builds a release binary, installs it into a new home directory under
`/tmp/gpy-demo.*`, creates a small Rust and a small Python repository there, and runs VHS.
For the clip it also starts a tmux session with idle Fish and Zsh prompts. Your own
configuration, binaries and tmux server are not touched, and the directory and its agent
are removed at the end.

To reuse the last release build:

```bash
./demo/setup.fish --no-build
./demo/setup.fish --no-build --gallery
```
