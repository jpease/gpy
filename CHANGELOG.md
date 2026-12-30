# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.17.0] - 2026-12-30

### Added
- The git segment can show the CI state of the checked-out commit (#236). `git.ci_enabled` turns it on; it is off by default because it uses the network, through `gh` for GitHub and `glab` for GitLab. List self-hosted servers in `git.ci_hosts`; a theme with its own git `format` needs `$ci`. See "CI status" in `docs/user/configuration-reference.md`.

### Changed
- **Breaking:** the Bash prompt needs Bash 4.4 or later; it was 3.2. An older Bash, including macOS's `/bin/bash`, now prints one line at startup and keeps its own prompt. Install a newer one with `brew install bash`, or use Zsh. Script segments in Fish and Zsh still work with the macOS Bash.
- The minimum supported git is now 2.34, the oldest version tested; it was listed as 2.11 (#363). Older git may work, but it is untested and can ignore the setting that stops a repository's promisor remote from running a program.
- `gpy` is about 1.7 MB larger (10.1 MB on Linux x86-64), because it can now detect languages itself when no agent is running (#243). The size and instruction budgets are raised to match.
- Text on colored segments is easier to read (#353). The `text` theme draws dark text on colors, and its path in white on black. In the `default` theme the same goes for a merge or rebase in progress and for the root user name.
- Three palettes use other official colors for gray blocks and the text on colors (#353). `catppuccin-latte` is now light: pale gray blocks with dark text. `catppuccin-frappe` uses its darker Surface 0. `gruvbox-dark-medium` uses bg1, so the blocks show on a Gruvbox background.
- The minimum supported Rust version is 1.101 (was 1.100), and the toolchain pin is Rust 1.101.0 (#345).
- Binaries no longer hold absolute paths of the machine that built them, which in a build from source named your home directory (#345).

### Fixed
- Two lines written to the `GPY_DEBUG_LOG` file or `agent.log` at the same moment no longer run together on one line (#192).
- `gpy theme use --help` now says that `--force` overwrites your current values; it used to say that it kept them (#354).
- `gpy setup` no longer tells you to delete a pre-0.9 directory that another shell still loads, or may load through an edited, incomplete or unreadable startup file (#241). It lists such a directory as one to keep, with the next step, usually `gpy setup --shell <shell>`.
- `gpy setup --check` refuses an install location that `gpy setup` itself refuses, such as a symlinked `plugins` directory or a shell directory linked to the source (#242). The installers run the check first, so an upgrade now stops before it replaces the binaries instead of leaving new binaries with old shell files.
- The language segment no longer disappears or stays stale without an agent: with agent mode off, or no agent reachable, `gpy prompt` detects the project's languages itself when nothing fresh is cached, honouring the language settings, the theme and the active virtualenv, and a project that lost its languages drops the segment (#243). A version tool too slow for the prompt is skipped for a minute.
- Bash 4.4 and later: a line that is only a subshell, such as `(sleep 2)`, is counted and timed (#244). Older Bash keeps the limitation; see `docs/user/bash-limitations.md`.
- A shell open in a submodule no longer hides its working-tree edits from the superproject prompt: an edit there now refreshes both, while a repository that merely sits inside another still refreshes only itself. A submodule of a submodule reaches the outermost prompt only while a shell is also open in the one between them. (#245)
- Shells in one Python project no longer share a cached virtualenv version: each shell draws the version of the virtualenv it has active, a shell with none draws the project `.venv` or system version, and activating or deactivating shows the right version without a `cd` (#246)
- Linked worktree prompts now refresh when another checkout updates shared refs in a reftable repository. (#247)
- Count a staged rename once in live git status after its old file name is used again, and count renames of `git add -N` files as git does. (#248)
- A ref-only submodule checkout now refreshes its linked superproject worktree without waking sibling checkouts, even when no shell watches the submodule. (#249)
- `gpy theme import --apply-layout` now writes an empty `enabled_segments` when the Starship `format` names no GPY segment, instead of silently keeping the old list. (#250)
- Starship import no longer lists a disabled module's segment when the `format` uses `$all`, keeps configured `username` and `hostname` through `$all`, and places modules named elsewhere where the `format` names them. (#251)
- Language segment: a directory outside git whose only sign of a language is its files, such as a lone `example.py`, now shows that language in the prompt, as `gpy-agent oneshot lang` already did. So does one whose marker file is spelled in another case, such as `CARGO.TOML` (#252).
- Bash: Atuin, bash-preexec and VS Code's shell integration see every command again with GPY loaded, and the duration segment no longer shows time spent idle at the prompt (#255). On Bash 4.4 and later GPY counts and times commands from `PS0` and leaves the `DEBUG` trap to the user; older Bash keeps the trap.
- Bash: `gpy setup --shell bash` no longer makes every new Bash crash when `~/.bashrc` sources the login file (`~/.bash_profile`, `~/.bash_login` or `~/.profile`) (#256). Run `gpy setup --shell bash` again, from another shell if Bash will not start, to update the loader an earlier release wrote.
- Bash: with GPY loaded, a failed command runs the user's `ERR` trap once, not three times, an empty Enter no longer runs it, and GPY's hooks no longer close a `set -e` shell on Ctrl-C or a harmless status such as `! true` (#257); a plain `false` still does, by Bash's own rule. Zsh: `TRAPZERR` no longer fires for the first command of a shell.
- The agent no longer keeps files, locks and pipes of the process that started it open (#258). A script that holds a lock and runs `gpy start` releases it when it exits, and a program reading that script's pipe sees it end.
- A repository created where a shell already is (`git init`, `git clone <url> .`), also inside or above another repository, now gets live updates from that shell's next prompt (#259). Before, the agent did not watch it until the shell left the directory and came back.
- Edits to the active palette and to a plugin theme's files reload again with `git.watch_worktree = false`, in a home directory repository that ignores the config directory, and with `GPY_CONFIG_PATH` pointing outside `~/.config/gpy` (#260).
- On Linux, a repository deleted and recreated at the same path gets live updates again: at once when a shell enters it, and within about a minute for shells already there (#261). Before, every shell had to leave the directory first.
- Config, palette and theme edits keep reloading after `~/.config/gpy` is moved into a dotfiles repository and linked back, linked to another tree, or replaced by a copy (#262). Before, they applied only after `gpy restart`.
- Edits to a tracked file that matches an ignore rule refresh the prompt at once: after the file is added to `.gitignore`, and on the first edit after `git add -f` (#263). Before, they showed only at the periodic reconcile.
- Language segment: editing a version file such as `.python-version`, `.tool-versions` or `mise.toml` now updates the version at the next refresh, also outside git, in a directory above the repository, and when no shell was in the repository. The old version could stay for up to `language.cache_ttl_hours` (#264).
- The language segment follows a project again in a repository the agent does not watch (`GPY_DISABLE_WATCHER=1`, a watcher that failed to start, a watch the OS refused): a prompt there re-detects languages older than 30 seconds in the background instead of showing the first result until the agent restarts (#265)
- Go segment: shows the toolchain that `go.mod` or `go.work` selects when it is already installed, not the base Go. When it is not installed, no version shows, so the segment disappears unless the theme sets `show_symbol_without_version`. GPY still never downloads one: probes now set `GOPROXY=off` and `GONOPROXY=none` instead of `GOTOOLCHAIN=local` (#266).
- Language segment: with `detection_mode = "content"` or `"hybrid"`, C++ sources ending in `.cc` or `.cxx` and Node sources ending in `.mjs` or `.cjs` now count, so a project written in them no longer loses its main language (#267).
- `gpy enable`, `gpy disable` and other commands that change a list in `config.toml` now keep its comments and line layout. (#268)
- `theme new`, `theme save`, `theme import` and `palette import` refuse a name that differs only in case from a built-in or plugin one, which on macOS silently replaced it in the live prompt. (#269)
- `gpy setup` repoints the startup block it wrote when the block names a missing tree or a tree from an earlier `XDG_DATA_HOME`, instead of reporting "GPY already configured" for a shell that cannot load GPY (#270). An edited block is still left alone, with a warning when the file it sources is missing.
- Starship import leaves a `git_branch` or `git_status` that the source disables, or omits from a `format` without `$all`, out of the imported Git segment. (#271)
- A replaced or edited plugin script now takes effect on the next command in open shells (#272): after `gpy plugin install --force`, a segment the circuit breaker had turned off draws again, and a cached result of the old script is dropped even when the plugin version is unchanged.
- The first and last pills keep the right caps when an enabled segment draws nothing: a repository under `git.skip_paths`, a project with no language to show (also one whose only language has no version), and a `directory`, `duration` or `git` segment whose theme has no `format` no longer leave a stray gap, a mid-chain cap or an opening cap (#273)
- The theme keys `branch_text_color`, `arrows_text_color`, `state_text_color`, `staged_text_color`, `unstaged_text_color`, `untracked_text_color` and `conflicts_indicator_text_color` each color their own part of the Git pill (#274). Before, `branch_text_color` colored the whole pill and the others did nothing; to color the whole pill, set `clean_text_color`, `dirty_text_color` and so on.
- `[segments.duration] icon` is drawn: the `default` theme shows its clock icon before the duration, and a theme built on `default`, `starship` or `text` shows the icon it sets (#275). The shipped formats put a space after it; a theme with its own duration `format` needs `$symbol` in it.
- The `text` theme draws no Nerd Font glyphs and puts a space after each segment and the prompt symbol (#276): the branch has no icon and a language shows its name; icons you set in `[git.icons]` or `[language.icons]` still show. New theme key `[ui] nerd_font_defaults` (default `true`): `false` leaves out GPY's own branch glyph and language icons.
- Contributors: `ci-bench.sh` Fish scenarios now use the benchmark agent, "agent unavailable" runs with none, the memory scenario fails if its agent served no prompt, and an agent under `XDG_RUNTIME_DIR` is left alone (#277)
- Contributors: `just dev` and `just demo` ignore exported `GPY_AGENT_SOCKET_PATH`, `GPY_CONFIG_PATH` and `GPY_BUNDLED_PLUGIN_DIR`, so they no longer replace or stop the installed agent or edit the real config (#278)
- Contributors: `ci-watch.sh <pr>` watches only a gate run of the pull request head commit, waiting about a minute for it, so it no longer reports the previous push as a success right after `git push` (#279)
- `gpy stop` no longer fails and names an already stopped PID when another shell starts a new agent meanwhile (#280). It reports the agent it stopped and leaves the new one running; `gpy restart` no longer warns, and `gpy uninstall` stops the new agent too instead of giving up.
- Bash: with `set -u`, pressing Tab after `gpy theme use`, `gpy palette use`, `gpy enable` and the other commands that take a name completes it; it printed an "unbound variable" error and dropped the line (#281).
- Bash: a child shell that inherits an exported `PROMPT_COMMAND` from a GPY shell without loading GPY itself no longer prints `__gpy_precmd: command not found` before every prompt (#282). The variable stays exported and the user's own commands in it still run there.
- Bash in POSIX mode (`set -o posix`): GPY loads without `command not found` errors on Bash 5, and a `!` in a directory or branch name is shown as `!` instead of the history number (#283).
- Bash 5.1 and later: sourcing `.bashrc` again no longer adds a second GPY hook when `PROMPT_COMMAND` is an array whose first element is another tool's, as with direnv (#284). `gpy` ran twice per prompt and the duration segment disappeared until the shell restarted.
- Commands that edit `config.toml` or a theme file keep its CRLF line endings and byte order mark, do not write it when nothing changes, and `gpy theme migrate` no longer reports a CRLF theme as rewritten. (#285)
- Refresh the whole repository after edits to `.gitattributes` or top-level `.gitmodules`, so changes to other files and submodule visibility appear immediately. (#286)
- Keep edited and new files visible in live git status when the agent inherits `GIT_LITERAL_PATHSPECS=1`. (#287)
- Keep git status available in partial clones when rename detection needs a missing blob, without downloading objects. Until the blob arrives, a staged rename counts as an addition and deletion. (#288)
- Changing `git.stash_enabled` or `git.max_ahead_behind` now updates open prompts right away instead of at a later git scan. (#289)
- Show the correct stash count in repositories named `worktrees`, including submodules and separate git directories. (#290)
- Starship import keeps an enabled `[time]` clock as Starship draws it: 24-hour with seconds by default, its `format` and `style`, a transparent background, and 12-hour directives such as `%l`, `%r` and `use_12hr`. (#291)
- Starship import no longer replaces a source palette color with a language module's color when both are named alike, such as `rust` or `ruby`. (#292)
- Contributors: with `CARGO_TARGET_DIR` set, `ci-bench.sh`, `prompt-footprint.sh` and `build-release-binaries.sh` now read what Cargo just built, not a stale binary in `gpy-agent/target` (#293)
- Contributors: on macOS, `quality-check.sh` no longer stops without a summary when a test agent exits while `cleanup-test-agents.sh` is inspecting it (#294)
- Contributors: `just demo` records again. It failed at `gpy setup` because its fixture home was inside the checkout; the home is now a `/tmp` directory, removed with its agent afterwards (#295)
- Contributors: `quality-check.sh` now fails when a test suite or the Fish lint finds no file or `--shell-only` names no part, and `perf-canary.sh --mode strict` fails when it compared nothing (#296)
- Contributors: `just install-dev` now exits non-zero when a binary cannot be copied or the Fish files are missing, and its hot-reload check works instead of always warning that the agent may not have started (#297)
- Language segment: in the default `markers` mode, a directory named `next.js` or `three.js` no longer counts as a source file, so a Rust project holding one no longer shows Node. A project directory with more than 1,024 entries shows every language whose marker file it holds, where some could go missing (#298).
- After a theme or display setting change, the first prompt in a project you visited earlier no longer shows its language segment in the old style. (#299)
- Language segment: a uv virtualenv on a pre-release Python shows its whole version, such as `3.14.0rc2`, instead of `3.14` (#300).
- `gpy plugin remove` no longer undoes a `gpy enable` or `gpy disable` that runs at the same time. (#301)
- A script segment is styled only by its own theme section (#302): with overlapping names such as `aws` and `aws-prod`, one no longer takes the other's colours, variant colours, icon or caps, and a segment named like `git-clean` no longer takes the built-in Git colours.
- After the system clock steps back, open shells no longer treat stored times from the future as brand new (#303). The git and language segments refresh at the next prompt instead of staying frozen, a crashed agent is restarted again, and a leftover wait on a slow agent no longer hides the git segment.
- When the directory a shell is in is removed by another process, the prompt keeps showing the shell's `$PWD` instead of `/`, also after a directory of the same name is created again (#304). The agent is told nothing about a removed directory, so it no longer loses track of where the shell is.
- Pressing Ctrl-C while the first prompt after an agent restart is drawing no longer leaves the shell unregistered until the next `cd` (#305). The shell registers again at its next prompt, so Zsh and Fish prompts keep repainting when files or refs change.
- A theme color the palette lacks, such as `bg_color = "orange"`, is reported (#306): `gpy theme use`, `gpy theme validate`, `gpy config set ui.theme`, `gpy palette use` and `gpy doctor` warn and name the key; before, the segment silently vanished. One language with such a color no longer hides the other language pills.
- A theme chevron drawn in `fg:prev_bg` now takes the colour of the pill before it in three more places: after a language pill (the last language drawn, not the segment's plain background), and before and after a Git pill drawn without the agent (#307)
- A theme whose `status` (or `clock`) `format` renders to nothing now hides the segment instead of drawing a blank coloured pill, and the neighbouring pills close up; a `format` that fails still falls back to the plain pill (#308)
- With `umask 002` and a shared primary group, or `umask 000`, `gpy setup` no longer leaves the data directory group-writable, which made GPY refuse the bundled `hostname` and `username` segments (#309). Re-running it repairs an existing install, and `gpy doctor` no longer suggests a `chmod` that cannot help.
- Language keys in a theme's `[segments.language]` accept every alias and any letter case, as documented (#310): `js_bg_color`, `golang_symbol` or `Node_style` apply to their language, and in an overlay they replace or `unset` the base's key. The canonical spelling (`node_*`) wins when both are present.
- `gpy theme rebase` no longer fails with "This is a GPY bug" when a section of the theme has no keys left. (#311)
- `gpy uninstall` no longer deletes a symlinked startup file's link and leaves the GPY block in the file it points to (#312). The link stays, a file `gpy setup` created behind it is removed, and two startup files that are one file on disk no longer end in a warning and exit 1.
- Live updates follow two git settings they ignored: a switch to another `core.excludesFile` takes effect without an agent restart, and ignore patterns match without regard to case where `core.ignorecase` is set, so `!Keep.log` re-includes `keep.log` as it does for git (#313).
- Linked worktree prompts refresh their untracked count when the shared `.git/info/exclude` file changes, including when an editor replaces it. (#314)
- With the polling watcher (`GPY_WATCH_FORCE_POLL`, WSL drives, network mounts), a directory that stops being ignored gets live updates, and one that becomes ignored is no longer polled (#315). Before, the set of polled directories was fixed when the repository was first watched.
- Edits to a palette or theme file that is a symlink (dotfiles setups that link single files) always reload: after a save that replaces the target, and after the link is pointed at another file (#316).
- A linked worktree checked out inside the repository's own `.git` directory (`git worktree add .git/inner`) gets live updates for plain file edits, as any other worktree does (#317). Before, its prompt refreshed only after `git add` or a commit.
- Language segment: with `detection_mode = "content"`, Objective-C `.m` files are no longer labelled Wolfram, and F# `.fs` files are no longer labelled Forth. An Objective-C header now counts as Objective-C where it was C (#318).
- `gpy plugin validate <id>` explains a plugin that did not load (#319): an id now also matches the directory name of a broken or dropped plugin listed under "Diagnostics" in `gpy plugin list`, instead of answering that no such plugin was discovered.
- A plugin that GPY ignores no longer takes another plugin down with it (#320): only a plugin that loads claims its segment names, so a bundled `hostname` stays when a broken user plugin also lists it. A user plugin now also wins a shell-variable-token clash with a bundled one, whatever their ids.
- `gpy palette import` now says to pass `--name` when a scheme name has no ASCII letters or digits, and the docs describe the file names it derives. (#321)
- Contributors: the Starship comparison reports name the git the sandbox runs, and no longer leave the CPU blank on arm64 Linux (#325)
- With `agent.live_updates = false`, or in a repository the agent cannot watch, a new or changed file no longer stays out of the prompt for up to 2 seconds longer than the documented refresh time (#332).
- A tracked file removed from the index, re-added with `git add -N` and then deleted no longer shows as a merge conflict; it counts as one staged and one unstaged change (#333).
- Starship import: `[line_break] disabled = true` now gives a one-line prompt (#334).
- Starship import: a source without a `format` that disables a module GPY draws by default now gets a suggested segment order, which `--apply-layout` writes (#335). Before, the disabled segment stayed in the prompt.
- `gpy doctor` gives advice that works for an edited startup block that loads an old copy of the scripts: delete the block, then run `gpy setup` (#336).
- Pressing Ctrl-C while a prompt without an agent is being drawn no longer leaves a slow version tool or git command running (#337).
- A change to only the refs or index of a submodule that keeps its own `.git` directory, such as `git reset --soft`, now refreshes the superproject's prompt, also when no shell is open in the submodule (#338).
- When the operating system drops file events and names a directory above your repositories, every watched repository below it now refreshes at once instead of at the next periodic reconcile (#339).
- A git change repaints only the shells whose own repository changed: a shell in an outer repository no longer repaints for one nested in it, nor the other way round, and CI is asked only about repositories a shell is in (#341).
- Language segment: where no live watch runs, such as outside git, a language change could take about 60 s to be noticed; the 30 s now count from the last detection (#348). Shells in different directories of one project outside git all get the result of a detection they share.
- The agent no longer logs a "Broken pipe" warning when `gpy prompt` hangs up without reading the reply to a background refresh (#349).
- A superproject's prompt also refreshes after a ref-only change in a submodule of a submodule that keeps its own `.git` directory, and in one made with `--separate-git-dir` or checked out as a linked worktree while a shell is open in it (#350).
- A repository made with `--separate-git-dir` pointing at a directory itself named `.git` now refreshes its prompt after a ref-only change such as `git reset --soft` (#358).
- A version tool, git command or script that hits its time limit no longer leaves processes it started running (#351). Ctrl-C during `gpy doctor`, `gpy uninstall` or `gpy-agent oneshot` now ends the programs they started too.
- macOS: `gpy prompt` no longer drops an agent reply that arrived before it began to read (#365). Under load this could leave the git segment out for one prompt, or make a healthy agent look dead and start `gpy-agent start` again.
- `gpy uninstall` no longer deletes your configuration when it lives in `~/.local/share/gpy` (`XDG_CONFIG_HOME=~/.local/share`) and `--purge-config` was not given (#365).
- mise: a tool shows its version within a minute of `mise trust` or `mise install`; it used to stay without one for up to `language.cache_ttl_hours` (#365).
- The git segment no longer keeps an old status in a repository you return to after about a thousand other directories were visited (#365).
- `agent.enabled = false` holds when another value in `config.toml` is invalid; prompts used to start and supervise the agent again (#365).
- `gpy setup --shell bash` no longer removes the `gpy` completion of a zsh whose startup file it cannot see, such as one under a `ZDOTDIR` only zsh sets, and the reverse (#365).
- On network mounts and with `GPY_WATCH_FORCE_POLL`, an edit to a file added with `git add -f` inside an ignored directory updates the prompt (#365).
- A language's version no longer drops out of the prompt for a moment when its lockfile changes while the version is being read (#365).
- Bash 4 and later: each prompt is about 2 ms faster, because the hook no longer forks to find `gpy` (#365).
- The agent runs one `git status`, not two, when you save a file in a subdirectory that git does not track yet, and reads the index once per burst of ignored-file events, not once per file a build writes (#365).
- The agent no longer grows with every project you visit (#371). It kept the compiled `.gitignore` files of repositories no shell is in any more, and, with `language.detection_mode` set to `content` or `hybrid`, matching state from its language scans.
- Files such as `index.lock` in a git directory not named `.git` (`--separate-git-dir`, a bare `proj.git`) are no longer taken for repositories (#370).
- A theme from a plugin or a linked file reloads on edits again after its directory was replaced, on Linux (#369). With polling, a theme that failed to load because of its base theme loads once the base is fixed (#372).
- `gpy uninstall` works when `gpy-agent` is missing and no agent runs (#372).
- `gpy plugin install` and `gpy plugin remove` work when `~/.config/gpy/plugins` is on another filesystem (#372).
- `gpy setup` no longer leaves half of its block in a shell startup file when the disk is full (#372).
- A script segment with required files no longer stays hidden until the next command when the machine is busy (#372).
- A repository in which git keeps failing no longer runs git on every prompt, and a shell that starts in a directory the agent refuses asks once, not on every prompt (#372).
- An idle agent no longer wakes every second when the clock is off, a clock without seconds changes on the minute and not up to a second later, and pruning closed shells no longer holds up its other work (#366, #367).
- Fish: pressing Enter draws only the transient line, not the whole prompt a second time (#368).

## [0.16.1] - 2026-12-22

### Changed
- `notify` is updated to 9.0.1 (#140). On macOS the idle agent no longer wakes its file-watcher threads twice a second.
- A new workflow re-runs the jobs of a failed Cross-Platform Test run on `main`, up to three times, when its only unsuccessful jobs were never assigned a hosted runner (#238). `scripts/ci-watch.sh --run <run-id>` watches a run without a pull request.

## [0.16.0] - 2026-12-09

### Added
- The performance gate checks release `gpy` binary size and Linux Cachegrind prompt instruction counts against hard budgets; `just prompt-footprint` reports them locally.
- `just bench-compare` also times `gpy prompt` with the agent off and only the git segment, the path a shell takes when no agent is reachable, next to `gpy-agent oneshot git` and Starship. It needs the `gpy` binary beside `gpy-agent` (release asset, build output or a sibling of a `PATH` binary) and skips the row without one.
- `just profile-agent` (macOS) profiles the running agent in a sandbox: `--mode idle` and `--mode load` attach `samply` and write a CPU-time flamegraph over every thread, and `--mode heap` builds with the new development-only `heap-profile` feature (DHAT) and ranks allocation sites by bytes held at the peak and bytes allocated in total; see `docs/dev/performance/benchmarking.md`.
- The end-to-end benchmark (`scripts/ci-bench.sh`) measures the idle agent's CPU time with one shell in a quiet watched repository, against the new `agent_idle_cpu` budget (1% of one core).
- Under `GPY_PROFILE=1` (#206), the `gpy prompt` line splits `theme_load_us` into `theme_resolve_us` and `theme_parse_us` and adds `plugin_discovery_us`, and each `timer=git_subprocess` line adds `git_main_us`, `git_startup_us` and `git_program`. GPY sets `GIT_TRACE2` on its git commands only while profiling; see `docs/dev/performance/benchmarking.md`.

### Security
- `serde_json` is updated to 1.0.157, which fixes RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659 (#195). GPY does not enable the `raw_value` feature the first two are in and deserializes no map with `bool` keys.
- Hardening after Starship 1.28.0's advisories (#180, #181, #182): the agent skips the `rustc` version probe where `rust-toolchain(.toml)` names a local toolchain `path`, and its git commands set `GIT_NO_LAZY_FETCH=1` (honored by git 2.45, 2.39.4, 2.43.4 and 2.44.1 or later) so a promisor remote cannot run a program. A test pins that control characters in a directory name never reach the prompt.

### Changed
- `scripts/ci-watch.sh` re-runs a gate run itself, up to three times, when its only unsuccessful jobs were never assigned a hosted runner (#220); a run with any other failure is reported as before.
- The GPY vs Starship benchmark pins Starship 1.28.0 (was 1.27.0); the published measurements still name the version they ran against.
- Language detection no longer depends on `gengo-language` (#171): its matcher tables are generated into the source tree (`scripts/gen-language-table.py`), which drops `gengo-language`, `glob`, `regex`, `serde_yaml` and the unmaintained `unsafe-libyaml` from the build. Detection results are unchanged.
- The agent allocates less while redrawing prompts after file changes (#186): template evaluation writes spans straight into the output and the watcher's path checks no longer build a component list per event. Under the `just profile-agent --mode heap` load, bytes allocated per prompt fell from about 51 KB to about 22 KB. Rendered prompts are unchanged.
- The clippy gate (`just lint`, `quality-check.sh`, `just check-platforms`) now runs its all-targets pass with `--all-features`, so the development-only `heap-profile` code is compiled on every pull request (#187).
- `gpy prompt` is about 1.2 ms faster where the bundled plugins are installed, which `gpy setup` does (#202): loading a theme no longer reads every plugin manifest unless a `themes/` directory holds the name looked up. On an Apple M4 Max outside a repository: 3.19 to 1.93 ms. Theme precedence and rendered prompts are unchanged.
- On macOS, GPY skips Apple's `/usr/bin/git` shim when it is the `git` on `PATH` and `DEVELOPER_DIR`, `TOOLCHAINS` and `SDKROOT` are unset, and runs the git `xcode-select` points at (#201). `gpy prompt` without an agent went from 9.22 to 6.50 ms in a small repository. `docs/dev/security-model.md` lists what the shim did that is now skipped.
- Plugin discovery is about 0.9 ms cheaper per prompt (#204): it checks each directory above the plugins once per pass and looks up user and group records only when a check needs them. No ownership, mode or ACL rule changed. With the bundled `hostname` and `username` segments on an Apple M4 Max, `gpy prompt` went from 3.24 to 2.36 ms.
- On macOS, GPY runs git with `LANG=C` when `LANG`, `LC_ALL` and `LANGUAGE` are all unset (#205); a gettext-built git such as Homebrew's starts about 1.5 ms faster with a locale. Git's error text in GPY warnings is then English, and programs git starts inherit `LANG=C` (`docs/dev/security-model.md`). With a locale set nothing changes.
- `gpy prompt` without a reachable agent loads the config, theme and palette once, not twice, when it scans git itself (#199): about 0.12 ms less per prompt in a repository.

### Fixed
- After a `language.detection_mode` reload, a job that already held the old detection (a queued re-render, a version probe, a detection job) can no longer put the old languages back over the re-detected ones (#230).
- `gpy prompt` warns when the configured theme fails to load and falls back to `default` outside a git repository too, not only inside one (#223).
- Changing `language.detection_mode` by config reload now re-detects languages for projects a shell is in and drops cached detections elsewhere; before, the old mode's result could remain for about an hour (#228).
- A config reload that changes only `language.confidence_threshold` now redraws language segments right away, and a reload that excludes a repository (`git.skip_paths` or an unlisted git segment) no longer leaves git cache files written by a scan already in progress (#227).
- Language segments rendered before a config or theme reload no longer land after it, an older git status can no longer replace a newer one in the prompt cache, and a reload no longer deletes git entries a refresh published while it ran (#217).
- After a theme or config change, the first prompt in a repository no shell was in at the time no longer shows the git segment, and the colour after it, as the old theme drew them (#212). The agent now deletes the cached git segments it does not re-render, so the next prompt there is rendered anew.
- A config or theme change that lands while the agent is checking a repository's git status no longer leaves that repository's git segment drawn with the old settings until its status next changes (#215). The agent renders such a result with the settings the change applied.
- `gpy theme diff` prints a removed line that is itself indented (an array element, say) as `-` plus the line. Since 0.14.0 it was shown as a list item, with the wrong indent and, on a terminal, `·` in place of `-`. `gpy plugin list --verbose` puts each plugin's header back at the left margin, above its details.
- `gpy doctor` nests a failed or warned check's `Diagnostic:`, `Remediation:` and `Hint:` lines under its result line, and reports a `gpy-agent` missing from `PATH`, or a different one there, under "Agent binary". A broken overlay theme's fix line says what `gpy theme validate` does.
- `gpy plugin validate` for a built-in plugin uses the same layout as for any other (`Plugin: gpy-core … (api v1)`, `Origin:`, `Segments:`).
- Language detection applies the path globs in its table, which never matched: `Dockerfile.*`, `Makefile.*`, `tsconfig.*.json` and `requirements-*.txt` at the top of a project are now counted for their language. A file whose first 50 KB are not valid UTF-8 (a Latin-1 byte in a licence header is enough) no longer skips the content heuristics that tell, for example, a C++ header from a C one.
- A quiet repository is no longer walked a second time for language detection when its cached git status is older than 30 seconds, which is the usual case since the reconcile scan backs off.
- `gpy-agent start` no longer releases the start lock while a daemon it forked is still starting: after the 5-second readiness timeout a second `start` could run before the first daemon had bound its socket.
- Under `GPY_PROFILE`: Bash and Zsh pass the hook timestamp only for the spellings the binary accepts (`1`, `true`, `yes`, `on`), a prompt whose theme fails to load still writes its `profile.log` line, and two processes rotating `profile.log` at once can no longer discard it.
- `gpy doctor` indents every line of a multi-line diagnostic (a TOML parse error, for one) under its check, and no longer leaves a blank line after it.
- `gpy uninstall` on a system whose `ps` is BusyBox (Alpine) no longer treats a running supervisor as already gone: it says it could not read the process table and leaves the PID alone. It cannot confirm the supervisor there, so stop it by hand.
- In a repository the agent is not watching, a new commit that leaves the branch and counts unchanged makes language detection due at once instead of after five minutes.

## [0.15.0] - 2026-12-06

### Changed
- The minimum supported Rust version is 1.100 (was 1.99), and the toolchain pin is Rust 1.100.1.
- `gpy prompt` parses only its own arguments instead of the whole CLI, saving about 0.05 ms and 300 KiB of peak memory per prompt; any argument error still prints the full CLI's message.
- Fewer dependencies (#172, #173, #174): `fork`, `sha2` and `sysinfo` are replaced by in-tree code; process start times (spotting a recycled shell PID) are read about 100× faster. `gpy uninstall` asks `ps` whether a leftover 0.8-era supervisor PID is still that supervisor.
- The idle agent uses about 1 MB less memory (9.4 → 8.4 MB RSS on a 16-core Mac): its async runtime runs two worker threads instead of one per core, and each file watcher's event queue grows as events arrive instead of reserving room for 4096 up front.

### Removed
- **Breaking:** `gpy config wizard`, the interactive full-screen configuration editor, is gone, and with it the `ratatui` and `crossterm` dependencies. Pick a theme, palette and segments with `gpy theme use <name>`, `gpy palette use <name>` and `gpy enable`/`gpy disable <segment>`; change styles by editing an overlay from `gpy theme new <name>` or `gpy theme save` (`docs/user/theme-customization.md`). Theme files the wizard wrote keep loading, and `gpy theme rebase` still slims a full copy it left.

## [0.14.0] - 2026-12-04

### Added
- `GPY_PROFILE=1` makes `gpy prompt` write one line per prompt to `profile.log` in the cache directory with the time of each phase (config, theme, git cache read, agent wait, in-process git scan, script segments, render), the git cache outcome and `startup_us`, the time from the shell launching `gpy` until it starts work, split into `spawn_us` (until `main` starts: fork, exec, dynamic loading) and `args_us` (argument parsing until the prompt work starts). See `docs/user/environment-variables.md`.

- `just profile-prompt` (macOS) builds `gpy` with line tables, samples many `gpy prompt` runs with `samply` and writes a flamegraph; see `docs/dev/performance/benchmarking.md`.

- With `GPY_PROFILE=1` the agent also writes the live-update path's timings to `profile.log` (debounce, event handling, scan, notify, doorbell broadcast, single-flight wait, `spawn_blocking` queue wait) and saturation readings (git subprocesses in flight and their run time, CPU time per refresh pass); see `docs/dev/performance/benchmarking.md`.

### Changed
- `gpy` starts about 0.8 ms faster on macOS (`gpy prompt` 4.3 → 3.5 ms, `gpy --version` 3.6 → 2.9 ms on one machine): `sysinfo` is built without its default features, so the CLI no longer links IOKit and CoreFoundation, which dyld loaded at every start. CI now fails a macOS build of `gpy` that links anything but libSystem.
- `gpy prompt` no longer rewrites its per-shell state file when nothing in it changed, and records the last command's duration there only when a script segment is enabled (the only reader). Before, every prompt truncated and rewrote the file.
- `gpy doctor` no longer ends with `All checks passed.` when it printed warnings. The summary counts them (`No check failed; 3 warnings.`), lists each once, and shows the command that clears it (`→ gpy theme rebase starship`); it still exits `0` unless a check failed. Several unknown keys in one config or theme file are one warning with the keys listed under it, and paths under your home directory print as `~`. The "Theme overrides" section is one result line per theme file (`! starship: full copy, inactive, fails to load`) with its cause, fix command and, with `--verbose`, recovery options as nested lines. The recovery hint in a stale theme's error is a list of commands instead of one long sentence.
- `gpy doctor` lists only the `GPY_*` variables that are set or ignored in "Agent tuning" and "Prompt environment", and counts the rest. `gpy doctor --verbose` lists every variable as before.
- `gpy doctor` prints each check as one line, `<marker> <Check>: <result>` (was `Checking <check>... <marker> <result>`), with what it found indented under it: the config and theme file read (`Path:`) and their warnings, with the unknown keys listed. The "Theme" and "Palette" checks read `'default' is active`. The "Plugins" list marks each plugin `[builtin]` or `[user]`, a plugin segment whose plugin has the same name is shown once, and the shell integration checks name every shell: one without the GPY block reads `Not set up; run `gpy setup --shell fish` …` or `Not set up (fish is not installed)`. A broken inactive theme override shows its cause on one line instead of the full diagnostic and four recovery commands; `gpy doctor --verbose` prints it all. A script segment whose trial prints nothing is no longer a warning, and each enabled plugin segment's trial is one line (`✓ username (plugin username): ran in 4 ms …`) instead of three. On a terminal, headings are bold, fix commands cyan and defaults dim (off with `NO_COLOR`).
- `gpy plugin validate` and `gpy plugin new` use the doctor layout: `Plugin: demo 0.1.0 (api v1)` with `Path:`, `Entry:`, `Segments:` and `Requires:` lines, capitalised `Segment:` blocks (`Description:`, `Command:`, `Inputs:`, `Environment:`, `Cache:`) and `Script check:` result lines; `plugin new` prints `Plugin: <id> created` with `~` paths. `gpy status` keeps its fixed `key: value` lines, which scripts read.
- `gpy segments` prints a table (segment, enabled, origin, default) instead of `[x]`/`[ ]` lines, and `gpy theme validate` and `gpy palette validate` print `Theme: 'default' is valid` with a `Source:` line (a failure prints `Reason:` and a `Remediation:` list). Doctor, segments and the lists name an origin `builtin` (built in or bundled) or `user`; `gpy plugin list` still says `first-party`, `bundled` or `user`. A neutral doctor result (a skipped check, a shell that is not set up) shows an `i` marker, and the `Plugin Performance` section is `Plugin performance`.
- `gpy config list` prints one row per key (key, access, description) in aligned columns instead of three lines per key.
- `gpy plugin list` prints a table (name, version, origin, state, segments). The per-plugin API version, entry type, root and script-segment lines moved to `gpy plugin list --verbose`.

### Fixed
- With `GPY_PROFILE=1`, the timed-operation lines (`git_total`, `native_get_status_v2`, …) go to `profile.log` as `timer=<name> elapsed_us=<n>` instead of printing as `Warning: [profiling] …` on the terminal during `gpy prompt`.
- `gpy setup` appends its rc block with `\r\n` line endings to an rc file that uses them, instead of leaving a file with mixed endings.
- A config with both `[plugin.Foo]` and `[plugin.foo]` is refused with an error naming the segment, instead of silently keeping one table and dropping the other's settings. Segment names are case-insensitive, so they are one table written twice.
- Warnings logged before the agent's first run (for example by `gpy prompt`) reach `agent.log`: the log's directory is now created, private to you, when it is missing.
- A Starship import with a configured `git_branch` or `git_status` and no `format`, or `format = "$all"`, keeps the git state (rebase, merge) in the git segment, as Starship draws it.
- With `GPY_COLOR_DEPTH=none` the Bash and Zsh prompt no longer keeps empty `\[\]` and `%{%}` markers where a colour-only sequence was dropped.
- With `language.detection_mode = "content"` or `"hybrid"`, the first prompt in a repository no longer walks it a second time about 30 seconds later when nothing changed. The first detection now records the git status it saw, so the first status refresh finds it current. One extra walk per repository per agent start is gone (0.06 s of CPU at 19,000 files).

## [0.13.0] - 2026-12-01

### Changed
- With `language.detection_mode = "content"` or `"hybrid"`, the agent no longer re-walks every watched repository every 5 minutes. A repository whose working tree reported no change is re-walked once an hour; one that changed, or whose working tree is not watched, keeps the 5-minute limit. A commit, checkout or pull now re-detects after 30 seconds even when it moves no status count (before, a pull with no prior fetch waited for the 5-minute limit).
- A content-mode language scan reads the tree once instead of twice, compiles its exclusion patterns once per agent instead of once per scan, and on macOS uses at most 4 threads instead of one per core. On a 16-core Mac a scan of 5,000 files went from 429 ms of CPU and 40 ms to 62 ms and 19 ms. The 20,000-file limit above which these modes fall back to `"markers"` now counts only files the scan visits, so vendored and documentation trees no longer count toward it.
- The stash count is read from the stash reflog file instead of running `git stash list`, so a status refresh runs one git process instead of two (CPU per refresh 17.6 ms to 6.5 ms on a 100-file repository). Repositories on git's reftable backend still run `git stash list`.
- The periodic rescan that catches changes the file watcher missed now backs off for a repository that stays quiet: after a rescan that finds nothing new it waits 90 s, then 3 min, then 4.5 min between rescans, while the working tree is watched and no change is reported. A reported change, or a rescan that finds one, returns the repository to every 45 s. An idle agent watching 10 repositories ran 40 `git status` processes in 16 minutes instead of 210. Setting `GPY_RECONCILE_INTERVAL_SECS` keeps a fixed interval for every repository.

## [0.12.2] - 2026-11-26

### Changed
- Dependencies: `notify` 8.2 to 9.0 (the file watcher now applies path batches through `Watcher::update_paths`) and the semver-compatible updates in `Cargo.lock`, including `gengo-language` 0.15.1. The GPY vs Starship benchmark pins GPY v0.12.1 and Starship 1.27.0, and `prompts.sh` accepts a relative `--gpy-dir`.
- Performance figures in the README and `docs/user/performance-vs-starship.md` re-measured on 2026-11-26 (macOS).

### Fixed
- `gpy setup` deleted the user's own plugins when `XDG_DATA_HOME` and `XDG_CONFIG_HOME` resolve to the same directory, because it replaces `<data root>/plugins` with the bundled plugins. Setup and the post-upgrade refresh now refuse when the data and config directories overlap, and `gpy uninstall` leaves the plugin directory alone in that layout.
- A plugin manifest or `starship.toml` with raw control characters could write terminal escapes (window title, clipboard, cursor moves) through `gpy plugin validate`, `plugin list`, `doctor` and `theme import`, because a TOML parse error quotes the offending line. Error messages, plugin diagnostics and import warnings now show control characters as `\u{…}`.
- On Linux, a prompt (and the shell's exit hook) could hang with no limit when the agent stopped accepting connections, because `gpy prompt` connected to its socket with a blocking `connect` before any timeout applied. The connect no longer waits: a full accept queue counts as a late agent and opens the late window, and refreshes are not sent while it is open.
- `gpy theme new "my theme"` (and `theme save`, `theme import --name`, `palette import --name`) wrote a file under a name that theme discovery skips, so `theme use` then failed with a misleading "file name differs" error and `list` never showed it. These commands now refuse names outside ASCII letters, digits and `. _ + @ -` (or starting with `.`), and a base16 scheme name such as `Rosé Pine` imports as `rose-pine`.
- Git and language segments used the colour depth of the terminal that started the agent, because the agent encoded them at that depth and cached them with no depth key, so Terminal.app could get 24-bit colour when iTerm2 had started the agent, and the reverse. The agent now always renders 24-bit colour, and `gpy prompt` fits the whole prompt to its own terminal or `GPY_COLOR_DEPTH`; a change to `GPY_COLOR_DEPTH` applies at the next prompt without restarting the agent. `gpy-agent oneshot` fits its output the same way.
- An excluded repository (`git.skip_paths`, including through a symlink) could keep showing a frozen git segment for up to 14 days after an agent restart or a config edit made while the agent was stopped, because only a config reload removed its cached files. The agent now removes them whenever it refuses the repository, and lets the repository publish again once it is no longer excluded.
- `GPY_AGENT_ENABLED=1` could not override `agent.enabled = false`: the prompt treated the agent as on, but every start exited 6 and the supervisor used up its attempts. Start and `gpy doctor` now read the variable first, so the environment wins in both directions, as documented, and both name `GPY_AGENT_ENABLED` when it is what turned the agent off.
- With the agent stopped, crashed or refusing a directory, Bash and Zsh drew no git segment, or a frozen one, instead of the documented in-process fallback, and a socket file left by a crashed agent counted as a running agent. Every shell now draws git in process in these cases.
- After `exec bash`/`zsh`/`fish`, or in a new shell that reused a PID, script segments the old shell had turned off stayed off, and per-shell files piled up in `refresh-throttle/`. Each shell now passes a token drawn at startup, so a new shell at the same PID starts fresh, and a shell's first prompt removes the files of shells that are gone.
- `gpy setup` kept a Bash or Zsh rc block from 0.8 or earlier, which sources `~/.config/gpy/{bash,zsh}`, while telling you to `rm -rf` that directory; once you did, every new shell failed. Setup now rewrites those blocks to load the files from the data directory, as it already did for Fish.
- On a repository where `git ls-files` fails (a timeout or a broken index), the watcher reran it on every event for a gitignored path instead of every 30 s. A failed listing now waits for the 30 s retry or the next index change.
- Prompts under long non-ASCII paths never showed the language segment, and their git segment was always cold. On macOS, repositories whose paths differ only in letter case or Unicode form shared cache files, and all paths that are not valid UTF-8 shared a single one. Cache file names are now lowercase ASCII escaped from the path's bytes and split by bytes; existing cache files age out through the 14-day sweep.
- With the polling fallback, a repository below any directory named `objects` had its git metadata polled by whole-second mtime, so a branch switch or commit within the same second could go unnoticed. Only the part of the path inside the git directory is checked now.
- With the polling fallback, the git directory of a linked worktree or a `--separate-git-dir` repository, and a bare repository shared by worktrees, were polled by whole-second mtime, and a separate git directory's object store was walked on every poll. These directories are now registered as git directories before their watch is armed.
- A failed watch re-arm released the old watches first, leaving the repository unwatched while the log said the previous watch was kept. The old watches are now restored.
- A version file edited while a version probe for that project was running could leave the old version showing for a day. A probe whose project was invalidated mid-run now stores nothing.
- The language segment ignored mise config other than `.tool-versions`, `mise.toml` and `.mise.toml` (for example `mise.local.toml`, `.config/mise/config.toml`, `mise/config.toml` or `.mise/config.toml`), so versions came from the system tool instead of `mise exec`, and edits to the `config.toml` forms never refreshed it. gpy now detects and watches every fixed file name mise documents, including the global `~/.config/mise/config.toml`.
- With Python older than 3.4 as `python`, the language segment showed no version, because those versions print `--version` to stderr. The probe now reads the other stream when the first has no version.
- After a theme reload, a repository idle for more than 30 s kept its old-theme git segment, and language segments outside git were not re-rendered. The reload now re-renders every cached status and finds languages at their project root.
- A config reload rejected because the new palette could not render the new theme still switched the theme. The palette check now runs before any theme is applied.
- A writable directory whose real path is not valid UTF-8 always showed the read-only lock. The check now uses the path itself.
- Paths that are not valid UTF-8 in `git status` output were merged into one entry, undercounting changes. Git output is now parsed as bytes.
- A shell tracking file named `0` made the agent send SIGURG to its own process group. File names that are not plausible process IDs are now ignored.
- `gpy prompt` read its `GPY_*` flags by its own rule: padded values were ignored and `GPY_DEBUG` accepted spellings the docs did not list. Every `GPY_*` flag is now read by one rule (`1/true/yes/on`, `0/false/no/off`, case-insensitive, surrounding whitespace ignored), an unrecognised value is logged instead of ignored silently, and `gpy doctor` lists the prompt's variables in a new "Prompt environment" section.
- `gpy prompt` printed a warning (an ignored `GPY_*` value, a config error) on every prompt when two different warnings were active, because each defeated the other's repeat check. Each warning now prints once per shell session; the warning log still records every occurrence.
- In Bash and Zsh, a clock that stepped backwards while a command ran left the next prompt as a bare `❯ `, because the hook passed a negative `--duration-ms`. A negative elapsed time now passes no duration.
- On a Fish beta, every new shell printed `Integer 0 in '0b1' followed by non-digit`, and a 4.2 beta lost the transient prompt. The version check now reads only the leading numbers.
- An rc block that sources `"$HOME/…"` made `gpy doctor` report a missing file and stopped the background refresh after an upgrade. A leading `$HOME` or `${HOME}` is now expanded.
- Two background refreshes after an upgrade, or one running next to `gpy setup`, could replace the same shell files at once, and a rollback could leave old scripts under the new version stamp. Installs now take `<data dir>/.gpy-setup.lock`: a background refresh that finds it taken skips (a later prompt retries), `gpy setup` waits up to 30 seconds, and `gpy uninstall` removes the file.
- With `GPY_BUNDLED_PLUGIN_DIR` set, `gpy doctor` told you to run `gpy setup` to install missing bundled plugins, but setup only installs into the data directory. Doctor now names the variable instead.
- With `~/.bash_profile` symlinked to `~/.bashrc`, every `gpy setup --shell bash` reported that the block in `~/.bash_profile` differs from the current text. A login file that resolves to `~/.bashrc` is now left alone.
- `gpy uninstall` left a stray `\r` or an extra blank line in an rc file converted to CRLF line endings after setup. Removal now matches the block's own line ending.
- The `rm -rf '<path>'` commands `gpy uninstall` prints broke on a path containing a single quote. They are now quoted correctly.
- `gpy config set plugin.<segment>.<key>` added a second `[plugin.<segment>]` table when the file spelled the segment in mixed case, and the loader then dropped one of the two. The write now updates the table as the file spells it.
- In `gpy config wizard`: declining the Ctrl-C quit prompt while filtering left a hidden filter applied; moving up in a scrolled list kept the highlight on the bottom row; a palette that failed to load was only rejected after the wizard exited, losing the session; a config write that failed after the theme file was written left a partial save; the cursor stayed hidden after a crash in release builds; and the preview ignored `GPY_COLOR_DEPTH` and the Terminal.app 256-colour downgrade.
- `[ui.segment_close]` colours were never exported, so the live prompt drew a segment's closing delimiter in `segment_open`'s colours while the wizard preview used `segment_close`'s. The prompt now uses `segment_close`'s.
- `gpy theme save <name>`, where `<name>` is the active builtin or plugin theme, skipped the documented `[y/N]` confirmation. It now asks before writing the overlay.
- `gpy theme import` from Starship: `directory.truncation_length = 0` (no truncation) became truncation; `$time` or `$all` turned on the clock that Starship hides unless `[time]` sets `disabled = false`; and `git_status` symbols, `git_state` and `right_format` were dropped without a warning, with the branch glyph glued to the name. The import now shows the full directory, includes the clock only when enabled, imports the plain `staged`/`modified`/`untracked`/`conflicted` symbols as git icons, maps `git_state` to `$state`, keeps the branch glyph apart from the name, and warns about what it cannot carry.
- A plugin manifest could declare the segment names `lang` or `character`, which can never work as plugin segments. Validation, discovery, `gpy plugin install` and `gpy plugin new` now reject every reserved name.
- `gpy plugin install --force` could back up a different plugin, or a directory with no manifest, that sat at the target path, and on a case-insensitive volume it failed to replace a case-variant directory of the same plugin. `--force` now replaces only a copy of the same plugin id and refuses anything else.
- `install.sh` aborted when `GPY_SHELL` had trailing whitespace. It now passes the trimmed shell to `gpy setup --check`, as `install-oneline.sh` does.
- `scripts/cleanup-test-agents.sh` never stopped an orphaned test agent. It now recognises them by `GPY_AGENT_SOCKET_PATH` in their environment, and gains `--dry-run`.

### Changed
- A relative `GPY_CONFIG_PATH`, `GPY_AGENT_SOCKET_PATH`, `GPY_BUNDLED_PLUGIN_DIR` or `GPY_DEBUG_LOG` is now ignored, with a one-line warning and a `gpy doctor` warning. Before, each command resolved it against its own working directory, so a shell that changed directory reached a different socket or config and started another agent. Use an absolute path (`~/` and `$HOME/` are expanded by the shell). A non-UTF-8 `GPY_DEBUG_LOG` is now written to exactly that path.
- A release run that publishes (a tag push, or a manual run with `publish=true`) now fails in `validate` when the tag already exists at a different commit, or when a release for the version already exists. A new `replace_assets` input (default false) opts in to replacing an existing release's assets.

### Security
- Per-shell state under `<runtime root>/refresh-throttle/`, which holds script output and declared environment values, was world-readable (0644 files in a 0755 directory). Files are now created 0600 and the directory 0700, and a shell's first prompt tightens a directory an older gpy left open.
- Documented a limit of `-c core.fsmonitor=false`: a repository-local `filter.<driver>.clean` or `filter.<driver>.process` command still runs during `git status` in that checkout. gpy does not detect or disable filter drivers.

## [0.12.1] - 2026-11-20

### Fixed
- An upgrade that runs no `gpy setup` (`brew upgrade`) left the old agent running and the shells on the previous version's files. The next prompt now replaces an agent of another version and, in the background, refreshes the shell files `gpy setup` installed; rc files are left alone. Upgrading from 0.12.0 or earlier still needs `brew postinstall jpease/tap/gpy && gpy setup` once.

### Changed
- Dependencies: nix 0.32, fork 0.12, sha2 0.11, sysinfo 0.40. When the process table cannot be read, `gpy uninstall` leaves a supervisor PID it cannot confirm alone.

## [0.12.0] - 2026-11-19

### Changed
- Every Bash, Zsh and Fish prompt is drawn by one `gpy prompt <shell>` process; the shell files only time commands, repaint and swap in the transient line, and `gpy prompt` starts, registers and supervises the agent and runs script segments. Against 0.11.0 on macOS, Bash prompts are about 3.5× faster (14.7 → 4.4 ms), Zsh about 1.7 ms slower (2.2 → 3.9 ms) and Fish even (about 3.3 ms).
- `config.toml` and the theme are read on every prompt, so an edit shows at the next prompt without a reload.
- No IPC client is needed any more: `socat` and `nc` are no longer used, and `gpy doctor` no longer checks for them.
- Script segments see a declared `env` name only when it is exported (Bash used to forward unexported shell variables too). Their cache lives in `<runtime root>/refresh-throttle/<pid>.scripts` instead of shell variables, and their runner is built into `gpy`.
- Bash shows the duration pill only after a command ran, as Zsh and Fish do; an empty Enter used to show the previous command's duration again.
- An enabled segment that is neither built in nor a script segment is skipped.
- `gpy setup` removes the `core/` and `segments/` directories an earlier release installed in the shell trees.
- Supervisor-only and `agent.timeout_seconds` changes no longer ring the shells' reload doorbell: `gpy prompt` reads them from the config on every prompt.

### Removed
- **Breaking:** Fish `.fish` file plugins (`entry_type = "file"`) are rejected at discovery and install. Rewrite one as a script segment ([docs/dev/plugins.md](docs/dev/plugins.md)).
- **Breaking:** the `gpy-prompt-reload` shell function (all three shells) and Fish's `gpy-prompt-debug` are gone: no shell state is left to reload. Config edits show at the next prompt; use `gpy doctor`, `gpy debug prompt` and `gpy debug paths` to inspect.
- **Breaking:** `gpy-agent theme export` and the `theme-export.{fish,zsh,bash}` cache files are gone, since `gpy prompt` draws every prompt. A script that sourced them should call `gpy prompt <shell>` or read `config.toml`.

### Fixed
- A prompt render no longer slows down as the instant-prompt cache grows: checking for a cached git or language segment used to glob the whole cache directory (about 215 ms in Fish and 1.2 s in Zsh at 29,000 files); a per-repository marker file now answers it. A cache from an older agent gains its markers on the next refresh, so a language segment can be missing for one prompt.
- `gpy` starts about 2 ms faster on macOS (3.6 → 1.9 ms for `gpy --version`), which every CLI call and tab completion pays: shipped binaries are linked with `-dead_strip_dylibs` and fat LTO, so dyld no longer loads system frameworks the CLI never calls. `gpy-agent` keeps the frameworks its file watcher uses.
- With `ui.show_icons = false` the default theme's git segment no longer shows two spaces before the branch name: the empty branch symbol now takes its separator with it. A custom theme that pads the segment itself (`[ $symbol $branch]`) gets the same result with `[ ($symbol )$branch]`.
- On a heavily loaded machine, a script segment could outlive its deadline for good under Bash 5: when the runner had not yet reported the script's process group by the deadline, nothing sent the script TERM or KILL, so a script that loops kept running after the prompt. The runner now signals that script itself once it starts.

## [0.11.0] - 2026-11-16

### Fixed
- Bash and Zsh find `gpy-agent` in `~/.local/bin` when it is not on `PATH` (as Fish does) for agent start, theme export and oneshot; Fish now skips a connected-but-silent agent for 5 s after one timed-out request, as Bash and Zsh do.
- A git or language reply no longer rings the shells' doorbell; shells are repainted only when the agent's rendered output changes, and with `agent.live_updates = false` requests never trigger a repaint. A client's process start time is looked up at most once per 2 s instead of a full process refresh per ring.
- `GPY_CONFIG_PATH` is honoured whenever it is set, even before the file exists; the XDG file no longer shadows it.
- With no usable `HOME`/`XDG_*` the agent and CLI fail with one clear error and the shells stay off for that session, instead of using the shared `/tmp/gpy` runtime root or a relative `./.config/gpy` config root. The bundled-plugin data root has no relative fallback either.
- The agent reuses a cached git status of an unwatched repository for up to 2 s (fixed) instead of rescanning on every prompt past the 150 ms cooldown; a status scanned under a live watch is never reused after that watch ends.
- `gpy plugin install --force` and `gpy plugin remove` keep only the newest 3 backups of that plugin id in `plugins.bak` and delete older ones.
- Fish runs one Bash child per due prompt for script segments (was up to two), registers with the agent after the first prompt is painted, and its own pills honour `GPY_COLOR_DEPTH`; the Bash and Zsh pills do too.
- A request the agent refuses (a working directory under `/etc`, `/dev`, `/proc`, `/sys`, a raw control byte in the request) now gets a `{"error":...}` line in every format; the shells treat any `{"error"` reply as a permanent refusal, never draw or memoize it, and fall back to `oneshot`. An empty reply still means the agent is alive but late. The shells' JSON escapers now write control bytes as `\u00XX`.
- Git no longer runs a repository's `core.fsmonitor` command (every agent git call passes `-c core.fsmonitor=false`); version probes no longer let `rustup`, Go or `mise` auto-install a repo-pinned toolchain; the untracked-cache setup skips repositories mid-merge/rebase.
- Bash TAB completion no longer executes `$(...)` in a theme, palette or plugin name, and only valid file stems are offered.
- Git: the agent no longer serves a cached status for a repository it is not watching (a repo with no registered shell, or any repo with `agent.live_updates = false`): it rescans, bounded by `git.timeout_seconds`. Failing repositories are negatively cached for 5 s, registration scans honour `git.timeout_seconds` and share the request single-flight, oneshot and the wizard resolve the repo through the canonical path, and the index is no longer read into memory whole.
- File watcher: nested `.gitignore`, `info/exclude` and global excludes match as git does, directory symlinks are not followed, `refs/stash` reaches linked worktrees, the event thread never runs `git ls-files`, poll mode no longer hashes `.git/index`, the health probe tests each repository's filesystem, and a path outside the canonical root no longer aborts the agent.
- Theme: a theme that fails at agent start is retried on every reload, and a reload whose templates fail keeps the current theme. Config hot-reload rejections are logged at warn level.
- Language detection: a mise timeout falls back to the direct command, `agent.live_updates = false` no longer freezes detection, concurrent probes of one key share a single run, and the markers listing is bounded.
- Prompt rendering: each language pill chains its own `prev_bg`, repeated warnings are deduplicated and `agent.log` rotates at 256 KiB, `ui.show_icons = false` covers git icons, a palette key named `default` no longer shadows the terminal default, truncation respects grapheme clusters, and template parse errors report the opener's position.
- `gpy setup` reports and retires the pre-0.9 Fish `conf.d` loader and lists old directories to remove; an incomplete rc block is reported instead of "already configured"; `gpy doctor` checks the path the rc block sources and the first `gpy-agent` in `PATH`; `gpy theme migrate` no longer renames a valid `[segments.hostname] icon`.
- Wizard: Ctrl-C quits, SIGTERM restores the terminal, save validates before writing and writes only changed settings, and a git failure no longer aborts it.
- Plugins: `plugin install` needs `--force` to take over another plugin's segment, reloads a running agent, rejects built-in segment names and escape sequences in `version`; script plugin manifests get the same ownership check as scripts; `username` works without `$USER`.
- Shells: blank Enter no longer re-shows the Fish duration, Fish retries registration every prompt, Zsh and Bash negatively cache a late agent, Zsh repaints a doorbell that arrives during `precmd`, the `nc` fallback half-closes on netcat-openbsd, clock and status renders are memoized, and `bash/gpy.bash` and the runner survive `CDPATH` and `cd` wrappers.
- Release pipeline: the fallback full gate reuses the PR gate legs (macOS, Windows, fresh install), `just bench-ci` runs on every release, a manual publish tags the built commit, and release runs are serialized per version. `install.sh` handles native Windows (binaries only) and Rosetta; `cleanup-test-agents.sh` only stops this checkout's agents.
- Release pipeline: when the PR gate already proved the tagged commit, the build, package, smoke and publish jobs now run; they were skipped because their skipped gate legs skipped them in turn.
- File watcher: the event queue holds at most 4096 events, so a burst of file changes (a checkout, `npm install`) no longer grows agent memory without limit. When the queue is full, further events are dropped and every watched repository gets a full refresh, so no change is missed.

### Added
- `GPY_COLOR_DEPTH` (`truecolor`, `256`, `16`, `none`) and an automatic 256-colour downgrade on `TERM_PROGRAM=Apple_Terminal` or `TERM=linux`.

### Changed
- `gpy theme import` output is sorted, no longer recommends the `character` segment, and imports `truncate_to_repo`, `show_milliseconds` and `disabled = true`.
- Pre-commit runs only the fast hooks; clippy runs at pre-push.
- The perf budget key `config_validation` is now `config_load`.
- `gpy setup` exits `5` (was `0`) when the rc file holds an incomplete GPY block: it still installs every file and finishes the other steps, but the shell does not load GPY. `install.sh` and `install-oneline.sh` treat `5` as a warning, finish the install and end with a line saying GPY is not active; any other setup failure still aborts them.
- `gpy uninstall` names each `~/.config/fish/conf.d/gpy_init.fish.backup.<stamp>` that `gpy setup` moved aside, says Fish does not load it, and leaves it for you to delete.

### Removed
- `GPY_SIGURG_THROTTLE_MS`: the per-path repaint throttle it tuned no longer has a caller.

## [0.10.5] - 2026-11-10

### Fixed
- When the agent cannot read a repository's git status, the prompt now shows `↑?` where the ahead/behind count was (branch and other fields come from the last good status) instead of silently keeping the old count; the next successful query restores it. (#1238)
- The agent log, `~/.cache/gpy/agent.log` (or `GPY_DEBUG_LOG`), now receives warnings by default; it stayed empty before. Failed git commands are logged once per repository and error per minute, with a count of suppressed repeats. Git error messages now include the exit status. (#1238)
- `gpy doctor` warns when the running agent's version differs from the installed binary and when the agent answers a git query with an error, each with a `gpy restart` remediation. (#1238)

### Changed
- The shells no longer compare the agent's protocol or version themselves: each shell runs `gpy-agent start` once at its first prompt and `start` keeps or replaces the agent, so an agent left running across an upgrade is replaced on either difference. The protocol-mismatch warning the shells printed is gone. (#1238)
- The release workflow skips the full Rust and shell gate when the tagged commit's tree equals that of a merged pull request whose `gate-result` passed; any doubt runs the full gate. See `docs/dev/releasing.md`. (#1238)

## [0.10.4] - 2026-11-10

### Fixed
- A shell's first prompt now runs `gpy-agent start` when the running agent's version differs from the installed binary, so an agent left running across an upgrade (same protocol, e.g. after `brew upgrade`) is replaced instead of serving stale or failed git status indefinitely. An unreadable version is left alone. (#1237)

## [0.10.3] - 2026-11-09

### Fixed
- `gpy setup --shell fish` now repoints a `config.fish` block that still sources the pre-0.9 tree in `~/.config/fish/gpy`. It used to report "GPY already configured" and leave it, so after the old tree went away `fish_prompt` ran without GPY's core files and failed with `Unknown command: __gpy_flag_value` on every prompt.

### Changed
- `gpy doctor` and the other commands print `Remediation:` lines in bold cyan on an interactive terminal, so the action to take stands out; piped output, `NO_COLOR`, `TERM=dumb` and `ui.show_icons = false` stay plain.

## [0.10.2] - 2026-11-09

### Fixed
- Fish no longer prints `set_color: Unknown color 'transparent'` on every prompt when the character, root prompt or clock text colour is `default`/`transparent` (or `match_bg`/`match_text`); these now render in the terminal default colour, as in Bash and Zsh.
- Fish: when `gpy-agent theme export` fails at shell start and no theme cache exists, the theme loader now reports the failure (exit status, and the agent's first error line with `GPY_DEBUG=1`) instead of returning success.
- The Bash integration no longer needs `realpath(1)`; on macOS 11 and 12, which do not ship it, the git segment was silently omitted and language instant-cache keys were empty. (#1224)
- Bash reads zero-padded `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS`, `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS`, `GPY_GIT_INSTANT_CACHE_TTL_SECONDS` and `GPY_LANGUAGE_CACHE_TTL_SECONDS` values (`08`, `010`) as decimal, like Zsh and Fish, instead of printing `value too great for base` on every prompt and skipping the rate limit or TTL. (#1225)
- Bash and Zsh no longer run `gpy-agent start` a second time on the first prompt after the shell started it, and no longer count that start against `max_restart_attempts`; the first health check now runs one `check_interval_seconds` after startup, as in Fish. (#1226)
- The shells no longer treat the git background-colour cache file, or the cache of a neighbouring `<dir>.git` repository, as a cached git entry; with the agent down the git segment is omitted cleanly instead of leaving a gap with wrong separators. (#1227)
- The shell integrations now agree with the agent on a relative `GPY_AGENT_SOCKET_PATH` (it is resolved once, against the directory the integration loaded in), honour `GPY_IPC_TIMEOUT_MS=0` on the `nc` transport instead of waiting one second, keep working when a Bash `PROMPT_COMMAND` string ends in `&`, and reach an agent whose socket path contains `,`, `:`, `!`, `\`, `'` or `"` through socat. (#1228)
- With `ui.directory.truncate_to_repo = true`, the directory segment now re-renders on the next prompt after `git init` or removing `.git` in the current directory tree instead of waiting for the next `cd` (Bash, Zsh, Fish). (#1229)
- `gpy setup` no longer fails with `stream did not contain valid UTF-8` on an rc file (or `.profile`) that is not UTF-8 and has no GPY block yet; it appends the block as it does for any other file.
- `gpy setup` recognises its block in an rc file with CRLF line endings: an up-to-date block is left alone instead of being reported as edited, and an older block is upgraded in place keeping CRLF.
- The `Next: ... source <rc>` hint after `gpy setup` quotes the rc path.
- `gpy uninstall` no longer removes the binaries, shell files and runtime directory while the agent is still running. When `gpy-agent stop` fails it now removes nothing, prints the `kill <pid>` hint and exits 1; re-run after stopping the agent.
- Turning `agent.live_updates` on in a running agent now starts the clock repaint and reconcile scans at once instead of after the next 60-second maintenance tick.
- `gpy-agent start` no longer unlinks a socket it could not connect to (permission errors, a full backlog) and forks a duplicate; it reports the socket as unverifiable. `gpy-agent stop` removes a stale socket only under the start lock and only while the path still holds the socket it probed.
- An IPC request line of exactly 64 KiB is answered instead of silently dropped: the connection guard no longer counts the terminating newline, and closes a connection only for more than 64 KiB sent without a newline.
- A `git rebase --rebase-merges` stopped on a conflicting merge step shows `REBASING N/M`, not `MERGING N/M`; the rebase directories now take precedence over the `MERGE_HEAD` the step leaves behind, as in `git status`.
- The rebase step counter's total no longer undercounts interactive rebases whose `git-rebase-todo` exceeds 64 KiB; the plan is counted line by line and the counter is omitted (not wrong) past 1 MiB.
- `gpy config set language.confidence_threshold 0.3` writes `0.3`, not `0.30000001192092896`, and `gpy config show language` prints the same.
- `[language.icons]` keys and `language.enabled_languages` entries written as aliases (`rs`, `js`, `ts`, `golang`, …) now apply; they are read as their canonical language, as `gpy config set` already wrote them. Theme `enabled_languages` lists accept aliases too.
- `gpy config set` rejects `language.filter = 0` (which showed no language) and `git.max_ahead_behind` above `4294967295` (which acted as that cap) instead of accepting them; hand-edited files keep loading as before and the reference now documents both. Configuration reference: `[git.icons]` accept an empty string (bare count); `ui.directory.max_length` counts characters rather than columns and drops the ellipsis only at `1`.
- The directory segment contracts the home directory to `~` when `HOME` ends in a slash (`/home/u/`).
- `gpy theme import --stdout` no longer writes `enabled_segments` to `config.toml` when `--apply-layout` is also given; the two flags are now rejected together as a usage error (exit 2).
- Two plugins providing the same segment name no longer disagree about which one renders: a user plugin owns the name over a bundled one, and within one source the plugin with the lexically smaller id owns it; the other plugin is dropped with a diagnostic shown by `gpy doctor` and `gpy plugin list`, and `gpy plugin install` refuses a plugin that would be dropped.
- `gpy config wizard` no longer asks `Discard changes and quit?` when every theme option was toggled back to its starting value.
- In `gpy config wizard`, selecting a theme that fails to load no longer discards the unsaved edits of the theme you stay on.
- `gpy theme diff` no longer reports a copy as identical when it differs only in line endings or a missing final newline; the diff shows those lines and prints `\ No newline at end of file` like `diff -u`.
- The manual removal checklist in `docs/INSTALL.md` no longer deletes a `fish_prompt.fish` that is not GPY's symlink; it applies the same guard as `gpy uninstall` and restores the newest backup only when the prompt is gone.
- `install.sh` and `install-oneline.sh` accept `GPY_SHELL` case-insensitively and treat a blank value as unset, matching `gpy setup`; `GPY_SHELL=Zsh` no longer installs the binaries without shell integration.
- `scripts/bench.sh --ci` converts Criterion medians to nanoseconds before rounding; a `1.49 ms` result is no longer checked against the budget as `1 ms`.
- `scripts/check-privacy-patterns.sh` matches the whole home-directory component, so a dotted home directory such as `me.smith` is no longer accepted as the allowlisted example user `me`.
- Contributor scripts: `test-fresh-install.sh` runs under macOS bash 3.2, `cleanup-test-agents.sh` prints the agent count once, `install-hooks.sh --uninstall` fails when `prek` is missing and no longer claims to reset `core.hooksPath`, and `install-dev.fish` honours a relative `CARGO_TARGET_DIR`.

### Changed
- A `__gpy_agent_supervisor_loop` process left by GPY 0.8 or older is no longer stopped at the first Fish prompt (that cleanup was removed in 0.10.0); `gpy uninstall` still stops it.

## [0.10.1] - 2026-11-01

### Fixed
- The agent no longer keeps showing stale untracked files from git's untracked cache. After an index write it compares the cached status with an uncached walk and, on a mismatch, reports the correct result and has git discard the stale cache. (#1204)

## [0.10.0] - 2026-11-01

### Changed
- **Breaking:** removed spellings that were deprecated in 0.9.0: the config keys `git.enabled` and `language.enabled` (use `gpy disable git` / `gpy disable language`), the theme keys `ui.prompt_icon`, `ui.prompt_color` and `[ui.recommended] show_icons` (use `[segments.character] success_symbol`/`success_color`), the Fish functions `prompt-reload` and `prompt-debug` (use `gpy-prompt-reload` / `gpy-prompt-debug`), the Fish variables `GPY_SHOW_LANGUAGES`, `GPY_MINIMAL_SEGMENTS` and `GPY_TEST_SEGMENTS`, `gpy lang versions on|off` (use `gpy config set language.show_versions`), `gpy-agent oneshot status` (use `oneshot exit-status`), `gpy-agent theme export --format` (use `--shell`), and the migration from the old shell and bundled-plugin directories (run `gpy setup` on 0.9.x first, or remove the old trees by hand). A `config.toml` or theme that still sets a removed key is reported by `gpy doctor` as unknown and the key has no effect. The warnings for the old meanings of `GPY_AGENT_ENABLED`, `GPY_AGENT_SUPERVISOR_ENABLED`, `GPY_SHOW_STATUS`, `GPY_PROFILE` and an empty `GPY_DEBUG_LOG` are gone; the new meanings are unchanged.

## [0.9.0] - 2026-11-01

### Changed
- Library API: `language::version::ReleaseSource` is renamed `VersionSource`; `detect_language_release[_at]` → `detect_version[_at]`; `lookup_language_release_at` → `lookup_version_at`.
- Library API: `cache::get_theme_export_cache_path` → `fish_theme_export_path`; `cache::theme_export::theme_export_dir` is removed (use `paths::gpy_cache_dir`); the four `*Source`/`Discovered*` palette and theme aliases are removed (use `config::discovery::{Source, Discovered}`).
- Library API: `security::PathValidator::validate_path` and `security::PidValidator::validate_pid_liveness` become free functions `security::validate_path` and `security::validate_pid_liveness`.
- Library API: `RepositoryState::InProgress` and `language::metadata::get_icon_key` / `LanguageMeta::icon_key` are removed (use `get_canonical_name`); `WatchCoordinator::flush_pending_events` is available only with the `test-support` feature.

- INSTALL.md puts the install methods first, and manual installation uses the release's shell-files archive and `gpy setup`.
- README: states the `socat`/`nc -U` requirement for Bash and Fish and what `gpy setup` does without a Nerd Font, and links the dated benchmark instead of repeating it.
- Docs: every environment variable is listed on one page, `docs/user/environment-variables.md`, with deprecated ones and what to use instead. `GPY_SHOW_STATUS` is documented for all three shells.
- **Breaking:** The theme export no longer exports `GPY_AGENT_*`, `GPY_GIT_*`, `GPY_LANGUAGE_*` and `GPY_UI_*` config values into the environment; scripts that read them should run `gpy config get <key>`. Run `gpy setup` after upgrading so your shell scripts match the agent. An exported `GPY_AGENT_ENABLED`, `GPY_AGENT_SUPERVISOR_ENABLED`, `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS` or `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS` now overrides `config.toml`. Boolean `GPY_*` switches accept `1/true/yes/on` and `0/false/no/off`: `GPY_AGENT_ENABLED=off` now disables, and in all three shells `GPY_SHOW_STATUS=true` now shows the indicator (a one-time warning names each case). `GPY_AGENT_BINARY_PATH` and `GPY_VERBOSE` (both undocumented) are no longer read; use PATH and `GPY_DEBUG`.
- **Breaking:** Shell integration files and bundled plugins move from `~/.config/fish/gpy`, `~/.config/gpy/{bash,zsh}` and `~/.config/gpy/bundled-plugins` to `$XDG_DATA_HOME/gpy` (default `~/.local/share/gpy`). Run `gpy setup` once after upgrading; it updates your rc file and tells you which old directories to remove after restarting your shells. (#1155)
- Zsh no longer turns off `prompt_bang` for the whole session, renders the prompt without a subshell, and no longer creates `gpy_relay_*` files in `$TMPDIR`.
- The Bash integration starts fewer processes per agent request.
- **Breaking:** `GPY_*` variables follow one rule (`docs/user/troubleshooting.md`): flags accept `1/true/yes/on` and `0/false/no/off`; an unrecognised value is ignored and logged once. `GPY_PROFILE` enables profiling only for a true spelling (`1`, `true`, `yes`, `on`); any other value (including `0`, an empty value, or a word such as `debug`) used to enable it and no longer does. An empty `GPY_DEBUG_LOG` no longer enables logging; set a file path. An unrecognised or empty `GPY_WATCH_WORKTREE` no longer forces worktree watching on; use a listed spelling.
- **Breaking (library):** `watcher::DEFAULT_DEBOUNCE_MS` and `watcher::DEFAULT_THROTTLE_MS` are removed; the defaults now live in `env_config`.
- **Breaking:** `ui.enabled_segments` is the only switch for a segment. `git.enabled` and `language.enabled` are deprecated; use `gpy disable git` / `gpy disable language` instead. A `false` value still hides the segment, and `gpy doctor` warns. The agent no longer watches or scans git, or detects languages, for an unlisted segment. `gpy disable git|language` removes the list entry, and `gpy enable` puts a built-in back at its default position.
- **Breaking (library):** `GitSettings::is_enabled_for` is replaced by `Config::git_enabled_for`.
  Deprecated spellings: config keys `git.enabled` and `language.enabled`, deprecated in the release that ships this change (for the umbrella removal task).
- **Breaking:** the theme keys `ui.prompt_icon` and `ui.prompt_color` are deprecated. The shell-drawn prompt symbol now follows `[segments.character] success_symbol`/`success_color`, so it matches the agent-drawn one. A theme that sets the old keys keeps working for this release (`gpy theme validate` and `gpy doctor` warn). The `default` and `text` themes' fallback symbol is green instead of white.
- **Breaking (library):** `config::DEFAULT_UI_PROMPT_COLOR` is removed, and `UiTheme.prompt_icon` is `Option<Icon>` instead of `Icon`.
  Deprecated spellings: theme keys `ui.prompt_icon` and `ui.prompt_color`, deprecated in the release that ships this change (for the umbrella removal task).
- **Breaking:** `gpy theme use <name> --force` applies every setting the theme recommends and prints each change as `old → new`. It no longer guesses which values you set by hand. A theme's `[ui.recommended] show_icons` is ignored and deprecated (`gpy setup` decides `ui.show_icons`).
  Deprecated spellings: theme key `ui.recommended.show_icons`, deprecated in the release that ships this change (for the umbrella removal task).
- A directory path shortened by `ui.directory.max_length` starts with `…` (one character), like a shortened branch name, instead of `...`.
- **Breaking (library):** `config::loader::{load_theme, load_named_theme, load_theme_file, load_theme_from_path}` move to `theme::load` (`load_theme_from_path` is test-only), `config::schema` is renamed `config::location`, and `template::RenderContext` is renamed `template::EvalContext`.
- **Breaking:** Fish no longer runs a background supervisor process; like Bash
  and Zsh it checks the agent on the prompt every
  `agent.supervisor.check_interval_seconds` and restarts it in the background.
  `GPY_SUPERVISOR_RESTART_RATE_LIMIT_SECONDS`,
  `GPY_SUPERVISOR_LONG_BACKOFF_SECONDS`, `GPY_AGENT_AUTOSTART_MAX_ATTEMPTS` and
  `GPY_AGENT_AUTOSTART_RATE_LIMIT_SECONDS` are deprecated and have no effect;
  use `[agent.supervisor]` in `config.toml`. A supervisor left running by an
  earlier version is stopped at the first Fish prompt. No shell waits for the
  agent to start any more, and none kills a wedged agent: stop it with
  `gpy-agent stop` or `kill`.
- `just check` is the pre-push check and now fails on a missing optional tool,
  as CI does (`GPY_GATE_STRICT=1`); `just check-fast` stays lenient. `just test`
  runs the repo, Bash and Zsh suites too. **Breaking:** `just test-fish` is
  replaced by `just test-shell`; `just install` is renamed `just install-dev`;
  `install-dev.fish --fish-only` is renamed `--files-only`. `just audit` exits
  non-zero when the scan cannot run, and `just clean` no longer removes a root
  `target/`.
- Script segment breaker messages are the same in Fish, Bash and Zsh, and
  `gpy setup` installs the one script runner, `bash/core/g_runner.bash`, into the
  Fish and Zsh trees instead of the repository keeping three copies (#1149).
- The 800-line file-size check now covers test files; the existing over-cap
  test files are listed in `scripts/file-size-allowlist.txt` and may not grow
  (#1112).
- Library API: `git::find_git_dir_only` is renamed `git::find_worktree_root`; `git::native::parser::{V2ParseResult, V2ParseRecords}` and `V2ParseState::into_records` are removed (`parse_v2_records` returns `V2ParseState`).

### Fixed

- Docs: Advanced Configuration examples work in Bash and Zsh as well as Fish, the config reset recipe no longer moves themes and plugins, and the theme `[ui]` keys the Starship importer writes are documented.
- Docs: the git timeout default is 10 s everywhere, and `agent.timeout_seconds` is described as the agent's request timeout, not the shell's wait. The configuration reference is the one place defaults are listed, and a test keeps it in step with the code.
- Bundled `hostname` and `username` plugins declare version and `min_gpy_version` 0.7.1, the release that introduced them.
- `gpy config set` on a list key names the command or file to use. (#1164)
- Six or more busy repositories no longer cause rewrites and prompt repaints
  of unchanged cache files (#1141).
- The Bash integration passes the real exit status to an existing `EXIT` trap
  instead of 0 (#1105).
- On macOS, script segments whose file, directories or ancestors carry an ACL
  letting another principal write them are no longer trusted (#1106).
- A detached HEAD no longer shows as `main` when git cannot report its short
  hash; the prompt shows the commit's first 7 characters (#1138).
- A `Makefile` no longer makes Go, Rust or other repositories show C. It counts
  as C evidence only when no other language has any, and no longer marks a
  project root outside git (#1139).
- A background git revalidation that overlaps a file edit no longer discards
  the fresh branch and ahead/behind counts, and the 30 s status TTL counts from
  the last full scan (#1140).
- `gpy-agent start` no longer evicts an agent that is only overloaded and
  dropping connections (#1133).
- `agent.enabled = false` now stops `gpy start`/`gpy-agent start` and the
  shells' autostart even when another key in `config.toml` is invalid;
  `gpy-agent theme export` then exports `GPY_AGENT_ENABLED=0` (#1135).
- The Bash rc block written by `gpy setup` loads GPY only in interactive Bash,
  so `bash -lc` no longer starts the agent, and the login loader no longer
  makes `sh` login shells error on `source`. `gpy setup` upgrades an unedited
  block and loader from an earlier release (#1120).
- A Fish shell where GPY failed to load no longer exports
  `GPY_AGENT_ENABLED=0`, so nested shells and new tmux panes still load GPY
  (#1121).
- The Zsh integration keeps a `TRAPURG` function or `trap ... URG` defined
  before it loads and runs it after its own handler (#1122).
- The theme-export cache directory every shell sources is created owner-only
  (`0700`) (#1123).
- `install-dev.fish` warns about `gpy`/`gpy-agent` copies that shadow the
  install and prints the `rm` command instead of deleting them (#1124).
- `gpy doctor` exits 0 when its only findings are warnings (agent not running
  yet or too busy to answer, outdated scripts, unknown config keys). An agent
  that holds its socket but never answers now fails (#1175).
- Config-changing commands no longer print "Agent not reloaded" when no agent
  is running. `gpy config open` says when it created the file and which opener
  it used, and fails with a hint when no editor is available (#1177).
- The segment after git draws its separator in the git segment's state
  colour (dirty, ahead/behind, conflicts) instead of the clean colour
  (#1142).
- Live updates in linked worktrees and submodules see edits to `git add -f`
  files and honour `info/exclude` rules (#1143).
- A `ui.palette` that cannot be loaded falls back to the builtin `default`
  palette instead of an empty one, and palette errors name the file (#1162).
- An explicit `[git.icons]` value is kept under `nerd_font` even when it
  equals the Unicode default (#1163).
- Dynamic completions pick up themes, palettes and segments created earlier
  in the same shell session (#1158).
- Fish, Bash and Zsh show the same default segments when the theme export
  cannot load, and Fish draws them instead of an empty prompt. Zsh no longer
  replaces an empty `ui.enabled_segments` with `directory git` (#1152).
- Fish shows why GPY failed to load (for example Fish older than 3.6, or a
  broken core file) instead of a generic message; `prompt-debug benchmark`
  prints durations without braces; `prompt-debug validate` checks every core
  file (#1153).
- `gpy-agent start` errors no longer present internal steps as a failed
  command (#1128).

### Added

- `gpy setup --check` checks the shell files and install path without changing anything; the installers run it before replacing binaries. (#1154)
- `gpy theme validate` and `gpy doctor` warn about theme keys and sections that have no effect, about enabled segments with no `format`, and about control characters in a theme's git icons. `gpy palette use` warns about each segment the new palette would leave empty.
- `gpy doctor` lists the effective agent tuning variables. (#1161)
- `gpy doctor` warns when Bash or Fish has no IPC client (`socat` or
  `nc -U`) (#1175).
- `gpy theme save --yes` skips the overwrite confirmation (#1177).
- `gpy-agent restart` (#1173).
- Bash and Zsh have `gpy-prompt-reload`, which re-reads `config.toml` into the
  running shell (#1180).
- `gpy uninstall` removes GPY's shell integration, rc blocks, cache, runtime
  files and (for the installers' `~/.local/bin`) its binaries; it keeps
  `~/.config/gpy` unless you pass `--purge-config`, and tells Homebrew users to
  run `brew uninstall gpy` (#1126, #1118).
- `gpy plugin install <dir>` and `gpy plugin remove <id>` (removal disables the
  plugin's segments and keeps a backup under `~/.config/gpy/plugins.bak/`)
  (#1178).
- `gpy-agent config reload --socket <path>`, matching `start`, `stop` and
  `status` (#1131).

### Changed

- **Breaking:** performance budgets moved from `tests/performance-baselines.json`
  to `benchmarks/perf-budgets.json`; set `PERF_BUDGETS_FILE` (was
  `BASELINE_FILE`) to use another file. **Breaking:** the real-repository
  benchmark moved from `gpy-agent/benchmarks/` to `benchmarks/real-repos/`
  (`just bench-repos`) and keeps its timings in `$BENCH_DIR/baseline.json`
  instead of the repository.
- The PR gate now fails when a Rust micro-benchmark exceeds its budget in
  `benchmarks/perf-budgets.json` (the canary and strict-deadline steps stay
  advisory); `scripts/bench.sh --ci` fails when two bench targets register the
  same benchmark ID. The canary benchmarks are named `canary_ipc_roundtrip`
  and `canary_git_status_cold`.
- `gpy setup` retires only theme copies byte-identical to a builtin as shipped
  up to 0.8.0 (the 0.8.0 builtins are the same as 0.7.1's), moving each to
  `<name>.toml.bak`. Builtins changed after that are not added, because GPY
  writes overlays rather than copies (#1160).

- A cached git request no longer re-renders every instant-prompt variant; it
  refreshes the timestamp of the requested files (#1141).
- Repository, CI and release invariant tests moved from `tests/bash/` to
  `tests/repo/` and run as `quality-check.sh --shell-only repo`. They need
  mikefarah `yq` ≥ 4.52.4.
- SECURITY.md keeps the reporting policy and the user-facing trust statement;
  the design and hardening record moved to `docs/dev/security-model.md` (#1187).
- GPY no longer writes `core.untrackedCache = true` into repositories'
  `.git/config`. The agent only adds the untracked cache to the index, and
  `gpy-agent oneshot` leaves the repository untouched. Remove an earlier
  GPY-written value with `git config --unset core.untrackedCache` (#1119).
- File-edit refreshes run one pathspec `git status` instead of a full
  status plus stash, branch and repository-state queries (#1140).
- `gpy-agent start` reads the running agent's version and protocol from its
  status reply and replaces an agent on a different protocol, even a newer
  one. The `agent.version` marker file is no longer written (#1134).
- **Breaking:** `gpy theme save` exits 1 when the overwrite is declined or
  cannot be confirmed (it exited 0 after `Aborted.`) (#1177).
- **Breaking:** `language.detection_mode` defaults to `markers`. Set
  `language.detection_mode = "content"` to keep prevalence ranking (#1145).
- `language.cache_ttl_hours` no longer changes how often the agent re-checks
  git's untracked cache; the docs say whose PATH the version probes use
  (#1146).
- Language icons: built-in icons are used when neither the theme nor
  `[language.icons]` sets one, and the default theme colours the same 14
  languages as `text` (#1163).
- A repository rooted at your home directory or `/` is no longer watched
  recursively, the polling fallback no longer re-reads working-tree files,
  and `git.skip_paths` also stops the agent watching those repositories;
  language detection there re-runs every 30 s (#1144).
- **Breaking:** `gpy status` and `gpy-agent status` print `key: value` lines.
  `status` exits 3 (not running) or 4 (not answering); `start` and `restart`
  exit 6 when `agent.enabled = false`; `start` and `stop` print one outcome
  line on stdout and take `--quiet`. Lifecycle commands list their exit
  codes in `--help`; `gpy-agent oneshot` failures print one `Error:` line
  (#1171, #1172).
- `gpy restart` runs `gpy-agent restart`. The status reply carries the
  agent's `pid` (#1173).
- `oneshot status` is now `oneshot exit-status` and `theme export --format`
  is `--shell`; the old spellings still work with a stderr warning.
  `--benchmark-mode` is hidden from help (#1174).
- **Breaking:** `GPY_SHOW_LANGUAGES`, `GPY_MINIMAL_SEGMENTS` and
  `GPY_TEST_SEGMENTS` (Fish only) are deprecated and print a warning; use
  `gpy enable`/`gpy disable` instead (#1152).
- **Breaking:** `prompt-reload` and `prompt-debug` (Fish) are renamed
  `gpy-prompt-reload` and `gpy-prompt-debug`; the old names are deprecated
  and print a notice. `gpy-prompt-reload` always asks `gpy-agent` for a fresh
  theme export (#1153).
- **Breaking:** `install.sh` and `install-oneline.sh` reject unknown
  arguments with exit 2; use `GPY_SHELL`, `GPY_VERSION` (one-line installer)
  and `GPY_NERD_FONT`. For an unsupported shell they install the binaries
  only, and both binaries are verified before either is replaced (#1125).
- **Breaking (library):** `Error::json` is removed and `Error::Json` wraps a
  `serde_json::Error`; `GitIcons` fields are `Option<Icon>` (#1128, #1163).
- **Breaking (library):** `ipc::protocol::{serialize_response,
  deserialize_response, CONFIG_RELOAD_JSON}`, `ipc::decode_wire_reply` and
  `agent::lifecycle::AgentStatusInfo` are removed; `Response` no longer
  implements `Serialize`/`Deserialize`, and `Response::AgentStatus` holds an
  `ipc::AgentStatus`. Use `ipc::wire` (#1129).
- **Breaking (library):** `ipc::handlers::RequestHandler`,
  `ipc::handlers::MiscHandler` and `HandlerError::UnexpectedMessage` are
  removed; `HandlerRegistry::new` takes the concrete handlers (#1130).

### Removed

- **Breaking:** `scripts/uninstall.sh` and the `uninstall.sh` release asset;
  use `gpy uninstall`. Unlike the script, `gpy uninstall` does not accept a
  piped Enter as confirmation; use `--yes` in scripts. Fish prompt backups
  named `.gpy-backup.<stamp>` or `.backup-<stamp>` (from releases before
  `gpy setup`) are no longer restored automatically; rename the one you want
  to `fish_prompt.fish` (#1126).
- **Breaking:** `gpy lang versions on|off` is deprecated and prints a warning;
  use `gpy config set language.show_versions true|false` instead (#1176).
- **Breaking:** `gpy config show <section>` with an unknown section is now a
  usage error (exit 2, listing the valid sections) instead of exit 1 (#1176).
- `gpy theme import` takes `<FILE>`; `gpy --help` gains a getting-started
  paragraph (#1176).
- **Breaking:** `gpy debug paths --format json` emits `config_candidates` as a
  JSON array (was one `|`-joined string); scripts that split the string on `|`
  should read the array (`--format kv` is unchanged) (#1179).
- `gpy segments` shows each segment's plugin and whether it is on by default;
  `gpy config list` lists `language.icons.<lang>`; `gpy plugin new` names the
  ownership/permission rule (#1179).
- **Breaking (library):** `agent::lifecycle::start` is no longer public; use
  the `agent::lifecycle` re-exports (`start_background_agent`) (#1136).
- **Breaking (library):** `paths::{SOCKET_OVERRIDE, set_socket_override,
  get_socket_path, resolve_socket_path, socket_override,
  socket_is_overridden}` are replaced by `paths::SocketPath`; `Agent::new` and
  the `agent::lifecycle` functions take a `&SocketPath` (#1131).
- **Breaking (library):** `agent::lifecycle::{ping_agent_blocking,
  send_shutdown_command, send_config_reload_command, query_agent_status,
  socket_is_stale, probe_status, wait_for_agent_shutdown}` are replaced by the
  synchronous `agent::lifecycle::AgentClient`, which owns one runtime per
  operation; `inspect_socket` takes a `&AgentClient` (#1132).

## [0.8.0] - 2026-10-29

### Added

- `gpy theme diff|reset|migrate <name>` for user copies of builtin themes
  (#1089). `diff` compares your copy with the current builtin, `reset`
  moves it to `<name>.toml.bak` so the builtin takes over, and `migrate`
  rewrites keys removed in 0.7 (drops `format`/`user_format` on
  username/hostname, moves `show_always`/`trim_at` to `config.toml`
  `[plugin.<segment>]`, renames hostname `icon` to `ssh_icon`) after
  backing up the theme and `config.toml`.
- `gpy setup` retires a user theme copy that is byte-identical to any
  released version of the builtin of the same name, moving it to
  `<name>.toml.bak` so the builtin takes over and receives future fixes
  (#1088). Edited copies are never touched. Opt out with
  `ui.retire_unmodified_themes = false`.
- `gpy doctor` lists every user theme that shadows a builtin, validates
  it, and warns (without failing) with recovery commands when an inactive
  one does not load (#1086).
- ADR-0012 (Accepted): theme overlays that extend a builtin so customised
  themes keep receiving upstream changes (#1091).

### Changed

- **Breaking:** `gpy theme new`, `gpy theme save` and `gpy config wizard`
  write theme overlays instead of full copies (ADR-0012, #1095), so a
  customised theme keeps receiving changes to the theme it builds on. A
  script that expected a full copy gets a file with `extends = "<base>"`
  and only the changed keys.
  - `theme new <name>` writes `extends = "default"` (resolved like
    `gpy theme use default`, so a user `default.toml` is picked up);
    `--from <base>` names another base. `theme save [name]` writes
    `extends = "<active theme>"`; an overwritten file is kept as `.bak`.
    With the active theme already a file in the themes directory,
    `theme save` (no name, or its own name) writes nothing and says so.
  - `--full` on both writes the effective theme as a full, independent
    file: the base's file verbatim when it is a full theme, the merged
    result when it is an overlay.
  - The wizard writes only the theme keys whose value you changed: a
    self-named overlay for a builtin or plugin theme, in-place edits
    (comments kept) in an existing overlay, where a key equal to its base
    is removed and an `unset` entry for exactly that key is dropped, and
    in-place edits in a full copy, with a `gpy theme rebase` hint.
  - Every write is loaded first; a file that would not load (an unknown
    base, an `extends` cycle) is not written. The output names the base
    and any plugin the new theme now depends on.
  - A theme file that already had a top-level `extends` or `unset` key
    (ignored before) now means an overlay.
- A theme load error for a user file that shadows a builtin now says it
  overrides the builtin and points to `gpy theme diff|migrate|reset`
  (#1085).

### Fixed

- `gpy setup` no longer deletes the files it installs from when an install
  location is a symlink to, or lies inside or around, the source tree
  (#1103). It resolves symlinks first and refuses before changing anything,
  naming both paths, for the shell tree, Fish's completions directory, the
  bundled plugins and the retained `share/gpy` copy. The same check guards
  the refresh of shells set up earlier. A symlinked install directory that
  points elsewhere is updated in place and stays a symlink; a symlinked
  `bundled-plugins` is refused rather than replaced.
- A failed `gpy setup` rerun no longer leaves a half-removed install behind
  (#1104). The replacement tree (scripts, generated completions, Fish glue
  and the version stamp) is built beside the live one and swapped in only
  when complete; an unreadable source file, missing Fish completion glue or
  failed completion generation keeps the previous install and its stamp, and
  errors name the path and operation. Retired scripts are still removed on a
  good run and unrelated files in the install directory stay. The bundled
  plugins and the retained `share/gpy` trees are replaced the same way, so a
  failed update leaves the previous complete tree for a later bare setup. A
  failure to delete the old files after the swap is only a warning.

- A script plugin that declares `env = ["PATH"]` no longer gets its
  relative, dot and empty PATH entries back: the declared value goes
  through the same cleaning as the base PATH, so a checkout can no longer
  plant a tool the script runs (#1100). The raw PATH still keys the cache.

- Script segments are no longer exported when a canonical ancestor of the
  plugin root, up to `/`, lets another user replace the root after export
  (#1102): owned by someone other than you or root, or group- or
  world-writable without the sticky bit. Sticky directories you or root own
  (`/tmp`, a private macOS `$TMPDIR`) and group-writable ancestors in your own
  user-private group stay accepted, and a symlinked plugin
  root is judged by its physical location. Fix with `chmod go-w` on the
  named directory or move the plugin.
- `gpy plugin new` no longer creates a group-writable scaffold under
  `umask 0002` that its own validation and discovery reject (#1101). The
  new plugin directories and files are created `0755`/`0644` narrowed by
  the umask, never widened; existing directories are left untouched. A
  umask that strips the owner's write or search bit still fails.
- Theme parse errors for plugin segment tables (for example a stale
  `format` on `[segments.username]`) named the first `[segments.*]` table;
  they now name `segments.<segment>.<key>` and its line and column
  (#1084).
- `gpy doctor` no longer blames typos when `username`/`hostname` are
  enabled but the bundled plugins were never installed after an upgrade;
  it says to run `gpy setup` (#1087).

## [0.7.1] - 2026-10-27

v0.7.0 was tagged but never published: its release workflow did not install
`cargo-machete`, which the gate requires under CI. v0.7.1 is the same code.

### Added

- Script plugin segments (`entry_type = "script"`) now render in Bash, Zsh
  and Fish (#997). One Bash runner (`bash/core/g_runner.bash`, copied
  byte-identically to Zsh and Fish) runs them: inside the shell in Bash, in
  a Bash child in Zsh and Fish (the first Bash 4 or later on `PATH`, else
  `/bin/bash`; without any Bash, script segments are disabled). Each script
  starts as `sh -c PROLOGUE SCRIPT` from a clean environment, with declared
  values read on descriptor 3 (never argv; a folder-scoped segment's `$PWD`
  is never in argv either). Output is capped at 4096 bytes, C0/DEL stripped
  locale-independently, hidden on a C1 control and escaped once for the
  shell before it is cached in shell variables (no cache files). Scripts run
  at most once per command (repaints reuse the text), after `require_env`,
  the trigger scan (30 ms bound, names matched literally) and the cache;
  `require_command` shares the script's process group and deadline. Each
  segment has its `timeout_ms` from one shared start (at most 500 ms, at
  most 40 segments per prompt), with TERM/CONT/KILL of its process group and
  of leftovers after a normal exit. Failed scripts are cached as hidden;
  timeouts and Ctrl-C are not. Two consecutive scan timeouts, or two
  consecutive run timeouts or over-cap outputs, disable a segment for the
  shell. With Bash 3.2 (stock macOS) Ctrl-C during a slow script waits for
  its timeout. See SECURITY.md "Script Segment Trust Model".
- Theme export writes a script-segment block (`__gpy_script_sh`,
  `__gpy_script_segments` and 15 `__gpy_script_<tok>_*` variables per
  segment) for Bash, Zsh and Fish, the contract the shell runners consume.
  Export re-resolves `command` and `require_command` each time and skips a
  segment whose script, or any directory up to the plugin root, is not owned
  by you or root or is group- or world-writable; the shells run the exported
  canonical path without resolving it again.

### Changed (BREAKING)

- The `username` and `hostname` segments are now bundled G (script) plugins
  (`plugins/username`, `plugins/hostname`, #1003, part of #994). The built-in
  segments, resolvers, `__gpy_request_hostname`/`__gpy_request_username`, the
  per-shell `hostname`/`username` segment files and
  `gpy-agent oneshot hostname|username` are removed. The plugins are found in
  `$GPY_BUNDLED_PLUGIN_DIR`, default `$XDG_CONFIG_HOME/gpy/bundled-plugins`,
  which `gpy setup` (and so every installer) fills from `<source>/plugins`;
  release archives, `gpy-shell-files.tar.gz` and the Homebrew formula ship
  that tree, and `scripts/uninstall.sh` removes it. **Upgrading:** hostname
  `show_always` and `trim_at` and username `show_always` move from the theme
  to `config.toml` `[plugin.hostname]` / `[plugin.username]`; the theme keys
  `format` and `user_format` for these segments are gone (pills are drawn by
  the plugin framework, so the Starship theme's hostname and username are
  flat pills); a variant icon is set with the new `<variant>_icon` key (for
  example `ssh_icon`). Run `gpy setup` after upgrading.
- On Bash 5 the grace KILL after a script segment's timeout is now
  asynchronous, as it already was on Bash 3.2: the leftover KILL can run up
  to 50 ms after the prompt is drawn instead of delaying it.
- A script segment that is the last segment now draws its closing cap on the
  terminal default background (as the old username/hostname pills did), not
  on the `ui.prompt_close` background; built-in segments are unchanged. A
  theme reload unsets the previous script segments' style variables
  (`__gpy_segment_<tok>_*`, `__color_<tok>_*`, `__icon_<tok>*`) before the
  export is sourced, so a dropped style field no longer lingers.
- `gpy plugin new` now scaffolds a script plugin (`plugin.toml`,
  `segments/<segment>.toml`, `bin/<segment>.sh`) instead of a Fish file.
  `gpy plugin validate` lints each script with `shellcheck -s sh` or
  `dash -n` (a failure fails validation) and warns about undeclared `$VAR`
  uses; `gpy plugin list` shows script segments; `gpy doctor` runs each
  enabled script segment once with the runner's clean environment, working
  directory and `timeout_ms` kill and reports the time. Example plugins
  (Kubernetes context, username, hostname) are in
  `docs/dev/examples/plugins/`.
- `GPY_AGENT_ENABLED` and `GPY_AGENT_SUPERVISOR_ENABLED` now follow one rule
  in Bash, Zsh and Fish: a flag is off only when set to `0` or `false`.
  `false` now disables the agent in Fish (it stayed on before), and values
  other than `0`/`1` (for example `2`) now leave the flag on in Bash and Zsh.
  An unset `GPY_AGENT_SUPERVISOR_ENABLED` now enables restarts in Bash.
  The undocumented Bash/Zsh supervisor overrides for the check rate limit
  and maximum attempts are removed; use
  `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS` and
  `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS`. The Fish-only
  `GPY_SUPERVISOR_RESTART_RATE_LIMIT_SECONDS` and
  `GPY_SUPERVISOR_LONG_BACKOFF_SECONDS` are now documented.
- Script plugin segments (`entry_type = "script"`): a public, documented
  contract in `docs/dev/plugins.md` with a `segments/<id>.toml` manifest,
  typed settings, enforced `min_gpy_version`, published JSON schemas, and
  user overrides in `config.toml` `[plugin.<segment>]` reachable by
  `gpy config get/set/list` as `plugin.<segment>.<key>`. Theme
  `[segments.<plugin>]` now accepts only style keys; free-form keys such as
  `context_color` are rejected in favour of `<variant>_bg_color` and
  `<variant>_text_color`, exported as
  `__gpy_segment_<token>_variant_<variant>_bg_color`/`_text_color` so
  variant `open`/`close` cannot overwrite the cap colours.
- The agent IPC no longer accepts the `hostname` and `username` ops or
  produces their `Hostname`/`Username` replies (#1077); both segments are
  bundled G plugins since #1003. Shells shipped since then never send them,
  and an older shell that does gets `{"error":...}` and falls back.

### Changed

- Numeric tuning variables (`GPY_RECONCILE_INTERVAL_SECS`, the hot-reload poll
  interval) now ignore surrounding whitespace like the watcher ones, and the
  language and font lookups find the home directory the way the rest of gpy
  does: through the passwd database when `HOME` is unset, never from a
  relative `HOME`.
- Library API: removed `MultiRepoWatcher::find_git_root` (use `git::find_git_dir_only`),
  `register_client` and `update_client` (merged as `attach_client`),
  `RepositoryState`'s `FromStr`, `ThemeManager::list_available_themes` and
  `default_theme_template`, `PaletteManager::default_palette_template`,
  `validate_config_key`, `validate_icon`, `get_language_color_from_theme`,
  and the `ThemeValidationResult`/`PaletteValidationResult` types
  (`commands::{theme,palette}::validate_*` return `ValidationReport`).
- Conflicting `--socket` and `GPY_AGENT_SOCKET_PATH` overrides now return an
  error instead of being silently accepted.
- Config validation errors name the exact field and the real rule.
  `gpy config set` reports a non-integer value as `Invalid whole number: <value>`
  instead of naming a Rust type (`u64 value`). A `git.skip_paths` entry such as
  `~root/x`, which was accepted but never matched, is now rejected, and
  `git.skip_paths[i]` / `ui.enabled_segments[i]` errors carry the full dotted
  path. A malformed `ui.theme` or `ui.palette` in `config.toml` now reads
  `invalid theme name '<name>': must not contain path separators, '..', or control characters`.
- A theme now renders the same on every load path. Without its own colours,
  a git state (`clean_*`, `dirty_*`, `ahead_behind_*`, `conflicts_*`,
  `untracked_only_*`, `in_progress_*`) takes the segment's `bg_color` and
  `text_color`, and a language takes `[segments.language]` `bg_color` and
  `text_color`. Before, a theme with no `[segments.git]` or
  `[segments.language]` table at all got built-in per-state and per-language
  colours, and one without `[segments.directory]` got a blue directory
  background (now black, as with an empty table). The shipped themes set
  these tables explicitly and look the same as before.
- `gpy-agent oneshot` falls back to the `default` theme when the configured
  theme fails to load, as the agent does. Before, it used a bare built-in
  theme with no segment formats and rendered the git, directory and language
  segments empty.
- `config/config.example.toml` is the one config template, shipped in the
  release archive and installed by `install-dev.fish`. It lists every
  setting, commented out at its built-in default, so a copy changes nothing
  and pins no key (before, `config/config.toml` and the archive's example each
  covered a different subset, with different git icons, and the dev install
  pinned the keys it listed). `[language.icons]` examples are
  commented too, so a fresh dev install shows language names until you enable
  them. The `text` theme no longer sets a Nerd Font duration icon, and
  `ui.show_icons` is described as also switching git icons and powerline
  caps.

### Fixed

- `gpy doctor` adds a warning with a `chmod -R go-w` hint when a plugin, a
  bundled one included, is dropped because a script or directory is group-
  or world-writable (for example a checkout made under umask 002). The shell
  test harnesses set explicit modes, so they pass under umask 002 (#1081).
- Zsh logs the same `GPY_DEBUG`/`GPY_VERBOSE` warning as Fish when
  `g_runner.bash` is missing, instead of disabling script segments silently
  (#1082).
- Script segments with different `timeout_ms` values in one prompt: each
  script now gets TERM at its own deadline and KILL 50 ms later, instead of
  waiting on the longest segment (Bash 5 runner, also used by Zsh and Fish;
  #1080).
- Theme validation rejects a plugin segment whose exported theme variables
  collide with a built-in theme export (for example `git_clean` with
  `bg_color` writing `__color_git_clean_bg`, or `status_fail` with `icon`
  writing `__icon_status_fail`), naming both; before, the plugin silently
  overwrote the built-in value (#1067).
- Serialization and UTF-8 decoding failures, debug-command socket I/O
  failures and an over-long socket path now report as JSON, I/O and
  configuration errors, and request-validation failures (paths, PIDs, message
  fields, message size) as invalid-operation errors. None of them say
  "IPC communication failed" any more, so their error prefix changes.
- `gpy theme import` maps a `[directory]` `read_only` symbol to
  `segments.directory.read_only_icon` instead of leaving the default lock.
- The `gpy config wizard` preview draws every language the prompt would (up to
  three) instead of only the first; the `docs/user/cli-reference.md` wizard
  sample shows the current layout.
- A `GPY_CONFIG_PATH`, `XDG_CONFIG_HOME` or `HOME` that is not valid UTF-8 is
  no longer rewritten with replacement characters, so the config file under it
  is found, loaded and saved.
- A `GPY_CONFIG_PATH`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_RUNTIME_DIR` or
  `HOME` that is not valid UTF-8 is no longer rewritten with replacement
  characters, so the config file, themes, palettes, plugins, caches and the
  runtime directory under it are found, loaded and saved.
- `gpy status` and the agent's own status query now read the agent's whole
  reply line; a status report longer than 4 KiB, or one split across reads,
  no longer fails to parse.
- `gpy restart` and `gpy doctor` no longer depend on the wording of
  `gpy-agent` output: restart learns whether an agent was running by pinging
  it, and doctor pings the agent itself. A failing `gpy start`, `stop` or
  `restart` now reports `command 'gpy-agent <subcommand>'` with its exit
  status.
- Bash and Zsh now fall back to a 100 ms duration threshold, as Fish and the
  exported theme do, instead of 2000 ms before a theme export runs.
- Fish hostname and username segments no longer print a `test` error on every
  prompt when the theme export has not set `show_always`.
- Fish and Zsh refuse an implausible `id -un` result (leading `-` or `.`,
  spaces, symbols) when resolving a blank `$HOME`, as Bash does.
- Fish completion offers theme, palette and segment names only in the
  argument's own position, as Bash and Zsh do.
- A client-supplied `virtual_env` is now validated like other paths: control
  characters, paths over 4096 bytes, and `..` components are rejected.
- `gpy theme new`, `gpy theme save`, `gpy palette import` and `gpy plugin new`
  create files exclusively, so a file created between the existence check and
  the write is reported as already existing instead of being overwritten.
  `gpy setup --shell fish` now fails when `gpy-dynamic.fish` is missing from
  the script tree instead of installing broken completions, `gpy setup`
  warns when it cannot ask about icons on `/dev/tty`, and `gpy doctor`
  reports config read and agent errors, inspects the segment file or script
  of every plugin entry type, and no longer flags comments or identifiers
  such as `node_count` as slow patterns.

- A theme whose plugin segment sections would set the same shell variable
  is now rejected, naming both fields. Segment names and variants both allow
  `_`, so segment `a` with an `open` cap and segment `a_open` with an `icon`
  both wrote `__gpy_segment_a_open_icon`, segment `a` with variant `x` and
  segment `a_variant_x` both wrote `__gpy_segment_a_variant_x_bg_color`, and
  segment `a` with variant `b_c` and segment `a_b` with variant `c` both wrote
  `__color_a_b_c_bg`; the later one silently won. The error reads
  `"segments.a.open.icon" and "segments.a_open.icon" both export shell
  variable "__gpy_segment_a_open_icon"`, and export skips the later section
  of a theme that was not validated. Rejected colour variant names, theme
  style keys and `gpy config set plugin.<segment>.<key>` values are now
  echoed escaped, so control characters in them no longer reach the terminal.
- Parallel `gpy config set` calls on different keys no longer lose updates.
  Each save re-read the file, edited it and renamed it into place with
  nothing serializing the three steps, so two started together could each
  write a file without the other's change and both exit 0. Saves now hold an
  exclusive lock on `config.toml.lock` beside the file (`flock` on Unix,
  `LockFileEx` on Windows), waiting up to 10 seconds.
- `gpy config wizard` saves a theme by writing a temp file and renaming it
  into place, as `config.toml` already was. Before, it truncated the theme
  file first, so a save that failed partway (disk full, crash) left a broken
  theme and the prompt fell back to the default. A symlinked theme file stays
  a symlink.
- `scripts/uninstall.sh` no longer treats end of input as confirmation. Run
  with stdin closed or redirected from `/dev/null`, it removed the config
  directory, with your themes and palettes, without asking; now it removes
  nothing and exits non-zero. Pass the new `--yes` to uninstall without a
  prompt.
- The Fish supervisor no longer kills an agent that missed one health check.
  A single ping that went unanswered within the prompt's 150 ms budget made it
  stop the agent, kill whatever held the socket and start a new one, dropping
  every cache. An agent that answers nothing is now restarted after two
  checks in a row, each allowed a second; one that is gone is still restarted
  at the next check.
- The protocol-mismatch hint, printed by the agent and by the Fish
  integration, now says to update gpy and re-run `gpy setup`. It used to
  point at `./install-dev.fish`, which only exists in a source checkout.
- Bash and Zsh escape prompt text (hostnames, usernames, icons, theme
  delimiters) in time that grows linearly with its length. The escape looped
  per character and Bash 3.2 also cost the length of the text per character,
  so a 4096-character value full of `$` took about half a second in
  `/bin/bash` on macOS. With default shell options the output is the same
  byte for byte; the Zsh escape also no longer garbles text when `ksh_arrays`
  or `glob_subst` is set.
- With `ui.show_icons = false`, the directory's read-only marker
  (`$read_only`) is `ro` instead of the 🔒 emoji.

### Added

- Plugin segments from v1 `.fish` files load in Fish only, and GPY now says
  so: `gpy plugin new` prints a one-line note, `validate` and `list` print it
  for `entry_type = "file"` plugins only, and `gpy enable <segment>` for a
  segment from such a plugin warns when a Bash or Zsh
  integration is installed that those prompts skip it (`gpy disable
  <segment>`, or use Fish). The developer docs and the INSTALL.md shell
  feature matrix carry the same statement. Script plugins
  (`entry_type = "script"`) are not affected. No change to prompt rendering.
- `scripts/gpy-dev.sh` (`just dev`) runs an unreleased build in an isolated
  fish shell: its own config, fish scripts, caches and agent socket, so an
  installed release is untouched and `exit` returns to it. Build the
  checkout, a `--ref`, a `--pr`, or use prebuilt binaries with `--bin`.
- `gpy config list [FILTER]` lists every config key with its access mode and
  description, or only the keys starting with `FILTER`. The command was
  documented but missing from the CLI, so it exited with `unrecognized
  subcommand`. A test now fails when `docs/user/cli-reference.md` names a
  `gpy` command the CLI does not have, and another when
  `docs/user/configuration-reference.md` and the config key registry disagree.
- Theme key `[segments.directory] read_only_icon` sets the directory
  format's `$read_only` marker (default 🔒).

### Changed

- `gpy plugin list` no longer prints a placeholder `root:` line for the
  built-in `gpy-core` plugin, which has no directory.
- `./install-dev.fish` now exits when a gpy outside `$HOME` (for example
  Homebrew's) is on `PATH`, since it would shadow that install and replace
  the Fish files `gpy setup` manages. Pass `--allow-shadow` to install anyway.
- `./install-dev.fish` no longer removes `conf.d/gpy_init.fish` or warns about
  `~/.config/gpy/core`, and the Fish integration no longer looks for
  `gpy-agent` in `~/.config/gpy/bin`; no installer writes those paths.
- CLI reports share one layout: underlined headings, details indented three
  spaces (`theme list`, `palette list`, `plugin list`, `config list`,
  `doctor`, `init`), and `theme list` and `palette list` print each entry's
  source. Error messages start lowercase and name invalid theme and palette
  names the same way. `gpy doctor` no longer says "this is fine", and the
  rc-file block that `gpy setup` writes is headed `GPY shell integration`
  (uninstall matches the marker lines, not the heading).
- The installers and `scripts/uninstall.sh` share one message style: plain
  `ok:`, `warn:` and `error:` prefixes, no glyphs or colour. `install.sh` now
  stages and tests a new binary before replacing the old one, as
  `install-oneline.sh` does, and its failure message names the step that
  failed instead of always blaming `~/.local/bin` permissions.
  `install-oneline.sh` also requires `fish/core/flags.fish` in the shell
  archive. `./install-dev.fish` stops the agent through `gpy-agent` and no
  longer deletes sockets from fixed paths.
- `gpy theme validate` and `gpy palette validate` choose their remediation
  hints from the kind of failure, so rewording an error no longer drops its
  hint. A palette file with a bad TOML value now reports
  `TOML parsing failed: ...` for named palettes too.
- `gpy config wizard`: the `?` help lists the browsing and filter keys plus
  only the highlighted segment's option keys, and the footers, detail-panel
  hints, help and `docs/user/cli-reference.md` key map now come from one key
  table, so they always name the keys the wizard handles. The reference now
  documents `/`, `?`, `[`/`]`, `v`, `:`, `m`, `b`, `a` and `t`.
- Fish: the debug helper is one function, `prompt-debug` (`prompt_debug` is
  gone), the segment-detect trace gated on `GPY_DEBUG_SEGMENTS` is removed
  (use `GPY_DEBUG=1`), and the agent supervisor lives in `core/supervisor.fish`.
- `theme export` no longer emits `__gpy_ui_prompt_icon`,
  `__gpy_ui_root_prompt_icon` or their `_icon_color` variants; no shell read
  them. `__icon_prompt`, `__icon_root_prompt`, `__prompt_color` and
  `__root_prompt_color` are unchanged.

## [0.6.0] - 2026-10-22

### Fixed

- `gpy-agent oneshot character --exit-code -1` is accepted and renders as a
  failed command; before, a negative value was rejected as an unknown flag
  unless written as `--exit-code=-1`.
- When the agent cannot parse a prompt request (for example an operation it
  does not know), it answers in the format the shell asked for, so the prompt
  shows an empty segment instead of printing a JSON error.
- With `ui.show_icons = false`, Nerd Font status icons (the default theme's
  ok/fail glyphs) are replaced by `ok`/`err`, and Nerd Font hostname and
  username icons are dropped, so they no longer show as boxes in plain fonts.
- The `username` segment now shows in SSH sessions too (`SSH_CONNECTION`,
  `SSH_CLIENT` or `SSH_TTY` set), as Starship's does, besides root, sudo and
  `show_always`.
- `gpy theme import` gives a `[username]` module without a `format`
  Starship's default `[$user]($style) in `; before, the trailing `in` was
  missing.

### Added

- `[segments.username]` gains `user_format`, `user_bg_color` (default
  `yellow`) and `user_text_color` (default `black`) for sessions not running as
  root, like Starship's `style_user`; `gpy theme import` maps `style_user` onto
  `user_format`.
- The `status` segment is drawn by the agent from a new optional
  `[segments.status] format`, like the other pills. The shells ask for it with
  a new `exit_status` IPC op (`gpy-agent oneshot status --exit-code N` shows
  the result). The bare `status` op is still the agent health check. A theme
  without the format keeps the shell-drawn pill.

### Changed

- Every pill now has one leading space inside it, in Fish, Bash and Zsh. The
  default theme gives `hostname`, `username` and `status` a `format` like the
  clock's, so they open with a space and no opening cap when first in the
  prompt. A theme without a `format` for one of them still gets the shell's
  local pill, which now carries the same leading space (before, it had none).
  With the agent down, disabled or answering with an error (an older agent
  that lacks `exit_status`), `hostname`, `username` and `status` fall back to
  that local pill instead of disappearing, so the SSH hostname and the
  root/sudo username still show.
- The `hostname` and `username` IPC requests accept `is_first`, and their
  `format` can use `$sep_open`, `$sep_gap`, `$sep_close`, `$style` and `$bg`
  like the clock's. Their separators are now chained like the clock's rather
  than terminal: a custom format using `$sep_close` now also draws the closing
  cap when the pill is not last, and `$sep_open`/`$sep_gap`, which used to
  resolve to nothing, now resolve. The Starship theme's formats use none of
  them and render as before. On the agent path `$symbol` is the segment's
  `icon` verbatim, so give an icon its own trailing space; the shell's local
  pill always puts a space between icon and text, so an icon without one
  (e.g. `"🌐"`) looks different on the two paths. The default theme leaves a
  local session without a doubled space.

## [0.5.1] - 2026-10-19

### Fixed

- A bare `gpy setup` works after installing with the curl installer or the
  release archive. Setup now keeps a copy of the shell scripts in
  `~/.local/share/gpy` when the installer passes their temporary location;
  before, it failed with "could not find GPY's fish files next to this
  binary". `scripts/uninstall.sh` removes the copy.

## [0.5.0] - 2026-10-19

### Changed

- Language markers under gitignored directories (e.g.
  `node_modules/x/package.json`) no longer trigger language re-detection.
- `gpy doctor` reports unknown config keys and the file they are in.
- A socket directory set through `GPY_AGENT_SOCKET_PATH` must be private: a
  socket placed directly in a shared directory such as `/tmp` is refused.
- Theme colors are stored in one canonical spelling (`bright-magenta` becomes
  `brmagenta`).
- Template colors follow the active palette under every spelling: `purple`,
  `gray`/`grey`, `brblack` and `bright-purple` take the palette's
  `magenta`/`bright_black`/`bright_magenta` entry. A key spelled exactly as
  written still wins, and a palette defining several keys for one color loads
  with a warning from `gpy palette validate` and `gpy doctor`.
- Theme `[segments.<name>]` sections and plugin segment names must be valid
  segment names, and two names that would share shell variables (`a-b` and
  `a_b`) are rejected with an error naming both.
- `ui.enabled_segments` entries are trimmed and lowercased when the config is
  loaded or saved.
- `ui.enabled_segments` keeps only the first occurrence of a segment, in any
  spelling, so a repeated entry renders once.
- `git.skip_paths` always applies to whole repositories: a repository is
  skipped when its root is at or under an entry, for prompt requests and
  background refreshes alike. An entry inside a repository no longer hides git
  only for prompts in that subdirectory.
- `git.timeout_seconds` is the budget for a whole git status: every git
  command it runs shares it, so a blocking file under `.git` costs one timeout
  instead of one per command.
- Bash and Zsh: throttled background-refresh checks and cache-hit renders no
  longer fork subshells; Zsh forks nothing, Bash only for `realpath` and
  `stat`.
- The toolchain pin is Rust 1.99.1 (the minimum supported version stays 1.99).
- The agent's file-watcher threads no longer wake on a timer while idle: they
  block until a filesystem event arrives or a debounce deadline falls due,
  removing about 150 wakeups per second from an idle agent.
- `gpy-agent theme export --format bash`/`zsh` no longer emits
  `__gpy_plugin_segment_file_*` variables; plugin segment files are Fish-only.
- Bash resolves the working directory once per `cd` instead of forking
  `realpath` on every prompt. A directory re-pointed by a symlink change
  without a `cd` keeps its old resolution until the next `cd`, as in Fish.
- Bash and Zsh build agent requests without forking a subshell for each
  JSON-escaped value.
- `{"op":"status"}` now replies through the JSON formatter, as
  `{"AgentStatus":{...}}` in every format; the keys are unchanged and now
  appear in alphabetical order.
- **Breaking:** the agent accepts only `{"op":...}` IPC messages. The serde
  externally-tagged form (`{"RepositoryStatus":{...}}`, `"Ping"`) is rejected,
  and `schemas/message.json` no longer lists it. The shell integrations
  already send only the `op` form.
- **Breaking (library):** `gpy_agent::ipc::protocol::serialize_message` is
  removed, and `Message`, `SafePath` and `ClientPid` no longer implement
  `Serialize`/`Deserialize`.
- The library's `GuardSettings` no longer has a `request_timeout` field; it
  was never read. The IPC request timeout is still `agent.timeout_seconds`.
- `just install` (`install-dev.fish`) installs Fish through `gpy setup`:
  `gpy_init.fish` is sourced once and built-in themes are no longer copied.
  Older dev installs may have `default.toml`, `starship.toml` and `text.toml`
  in `~/.config/gpy/themes` shadowing the built-ins; delete them.
- Bash: theme variables (`__gpy_*`, `__color_*`, `__icon_*`, `__prompt_*`,
  `__enabled_segments`) are plain shell variables, no longer exported to every
  child process. `GPY_*` settings are still exported.
- `gpy start`, `stop`, `restart`, `status` and `doctor` run the `gpy-agent`
  installed beside `gpy`, falling back to `PATH` only when there is none, so an
  older `gpy-agent` earlier on `PATH` is no longer used. `gpy doctor` shows
  which agent binary it checked.
- A `lang` request never waits on a language version probe beyond
  `agent.timeout_seconds`. A cold version is probed in the background, one
  probe per project at a time, and the version reaches idle Fish and Zsh
  prompts (and Bash at its next prompt) through the repaint doorbell
  (ADR-0009).
- Editing a language marker (`package.json`, `Cargo.toml`, ...) re-detects
  languages and re-probes versions on a background thread, so the agent's
  file-event handling no longer stalls for up to 10 s on a slow tool.
- Bash and Zsh build the flags tail, the forwarded virtualenv and the git and
  language requests without forking a subshell.
- When the prompt has nothing to show for a segment yet (a cold git cache, a
  directory not yet rendered in this shell), Fish, Bash and Zsh wait up to
  `GPY_IPC_COLD_TIMEOUT_MS` (default 500 ms, never below
  `GPY_IPC_TIMEOUT_MS`) for the agent instead of 150 ms. A heavily loaded
  machine then still draws those segments. Warm and stale renders keep the
  150 ms budget.

### Removed

- The hidden, deprecated `gpy theme use --apply-layout` alias; use `--force`.
  `gpy theme import --apply-layout` is unchanged.
- **Breaking:** `gpy-agent oneshot --format` and the IPC `format` field accept only `json`, `ansi`, `bash-prompt` and `zsh-prompt`. The unused `fish`, `fish-source` and `zsh` formats and the never-implemented `bash-source` and `zsh-source` are gone; no shipped shell sent them.
- **Breaking:** the unused IPC operations `theme` and `latency_stats` are removed; no shipped shell or CLI sent them.
- `scripts/update.fish`, which never detected a version change; run
  `just install` from the checkout.
- `uninstall.fish` and the `fisher-gpy.tar.gz` release asset are gone. Use
  `sh uninstall.sh`, which removes the Fish integration too (rc block, prompt
  symlink, prompt restore). GPY was never installable through Fisher: the
  plugin tree shipped no agent binary.
- Fish: the `gpy_lang_status` debug function, which printed settings nothing
  reads and called a function that no longer exists.

### Fixed

- The agent keeps accepting shell connections while it prunes dead clients or
  registers a shell's repository with the watcher, and it now stops its
  watchers even when installing its signal handlers fails.
- `gpy-agent status`, `gpy-agent stop` and `gpy debug paths` no longer create
  the runtime directory (`$XDG_RUNTIME_DIR/gpy` or its fallback); only
  `gpy-agent start` does.
- `SECURITY.md` now lists 0.4.x, the current release series, as supported.
- Fish: `prompt_debug vars` reports the duration threshold the duration
  segment uses (`__duration_threshold_ms`).

- A slow git scan can no longer overwrite a newer cached status.

- Idle prompts no longer repaint spuriously after the instant-prompt write
  cache overflows.

- `config/config.example.toml` documents `git.max_ahead_behind` and
  `git.watch_worktree`.

- Bash and Zsh keep a newline in a segment `format` when the agent answers
  live, instead of cutting the segment at it. Agent replies now carry an
  embedded newline as the RS byte (`\x1e`) so each reply stays one line;
  an older shell shows that byte instead of the line break until it reloads.
- Colors the shells draw themselves (clock, hostname, status, delimiters)
  follow the active palette's value for an ANSI name such as `red`, as
  agent-rendered segments already did. An ANSI index (`1`) still uses the
  terminal's own color.
- The uninstallers remove `fish_prompt.fish` only when it is GPY's own prompt,
  not whenever the file mentions gpy.
- `gpy setup --shell bash` adds the login-shell loader even when the login
  file mentions `.bashrc` only in a comment.
- `gpy doctor` fails when the `gpy-agent` it finds exits with an error, and
  shows the exit status and the error output.
- Language and git segments appear in projects whose encoded cache key is
  longer than 200 characters, instead of staying hidden.
- Bash and Zsh background-refresh throttling works for long or non-ASCII
  project paths, with no "file name too long" errors.
- On Bash 4.2+, the per-prompt agent health check no longer launches `date`.
- A palette file that fails to load no longer blanks prompt segments on
  reload; the agent keeps the last good palette until the file is fixed.
- Outside Git, a running agent notices project markers added or removed above
  the current directory within the language refresh interval.
- `git.skip_paths` entries created or retargeted (symlinks) while the agent
  runs take effect within seconds, without a restart.
- Plugin segments whose names repeat separators or end in `_` (`my--seg`,
  `seg_`) load in Fish.
- Theme colors accept exactly the spellings format styles accept
  (`bright-magenta`, `brpurple`) and reject malformed values such as
  `##112233`, which used to render an empty segment.
- A config spelling `"Directory"` or `" git "` in `ui.enabled_segments` renders
  those segments.
- Adding or removing a user theme that overrides the active plugin or builtin
  theme takes effect in the running agent, matching a fresh render.
- The agent's periodic reconcile no longer scans or writes prompt caches for
  repositories where git is disabled or under `git.skip_paths`.
- Changing `agent.supervisor` settings reaches already-open shells at their
  next prompt.
- `gpy-agent config reload` prints the agent's reason and exits 1 when the
  agent rejects the new config (it keeps the previous one) or does not answer.
- `gpy-agent start` prints the daemon's own startup error, such as an
  uncreatable cache directory and why, instead of a generic "exited before it
  was ready".
- `install-dev.fish` no longer deletes a custom `fish_prompt.fish` that merely
  mentions GPY; it backs it up and replaces only GPY's own prompt.
- Disabling git or adding a `git.skip_paths` entry, then reloading, removes
  that repository's cached git prompts and repaints open shells.
- Fish background refreshes for paths that differ only in punctuation no
  longer share one throttle.
- Fish draws a newline inside an agent-rendered segment format as a line break
  on the oneshot and cached paths, as Bash and Zsh do.
- Fish-drawn segments (clock, hostname, status, delimiters) show ANSI index
  colors and the `orange`/`brown` palette roles; Bash and Zsh shell-drawn
  segments resolve those roles too.
- An error creating the runtime directory names the directory and the cause.
- A theme file edit reloads once, within about a second, and rings shells
  exactly once.
- After an agent restart, Fish, Bash and Zsh drop their memoized character and
  directory renders when they re-register, so a config the restarted agent
  loaded (a directory truncation symbol, say) shows at once.
- At capacity, the agent forgets the least recently used repository's
  `prev_bg` render contexts instead of an arbitrary one.
- `scripts/bench.sh --ci` fails when `cargo bench` fails, and checks every
  budget before reporting an over-budget one.
- An idle Zsh shell no longer misses the agent's re-register ring when it
  arrives while the trap for the reload ring is still running. The shell used
  to go without live repaints until the agent re-nudged it a minute later. Zsh
  also acts on a pending ring at its next prompt now, as Bash does. A starting
  agent now rings each shell once for both `.reload` and `.reregister`, so
  Zsh shells still running older scripts re-register at once after an
  upgrade too.
- Upgrading through the installer for one shell refreshes the scripts of every
  other shell set up earlier, instead of leaving them on the old version.
  `gpy doctor` warns about a shell whose scripts an older `gpy` installed.
- Zsh startup no longer reads the whole of `$TMPDIR` to sweep stale render
  memo directories. Those directories now live in a private per-user parent,
  `$TMPDIR/gpy_relay_<uid>`, which is all the sweep reads. A `$TMPDIR` holding
  many entries from other programs used to add a second or more to every Zsh
  start, and over ten seconds on a loaded machine.
- Finding a directory's language project root no longer lists every entry of
  each ancestor directory. Marker files are looked up by name first, and
  other spellings only within a directory's first 1024 entries, so a prompt
  under a directory with many files (a crowded `$TMPDIR` or downloads
  folder) no longer times out the language segment.
- A language request whose version probe finished in time no longer fails
  when the version's cache entry is already gone again (expired, or read as
  stale after the system clock stepped back); the language shows without a
  version.

### Security

- Rendering the language segment no longer runs a project's `.venv`/`venv`
  Python interpreter to read its version. Only a virtualenv the shell
  activated is probed; a project venv's version comes from `pyvenv.cfg`, or is
  omitted.
- `gpy-agent start` refuses a symlinked or foreign-owned socket directory,
  for both the default runtime directory and `GPY_AGENT_SOCKET_PATH`/`--socket`.
  A group/world-writable directory is tightened to `0700` if it is GPY's
  default runtime directory, and refused unchanged if you chose it.
- Theme format templates can no longer emit terminal escape sequences:
  `gpy theme validate` rejects control characters other than newline, and
  rendering strips them from literal text.
- FIFOs and other special files in a project no longer hang language
  detection or version reading; they are refused when opened, not read.
- Instant-prompt cache files and `theme-export.{fish,bash,zsh}` are now
  created owner-only (`0600`), in a `0700` `instant-prompts` directory.
- Bash no longer `eval`s an unvalidated username when `$HOME` is empty.

### Upgrading from 0.4.0

- Run the installer as before. It restarts the agent on the new version and
  refreshes the scripts of every shell set up earlier, not only the one it
  detects. Shells already open keep working against the new agent and
  re-register with it at once; new shells load the new scripts.
- `gpy doctor` warns about any shell whose scripts an older `gpy` installed;
  `gpy setup --shell <shell>` refreshes them.
- A `GPY_AGENT_SOCKET_PATH` directly in a shared directory such as `/tmp` is
  now refused; point it into a private directory.

## [0.4.0] - 2026-10-16

First public release. Versions 0.1.0–0.3.1 were released before the
repository was public; their notes are not carried over.

### Added

- **Agent.** `gpy-agent`, a Rust daemon that computes git status and language
  information off the prompt path, caches it, and serves it to shells over a
  Unix domain socket. Shells fall back to a one-shot render when no agent is
  reachable, and to an on-disk instant-prompt cache for the first render.
- **Shells.** Fish 3.6+, Zsh 5.8+ and Bash 3.2+ (5.0+ recommended) on Linux
  and macOS, and on Windows under WSL. Native Windows is CLI-only. See
  [Supported Platforms and Shells](docs/INSTALL.md#supported-platforms-and-shells).
- **Live updates.** A filesystem watcher (FSEvents/inotify, with a polling
  fallback and a periodic reconcile) notifies registered shells with a
  SIGURG doorbell. Fish and Zsh repaint an idle prompt in place; Bash shows
  the change at the next prompt. Theme and config edits hot-reload.
- **Segments.** `directory`, `git`, `language`, `duration`, `clock` and
  `status`, plus opt-in `hostname` (SSH-only by default) and `username`.
  - Git: branch, ahead/behind, staged/unstaged/untracked/conflict counts,
    detached HEAD, in-progress operation with rebase progress
    (`↻ REBASING 3/5`), and stash count (`git.stash_enabled`).
  - Language: detection from GitHub Linguist's tables (`gengo-language`) over a
    bounded directory walk, with tool versions; Python reports the active or
    project-local virtualenv's interpreter.
- **Themes and palettes.** Starship-style `format` templates rendered by the
  agent. Builtin themes `default`, `starship` and `text`; builtin palettes
  `default`, `starship`, Nord, Gruvbox dark (medium) and the four Catppuccin
  flavours. Per-state and per-language style overrides.
- **Starship migration.** `gpy theme import <starship.toml>` converts a
  Starship config into a GPY theme and palette, warning about anything it
  cannot map. `gpy palette import` reads base16/base24 scheme files.
- **CLI.** `gpy` with `start`/`stop`/`restart`/`status`, `doctor`, `config`
  (including an interactive TUI wizard), `theme`, `palette`, `segments`,
  `plugin validate`, `debug paths`, `setup` (with `--redetect-icons`), and shell completions for all three
  shells.
- **Plugins.** Segment plugins loaded at runtime from a manifest; see
  [docs/dev/plugins.md](docs/dev/plugins.md).
- **Installation.** One-line installer (a release asset that installs exactly
  its release), release-archive installer, a Homebrew tap, a Fisher plugin,
  `gpy setup` to wire Fish, Zsh or Bash into its rc file, and uninstall
  scripts for Fish and POSIX shells.
- **Transient prompt** for Fish 4.2+ and Zsh.

### Security

- The socket is created with `0600` permissions; registration validates PIDs with `kill(pid, 0)`, so the agent
  only signals the caller's own processes.
- IPC messages are validated (path length, NUL bytes, control characters) and
  capped at 64 KiB. Repaint signals to a shell are throttled (150 ms default,
  `GPY_SIGURG_THROTTLE_MS`).
- Bash and Zsh receive segment text escaped for their prompt syntax
  (`bash-prompt` and `zsh-prompt` formats), so a directory or branch name such
  as `$(cmd)` is displayed, never executed.
- Release downloads are verified: every release publishes SHA-256 sidecars, a
  `SHA256SUMS` manifest, a CycloneDX SBOM and GitHub build-provenance
  attestations. The installers refuse a binary whose checksum is missing or
  wrong, and remove only `com.apple.quarantine`, after verification.
- GitHub Actions workflows run with read-only default permissions and
  SHA-pinned actions. See [SECURITY.md](SECURITY.md).

### Known limitations

- Binaries are not code-signed or notarized ([SECURITY.md](SECURITY.md#code-signing-not-done-deliberately)).
- Bash cannot repaint an idle prompt, and Bash 3.2 has no duration segment
  ([Bash Limitations](docs/user/bash-limitations.md)).

### Upgrading from 0.3.1

- `gpy setup --redetect-icons` re-runs Nerd Font detection and rewrites only `ui.show_icons`, in place. A first-time `gpy setup` still runs detection without overwriting an existing value.
- **Breaking:** `gpy-agent` keeps only `start`, `stop`, `status`, `oneshot`, `theme export` and `config reload`. Removed, with their replacements: `gpy-agent init` → `gpy setup` (`init --force` → `gpy setup --redetect-icons`); `gpy-agent theme validate`/`theme import` → `gpy theme validate`/`gpy theme import`; `gpy-agent palette …` → `gpy palette …`; `gpy-agent doctor` → `gpy doctor`; `gpy-agent config get`/`config list` → `gpy config get`/`gpy config show`.
- `gpy` output uses colored ✓/✗/! only for pass/fail/warn results; single-action confirmations are plain text. When stdout is not a terminal, `NO_COLOR` is set, `TERM=dumb`, or `ui.show_icons = false`, these print as `ok:`/`FAIL:`/`warn:`. `gpy segments` marks enabled segments with `[x]`.
- **Breaking:** the repaint throttle environment variable `GPY_SIGUSR1_THROTTLE_MS` is now `GPY_SIGURG_THROTTLE_MS`. The old name is no longer read.
- **Breaking:** the one-line installer is a release asset, not a file on `main`: use `curl -fsSL https://github.com/jpease/gpy/releases/latest/download/install-oneline.sh | sh`, or `releases/download/vX.Y.Z/install-oneline.sh` for a specific release. The published copy has its release tag built in and installs exactly that release.
- `install-oneline.sh` installs the Fish, Zsh and Bash scripts from one archive, `gpy-shell-files.tar.gz`, after checking its published SHA-256, instead of downloading each script from a branch or tag unverified. `GPY_VERSION` can therefore only name 0.4.0 or later.
- Releases also publish `install-oneline.sh`, `uninstall.sh` and `uninstall.fish` (checksummed and attested like every other asset); the installer's uninstall hint points at them.

[Unreleased]: https://github.com/jpease/gpy/compare/v0.17.0...HEAD
[0.17.0]: https://github.com/jpease/gpy/releases/tag/v0.17.0
[0.16.1]: https://github.com/jpease/gpy/releases/tag/v0.16.1
[0.16.0]: https://github.com/jpease/gpy/releases/tag/v0.16.0
[0.15.0]: https://github.com/jpease/gpy/releases/tag/v0.15.0
[0.14.0]: https://github.com/jpease/gpy/releases/tag/v0.14.0
[0.13.0]: https://github.com/jpease/gpy/releases/tag/v0.13.0
[0.12.2]: https://github.com/jpease/gpy/releases/tag/v0.12.2
[0.12.1]: https://github.com/jpease/gpy/releases/tag/v0.12.1
[0.12.0]: https://github.com/jpease/gpy/releases/tag/v0.12.0
[0.11.0]: https://github.com/jpease/gpy/releases/tag/v0.11.0
[0.10.5]: https://github.com/jpease/gpy/releases/tag/v0.10.5
[0.10.4]: https://github.com/jpease/gpy/releases/tag/v0.10.4
[0.10.3]: https://github.com/jpease/gpy/releases/tag/v0.10.3
[0.10.2]: https://github.com/jpease/gpy/releases/tag/v0.10.2
[0.10.1]: https://github.com/jpease/gpy/releases/tag/v0.10.1
[0.10.0]: https://github.com/jpease/gpy/releases/tag/v0.10.0
[0.9.0]: https://github.com/jpease/gpy/releases/tag/v0.9.0
[0.8.0]: https://github.com/jpease/gpy/releases/tag/v0.8.0
[0.7.1]: https://github.com/jpease/gpy/releases/tag/v0.7.1
[0.6.0]: https://github.com/jpease/gpy/releases/tag/v0.6.0
[0.5.1]: https://github.com/jpease/gpy/releases/tag/v0.5.1
[0.5.0]: https://github.com/jpease/gpy/releases/tag/v0.5.0
[0.4.0]: https://github.com/jpease/gpy/releases/tag/v0.4.0
