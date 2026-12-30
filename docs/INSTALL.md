# Installing GPY

GPY runs in Fish 3.6+, Zsh 5.8+ and Bash 4.4+ on macOS 11+, Linux and WSL.
[Compatibility](user/compatibility.md) has the details.

- [Install](#install)
- [Restart your shell and check](#restart-your-shell-and-check)
- [Icons and Nerd Fonts](#icons-and-nerd-fonts)
- [Upgrading](#upgrading)
- [Uninstallation](#uninstallation)
- More detail: [`gpy setup`](#gpy-setup), [what the installer does](#what-the-installer-does), [verifying a download](#verifying-your-download), [manual installation](#manual-installation), [building from source](#building-from-source), [platform notes](#platform-specific-notes)

Something wrong? See [Troubleshooting](user/troubleshooting.md).

## Install

### Homebrew

```bash
brew install jpease/tap/gpy
gpy setup
```

Homebrew installs a prebuilt bottle on Apple Silicon (macOS 15 or later) and
Linux x86_64. Elsewhere, Intel Macs included, it builds from source and pulls in
Rust; the install script below has prebuilt Intel binaries.

### Install script

```bash
curl -fsSL https://github.com/jpease/gpy/releases/latest/download/install-oneline.sh | sh
```

It needs `curl` or `wget`, and `sha256sum` or `shasum`. It installs to
`~/.local/bin` without `sudo` and runs `gpy setup` for you.

To install a specific release, use that release's copy of the script. Replace
`vX.Y.Z` with a release tag:

```bash
curl -fsSL https://github.com/jpease/gpy/releases/download/vX.Y.Z/install-oneline.sh | sh
```

To check the script before running it, see
[What the checksums do and do not prove](#what-the-checksums-do-and-do-not-prove).

## Restart your shell and check

```bash
exec "$SHELL"
gpy doctor
```

`gpy doctor` checks the agent, the configuration and the shell files, and prints
what to do about any problem.

Next: pick a [theme or palette](user/gallery.md), or
[change what the prompt shows](user/configuration-examples.md).

## Icons and Nerd Fonts

The default prompt uses [Nerd Font](https://www.nerdfonts.com) glyphs. In any
other font they show as boxes (`□`) or question marks, so on a new install
`gpy setup` looks for a Nerd Font:

- **Found:** icons stay on. In a terminal, setup prints a sample line and asks
  whether you can see the glyphs, because an installed font may not be the one
  your terminal uses.
- **Not found, or unclear:** setup switches to plain characters.

If you install a Nerd Font later, select it in your terminal and turn icons on:

```bash
gpy config set ui.show_icons true
```

`false` goes back to plain characters. Setup never changes a value you already
have; `gpy setup --redetect-icons` looks again and overwrites it.

To answer in advance, for example in a provisioning script, set `GPY_NERD_FONT`
([accepted values](user/environment-variables.md#setup)). Setup then does not ask.

## Upgrading

With Homebrew:

```bash
brew upgrade jpease/tap/gpy
```

Otherwise run the install script again. Either way, your configuration stays as
it is. The next prompt replaces the old agent and refreshes the shell files in
the background, and new shells use them.

Coming from 0.12.0 or earlier with Homebrew, do that part by hand once:

```bash
brew postinstall jpease/tap/gpy   # restart the agent
gpy setup                         # refresh the shell files
exec "$SHELL"
```

If your theme stops loading after an upgrade, see
[Troubleshooting](user/troubleshooting.md#the-theme-fails-to-load-after-an-upgrade).

## Uninstallation

```bash
gpy uninstall                       # asks first, keeps ~/.config/gpy
gpy uninstall --yes                 # does not ask; required in scripts
gpy uninstall --yes --purge-config  # also deletes your config, themes, palettes and plugins
```

With Homebrew, run `brew uninstall gpy` afterwards.

This stops the agent, takes the GPY block out of the startup files of all three
shells, and deletes the shell files, completions and cache. If the agent does not
stop, nothing is removed and the command exits 1 with a `kill` hint.

- **Startup files** go back to what they were, byte for byte. One that
  `gpy setup` created is deleted if nothing else is in it. A symlinked file keeps
  its link.
- **Binaries** are deleted only from `~/.local/bin`, where the install script puts
  them. Anywhere else they belong to whatever installed them.
- **No terminal** to answer the question means exit 1 and nothing removed, so
  scripts need `--yes`.

Releases up to 0.8.0 have no `gpy uninstall`. Upgrade first, or run the script
attached to your release:
`https://github.com/jpease/gpy/releases/download/<tag>/uninstall.sh`.

### Fish Prompt Restoration

`gpy setup` moves a `fish_prompt.fish` of yours aside to
`fish_prompt.fish.backup.<stamp>`, and `gpy uninstall` puts the newest one back.
A symlinked prompt (stow, yadm, chezmoi) comes back as the same symlink. If you
have since put another prompt in its place, that one stays and the backups are
left alone.

Two kinds of file need a manual step:

- Backups named `fish_prompt.fish.gpy-backup.<stamp>` or
  `fish_prompt.fish.backup-<stamp>`, from older releases, are not restored.
  Rename the one you want to `fish_prompt.fish`.
- `~/.config/fish/conf.d/gpy_init.fish.backup.<stamp>` is a loader that setup
  moved aside because it was not GPY's own link. Uninstall lists it as
  `Left in place:`. Fish does not load it, so delete it when you like.

### Manual Removal Checklist

These commands do what `gpy uninstall` does, with the same guards:

```bash
gpy-agent stop
rm -f ~/.local/bin/gpy-agent ~/.local/bin/gpy ~/.local/bin/gpy-agent.backup.* ~/.local/bin/gpy.backup.*
fish_dir="${XDG_CONFIG_HOME:-$HOME/.config}/fish"
rm -rf "$fish_dir/conf.d/gpy_init.fish" "$fish_dir/completions/gpy.fish" "$fish_dir/completions/gpy-dynamic.fish"
rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/gpy"   # shell files, completions and bundled plugins
# rm -rf ~/.config/gpy  # your config, themes, palettes and plugins are kept unless you delete them
rm -rf "${XDG_CACHE_HOME:-$HOME/.cache}/gpy" "${XDG_RUNTIME_DIR:-$HOME/.cache}/gpy"          # cache; socket, shells/
# Remove the "# >>> gpy-init >>>" ... "# <<< gpy-init <<<" block from
# ~/.config/fish/config.fish, ${ZDOTDIR:-~}/.zshrc, ~/.zshrc, ~/.bashrc, ~/.bash_profile, ~/.bash_login, and ~/.profile
# Fish prompt: remove it only if it is GPY's own symlink (what `gpy uninstall` does)
f="$fish_dir/functions/fish_prompt.fish"
[ -L "$f" ] && [ "$(readlink "$f")" = "${XDG_DATA_HOME:-$HOME/.local/share}/gpy/fish/functions/fish_prompt.fish" ] && rm -f "$f"
# A regular-file copy of GPY's prompt from an old release: `gpy uninstall` detects it; otherwise read the file before deleting it
# Restore the newest backup only when nothing is left at $f:
[ -e "$f" ] || [ -L "$f" ] || { b=$(ls -1 "$f".backup.[0-9]*_[0-9]* 2>/dev/null | tail -n 1); [ -n "$b" ] && mv "$b" "$f"; }

exec fish  # or zsh, bash
```


## `gpy setup`

`gpy setup` connects your shell to GPY. The install script runs it for you; after
Homebrew or a source build you run it yourself.

```bash
gpy setup                    # your login shell ($SHELL)
gpy setup --shell zsh        # a specific shell
gpy setup --from <dir>       # take the shell files from a checkout
```

It is safe to run again. It:

1. Copies the shell files and bundled plugins to `~/.local/share/gpy`
   (`$XDG_DATA_HOME/gpy`). Your own files stay in `~/.config/gpy`.
2. Writes the tab completions.
3. Adds one `# >>> gpy-init >>>` block to `config.fish`, `.zshrc` or `.bashrc`,
   unless it is there already. For Bash it also makes sure your login file loads
   `.bashrc`. For Fish it links `fish_prompt` and moves an existing one aside.
4. Picks icons or plain characters on a new install (see
   [Icons and Nerd Fonts](#icons-and-nerd-fonts)).
5. Renames a theme file that is an unedited copy of a built-in theme from 0.7.1 or
   earlier to `<name>.toml.bak`, so the current built-in applies. Edited copies
   stay. `ui.retire_unmodified_themes = false` turns this off.

### If your startup file was edited

- **Block edited, or pointing at a checkout:** setup leaves it alone. If the file
  it loads is missing, setup warns.
- **Block incomplete** (a start marker without its end): setup leaves it alone,
  finishes the other steps and exits `5`, because the shell does not load GPY.
  Delete the lines GPY added, from `# >>> gpy-init >>>` on, and run `gpy setup`
  again.
- **Block from an earlier release, unedited:** setup rewrites it. This also fixes
  a block whose target moved, for example with your home directory.

### Old directories

Setup prints an `rm -rf '<dir>'` line for each directory from an earlier release
that no shell loads any more (`~/.config/fish/gpy`,
`~/.config/gpy/{bash,zsh,bundled-plugins}`). A directory that another shell may
still load is listed as one to keep, with the next step, usually
`gpy setup --shell <shell>`. `gpy uninstall` removes them all.

### Where the shell files come from

Setup uses the first of these that has them: `--from`, `GPY_SHARE_DIR`,
`share/gpy` beside the binary (Homebrew), the checkout the binary was built in,
and `~/.local/share/gpy` itself. An upgrade refreshes the files of every shell but
edits the startup file only of the shell you chose.

The directories setup creates are not writable by your group or others, since GPY
refuses a plugin that another user could replace. Only one setup runs at a time;
a second one waits up to 30 seconds.

## What the installer does

1. Detects your shell and platform. Under Rosetta it picks the Apple Silicon build.
2. Downloads `gpy`, `gpy-agent` and the shell files from its own release over
   HTTPS, and checks each against the published SHA-256. A missing or wrong
   checksum stops the install before anything is changed.
3. Checks that the binaries run on this machine, then puts them in `~/.local/bin`.
4. Runs [`gpy setup`](#gpy-setup) and starts the agent.

It takes no options except `--help`. If your shell is not Fish, Zsh or Bash, it
installs the binaries only and asks you to run it again with `GPY_SHELL` set.

### What the checksums do and do not prove

The checksums ship in the same release as the files. They catch a corrupted
download, but whoever could replace the files could replace the checksums too.
The independent check is GitHub's build attestation. With the
[GitHub CLI](https://cli.github.com/), check the installer before running it:

```bash
curl -fsSLO https://github.com/jpease/gpy/releases/latest/download/install-oneline.sh
gh attestation verify install-oneline.sh --repo jpease/gpy
sh install-oneline.sh
```

The full trust model is in [SECURITY.md](../SECURITY.md#trust-model).

### Environment Variables

Set these for the shell that runs the script, after the pipe:

```bash
curl -fsSL https://github.com/jpease/gpy/releases/latest/download/install-oneline.sh | GPY_SHELL=fish sh
```

| Variable | Effect |
|---|---|
| `GPY_SHELL` | `fish`, `zsh` or `bash`, when detection picks the wrong shell. Case does not matter. |
| `GPY_VERSION` | Install this release tag. The release must include `gpy-shell-files.tar.gz`. Ignored by `install.sh`, which installs the archive it came from. |
| `GPY_NERD_FONT` | Choose icons or plain characters without being asked; `none` means plain ([all values](user/environment-variables.md#setup)). |

## Verifying Your Download

Every release publishes a `.sha256` sidecar next to each downloadable file, an
aggregate `SHA256SUMS` manifest, and a CycloneDX SBOM (`gpy-sbom.cdx.json`).
The installers verify checksums for you; these steps are for verifying a
manual download, or for confirming what an installer did.

**Checksum:**

```bash
VERSION=vX.Y.Z   # the release tag you are installing
BASE=https://github.com/jpease/gpy/releases/download/$VERSION

curl -fsSLO "$BASE/SHA256SUMS"
sha256sum --ignore-missing -c SHA256SUMS     # macOS: shasum -a 256 --ignore-missing -c
```

A single file can be checked against its own sidecar instead:

```bash
curl -fsSLO "$BASE/gpy-agent-linux-x86_64.sha256"
sha256sum -c gpy-agent-linux-x86_64.sha256
```

**Provenance:** each artifact carries a GitHub build attestation tying it to
the workflow run and commit that produced it. With the [GitHub
CLI](https://cli.github.com/):

```bash
gh attestation verify gpy-agent-linux-x86_64 --repo jpease/gpy
```

GPY binaries are not code-signed or notarized. See
[SECURITY.md](../SECURITY.md#code-signing-not-done-deliberately) for what that
means in practice on macOS and Windows.

## Manual Installation

Download the release files yourself, then let [`gpy setup`](#gpy-setup) connect
your shell.

### 1. Download and verify the release assets

Download these assets from the [releases page](https://github.com/jpease/gpy/releases),
each with its `.sha256` sidecar: `gpy-agent-<platform>`, `gpy-<platform>` and
`gpy-shell-files.tar.gz`. `<platform>` is `linux-x86_64`, `linux-aarch64`,
`macos-aarch64` (Apple Silicon) or `macos-x86_64` (Intel).

```bash
VERSION=vX.Y.Z   # the release tag you are installing
PLATFORM=linux-x86_64
BASE=https://github.com/jpease/gpy/releases/download/$VERSION

for f in "gpy-agent-$PLATFORM" "gpy-$PLATFORM" gpy-shell-files.tar.gz; do
    curl -fsSLO "$BASE/$f" -O "$BASE/$f.sha256"
    sha256sum -c "$f.sha256"     # macOS: shasum -a 256 -c "$f.sha256"
done
```

Do not skip the checksum step: this binary runs on every prompt.

### 2. Install the binaries and run `gpy setup`

```bash
mkdir -p ~/.local/bin
install -m 755 "gpy-agent-$PLATFORM" ~/.local/bin/gpy-agent
install -m 755 "gpy-$PLATFORM" ~/.local/bin/gpy

# Unpack the shell files, then let gpy setup install them and wire your shell
SHARE=$(mktemp -d)
tar -xzf gpy-shell-files.tar.gz -C "$SHARE"
~/.local/bin/gpy setup --from "$SHARE"
```

Add `--shell fish|zsh|bash` to wire a shell other than your login shell.
Make sure `~/.local/bin` is on your `PATH` (see
[Troubleshooting](user/troubleshooting.md#command-not-found)).

### 3. Verify the installation

Restart your shell, then run:

```bash
gpy doctor
```

## Building from Source

### Prerequisites

- **Rust**: 1.101 or later
- **Git**: 2.34 or later. Older git is untested and may let a repository's
  promisor remote or filter drivers run a program, because it can ignore
  `GIT_NO_LAZY_FETCH` and (before 2.31) `GIT_CONFIG_COUNT`.
  Ubuntu 20.04 runs the release binaries, but its stock git (2.25.1) is below
  this minimum.
- **Shell**: see [Compatibility](user/compatibility.md#shells)

### Build Steps

```bash
# Clone repository
git clone https://github.com/jpease/gpy.git
cd gpy

# Build the agent. Use the release-dist profile: `release` is opt-level 3 with
# fat LTO and keeps symbols; release-dist matches the shipped binaries.
(cd gpy-agent && cargo build --profile release-dist)

# The binaries are now in gpy-agent/target/release-dist/
```

### Install Locally

`install.sh` is the release-archive installer: it verifies and installs the
checksummed `bin/` payload a release tarball carries, which a checkout does
not contain, so it cannot be used from source. Install the binaries you built,
then let [`gpy setup`](#gpy-setup) wire up your shell. This works the same for
Fish, Zsh and Bash:

```bash
# Install both binaries (the agent daemon and the gpy CLI)
mkdir -p ~/.local/bin
install -m 755 gpy-agent/target/release-dist/gpy-agent gpy-agent/target/release-dist/gpy ~/.local/bin/

# Wire up your login shell; add --shell fish|zsh|bash to choose another
~/.local/bin/gpy setup --from .
```

`--from .` points setup at this checkout's `fish/`, `zsh/` and `bash/` trees.
(`just install-dev` is the contributor workflow for Fish users: it also rebuilds and verifies
hot reload, and needs Fish.)

Make sure `~/.local/bin` is on your `PATH` (see
[Troubleshooting](user/troubleshooting.md#command-not-found)).


## Supported Platforms and Shells

See [Compatibility](user/compatibility.md).

## Platform-Specific Notes

### Linux

- Release binaries need glibc 2.31 or newer: Ubuntu 20.04+, Debian 11+, Fedora
  32+, RHEL/Rocky 9+, or current Arch. CI runs the x86_64 binaries on Ubuntu 20.04
  and does not run the other distributions.
- On an older system or one based on musl, such as Alpine,
  [build from source](#building-from-source).
- SELinux may need extra permissions for the agent's socket.

### macOS

- GPY's binaries are not notarized. The install script clears the quarantine flag
  after checking the checksum; after a manual download, see
  [macOS blocks the binary](user/troubleshooting.md#macos-blocks-the-binary).
- The Bash that ships with macOS is 3.2, too old for the GPY prompt. See
  [Bash](user/bash-limitations.md#macos-ships-an-older-bash).

### Windows (WSL)

Follow the Linux instructions inside WSL. CI tests WSL 2 with Ubuntu. Native
Windows runs only the `gpy` command, because the prompt and the agent need Unix
sockets.

**Keep repositories on the Linux filesystem**, for example in `~/src`. Under
`/mnt/c`, git is slower and file changes may go unreported. If one has to live
there:

- Mount the drive with `options = "metadata"` under `[automount]` in
  `/etc/wsl.conf`. Without it, `git init` can fail with
  `chmod ... Operation not permitted`.
- Start the agent with `GPY_WATCH_FORCE_POLL=1 gpy restart` to poll for changes at
  once, or skip git there with `git.skip_paths = ["/mnt/c"]`.
- Changes made from the Windows side may appear only at the next prompt, or at the
  agent's next rescan, up to 4.5 minutes later (`GPY_RECONCILE_INTERVAL_SECS`
  fixes the interval). How GPY detects this is in
  [Live updates](dev/live-updates.md#when-the-system-reports-no-events).

Keep `$HOME`, `XDG_RUNTIME_DIR` and `XDG_CACHE_HOME` on the Linux filesystem too;
the agent's lock and socket are not tested on Windows drives.

| If | Then |
|---|---|
| Icons are plain although your terminal has a Nerd Font | Setup cannot see Windows fonts. Run `gpy config set ui.show_icons true`. |
| The language segment is slow or shows a Windows tool's version | Set `appendWindowsPath = false` under `[interop]` in `/etc/wsl.conf`, then run `wsl --shutdown`. |
| `gpy config open` finds no editor | Set `EDITOR`, for example `export EDITOR=nano`, or install `wslu`. |
