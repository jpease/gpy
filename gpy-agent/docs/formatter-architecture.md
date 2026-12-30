# Formatter Architecture

The formatter layer isolates every "render this response for shell X" concern from the rest of the
agent. Core logic (git status collection, language detection, IPC plumbing) never touches ANSI escape
codes or Fish-specific quoting; it builds an `ipc::Response` and hands it to a formatter.

## Module Layout

- `formatter/mod.rs` defines the shared `Format` enum, `Formatter` trait, factory helper (`create_formatter`), and `RenderContext`
- `formatter/json.rs` handles the JSON wire format used by tests, CLI tooling, and IPC default paths
- `formatter/prompt/mod.rs` renders the fully-coloured prompt segments through the Starship-compatible template engine (`src/template/`). It serves three formats that share one color encoding and differ only in how segment text is escaped (`PromptDialect`): `ansi` (Fish, text verbatim), `bash-prompt` (escaped for `PS1` with `promptvars`) and `zsh-prompt` (escaped for `PROMPT` with `prompt_subst`/`prompt_percent`), so data such as directory and branch names is never expanded as prompt code
- `formatter/style_encoder.rs` encodes the template engine's format-agnostic `Span`s into shell-specific escape sequences (one shared implementation for every shell). A span is either `Text` (escaped by the prompt dialects) or a `PromptToken` (the clock's `\D{…}`/`%D{…}`, emitted raw so the shell keeps it ticking)
- `formatter/separator.rs` is the single powerline-separator implementation shared by every segment resolver
- `formatter/chrome.rs` builds the `$style`, `$bg` and cap variables each resolver draws around its content
- `formatter/cluster.rs` finds character-cluster boundaries for truncating text
- `formatter/color_depth.rs` fits the encoder's 24-bit colour to what the terminal shows
- `src/prompt/` is `gpy prompt`, which draws the whole Bash, Zsh or Fish prompt; `prompt/dialect.rs` holds what differs between them
- `formatter/*_resolver.rs` (one per agent-rendered segment) map that segment's data to Starship-compatible template variable names. `hostname` and `username` are bundled script plugins, not resolvers.

All formatters receive the same `RenderContext`, which carries the active `Config`, `ThemeConfig`,
the previous segment's resolved foreground/background colors, the active color `Palette`, a
`SegmentPosition` (first/middle/last) used to pick delimiters and continue color chaining,
what was gathered about the directory, and the CI state for the git segment.

## Adding Another Format

1. Add a `Format` enum variant and return your implementation from `create_formatter`
2. Create `formatter/<your_format>.rs` implementing the `Formatter` trait
3. Use `RenderContext` instead of loading config/theme from disk inside the formatter
4. Extend `tests/formatter_integration_tests.rs` to cover the new format with parity expectations
5. Update CLI and IPC code if the new format should be externally selectable

## Testing Expectations

- Unit tests live next to each formatter for basic behaviour (escaping, empty responses, delimiter checks)
- `tests/formatter_integration_tests.rs` exercises each `Format` through the `Formatter` trait
- `tests/formatter_snapshot_tests.rs` uses `insta` to catch unintended output drift (`cargo insta review` / `cargo insta accept` to update)
- IPC client/protocol tests ensure the `Format` enum serialises/deserialises as expected
- Run `cargo nextest run --test formatter_integration_tests --test formatter_snapshot_tests` plus the IPC suites whenever a formatter changes

## Interaction Points

- CLI (`main.rs`) and IPC (`ipc/mod.rs`) share the `Format` enum; the CLI rejects an unknown format name, IPC falls back to `json`
- Agent oneshot handlers build `Response` values and immediately delegate to `create_formatter`
- IPC server obtains current config/theme from the managers, builds a `RenderContext`, and renders through the trait
- A new shell needs a formatter (plus its `Format` variant), a dialect in `src/prompt/dialect.rs` and shell-side integration; data collection and watchers are unaffected
