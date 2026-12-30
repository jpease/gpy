# ADR-0012: Theme Overlays

## Status

Accepted (2026-10-27) and implemented in 0.8.0. The maintainer chose overlays as the writers' default from the start, with no opt-in release.

Superseded in part by [ADR-0014](adr-0014-gpy-prompt-renders-every-prompt.md): `gpy-agent theme export` was removed in 0.12.0, and `gpy prompt` reads the theme itself. `gpy config wizard` was removed in 0.15.0, leaving `theme new` and `theme save` as the writers of overlays.

## Context

A theme name resolved to one file, with precedence user > plugin > builtin and nothing merged. A user file named like a builtin replaced it outright, so every customisation was a fork: wizard saves, `gpy theme new`, `theme save`, `theme import` and hand edits all produced full copies.

After an upgrade from 0.6.0 to 0.7.1, `gpy theme use starship` failed on a copy made months earlier: it still set keys on `username` and `hostname` that had become errors. The rest of the copy had also stopped receiving fixes to the builtin. Better error messages, retiring unmodified copies and `gpy theme diff|reset|migrate` treat the symptoms. Customising a theme should record only what the user changed.

[Helix](https://docs.helix-editor.com/themes.html#inheritance) themes (`inherits`) and TypeScript's [`extends`](https://www.typescriptlang.org/tsconfig/extends.html) work this way (read 2026-10-27). Helix has no way to remove an inherited key.

## Decision

A user theme may name a base with `extends` and contain only the keys it changes. The loader merges it over the base before typed deserialization. Existing full copies keep working unchanged and are converted only on request.

### 1. Format and location

An overlay is an ordinary theme file, in `<config>/themes/<name>.toml` or a plugin's `themes/` directory, with a top-level `extends` key:

```toml
# ~/.config/gpy/themes/starship.toml
extends = "starship"
unset = ["segments.character.format"]   # the shell draws the character locally

[segments.clock]
time_format = "24"
```

- A file with a top-level `extends` string is an overlay; without it, a full theme that requires `[segments]` and `[ui]`. A non-string `extends` is an error. No file name or directory carries meaning.
- `unset` (optional) is an array of dotted key paths, each component matching `^[A-Za-z0-9_-]+$`, to remove from the base. It is needed because TOML has no null, an empty string is a valid value, and many theme fields mean something when absent (with no `format`, `clock`, `status` and `character` are rendered locally). In a full theme it does nothing, and `gpy theme validate` reports it.

### 2. Merge semantics

The base is resolved to its merged table first; then `unset` paths are removed from it, the overlay is merged over it, and the result is validated.

- **Tables merge deeply at every depth**, so `[segments.clock] time_format = "24"` keeps the other clock keys. When either side is not a table, the overlay's value replaces the base's.
- **Arrays replace.** They are ordered lists, and appending would duplicate entries and need a second syntax for removal.
- **One spelling for `[segments.language]`.** Per-language keys may be flat (`rust_symbol`) or nested under `symbols`, `styles` and `overrides`. Every file, and every `unset` path into the table, is rewritten to the nested form before merging.
- **`unset`** removes a leaf or a whole table; unsetting a table and setting it again replaces it. A path the base lacks is ignored at load and warned about by `gpy theme validate`, so that an upstream removal does not break an upgrade.
- **Chains.** `extends` may name another overlay, up to 4 hops. A cycle is an error that names the chain.
- **Validation runs on the merged result only.** Each file is first parsed alone for TOML syntax. An error from the merged result names the user or plugin file and line that set or unset the failing key, or the chain when no file can be found. It is called a GPY bug only when every file involved is a builtin.

### 3. Precedence and resolution

- **A user file's `extends` resolves like `gpy theme use`** (user > plugin > builtin), by exact file stem, with one exception: a file never resolves to itself. `starship.toml` with `extends = "starship"` takes the next source below (plugin, then builtin), so `ui.theme` stays `starship` and the user keeps receiving the builtin. If nothing lies below, that is an error.
- A file's own name is its on-disk stem, matched exactly, or else ignoring case. An overlay whose requested name matches no single entry is an error.
- **A plugin overlay must name a builtin** and resolves to the embedded one, whatever user or plugin files share the name, so it renders the same for everyone.
- Builtins stay full themes. A full copy with a builtin's name keeps shadowing it. Among plugins providing one name, the lexically greatest plugin id wins.
- `gpy theme validate <path>` resolves `extends` as for a user theme, except in a plugin's `themes/` directory, where the plugin rule applies.

### 4. Migration of existing full copies

Nothing is converted automatically: a converted file inherits keys the copy lacked, which can change what the user sees. `gpy setup` moves a copy that is byte-identical to a released builtin to `.bak`.

`gpy theme rebase <name> [--onto <base>]` rewrites a modified full theme as an overlay:

- `--onto` defaults to the next lower source of the same name and is otherwise required.
- It writes nothing without `--write`, which backs the copy up first.
- It compares typed, serialized values and treats a field set to its default as unset. Equal keys are dropped; others are kept in the file's own spelling with their comments.
- A key the base has and the copy lacks is inherited and reported, because the copy cannot show whether upstream added it or the user deleted it. `--unset-missing` unsets each such path at its topmost level.
- The result must load and match the copy apart from the reported paths, or nothing is written. A copy that does not load is refused with a hint to run `gpy theme migrate` first.

On an overlay, `gpy theme diff` shows only the keys whose effective value it changes. `reset` reports what the name resolves to afterwards, and refuses if the active theme would not load without the file, wherever that file sits in its chain. `migrate` rewrites or drops `unset` paths along with keys.

### 5. Hot reload, writers, schema and security

- **Hot reload** watches every file in the chain. Editing any of them reloads the theme. A change in the chain itself (an overlay appears, or a base moves to another source) re-arms the watches. A plugin installed under a self-named overlay's name takes effect at the next reload, `gpy theme use` or agent restart.
- **Palettes** are unaffected; `ui.recommended.palette` is inherited like any key.
- **`gpy theme import`** keeps writing full themes, translated from the user's `starship.toml`.
- **`theme new <name> [--from <base>]`** writes an overlay of `<base>`, `default` if omitted.
- **`theme save <name>`** writes an overlay of the active theme. With no name, or the active theme's name, it writes nothing if the active theme is already a user file, since a self-named overlay would drop its customisations; otherwise it writes a self-named overlay.
- **`--full`** on both writes the effective theme as a full file.
- Every write is loaded first; a file that would not load is not written.
- **Versioning.** For loading, `extends` and `unset` are a MINOR change under `SCHEMA_EVOLUTION.md`, except that a file already using either key changes meaning. Older versions cannot read an overlay, and a downgrade is not supported for theme files. The changed output of `theme new` and `theme save` is a **Breaking:** CLI change.
- **Security.** `extends` is a name, never a path: no `/`, `\`, `..` or control characters. It resolves only through theme discovery. The hop limit and cycle check bound the work a hostile file causes per reload. No new filesystem location or external process is introduced.

## Alternatives Considered

- **Only retire pristine copies and add `diff`/`reset`/`migrate`.** Needed anyway, but every `theme new` or `theme save` would still create a fork.
- **Full copies with a base version stamp.** Detects staleness but leaves the user to merge by hand.
- **Patch files or JSON-Patch operations.** A line patch breaks on any upstream reformatting; an operation list is a second language over TOML.
- **Three-way merge on upgrade.** Needs every released builtin in the binary and a conflict interface, and the result is still a fork.
- **`[theme_overrides]` in `config.toml`.** Colours chosen for one theme would apply to all of them.
- **Shallow merge, or no `unset`.** A one-key overlay would drop its siblings, or could not restore an absent field.

## Consequences

### Positive

- A customised theme receives later builtin fixes to the keys it does not set.
- Upgrade breaks are limited to keys the user wrote, and errors point at the file and line.
- Customising a theme needs no rename.
- Plugin authors can ship variants of a builtin.

### Negative

- A load reads a chain of files, and reload, watching and error attribution follow it, in code every prompt uses. A self-named overlay needs plugin discovery when a plugin's `themes/` directory holds the name.
- One file no longer shows the effective theme; `theme save <name> --full` writes it out.
- A builtin change the user did not want now applies. `--full` gives a frozen copy.
- A theme based on a plugin theme stops loading if the plugin is removed or disabled; the prompt falls back to `default`.

## References

- `gpy-agent/src/theme/overlay/`, `gpy-agent/src/theme/manager.rs`, `gpy-agent/src/commands/theme_rebase.rs`
- [ADR-0005](adr-0005-theme-hot-reload.md): theme hot reload; [ADR-0011](adr-0011-plugin-shell-coverage.md) item 4: plugin settings in `config.toml`
- [`gpy-agent/SCHEMA_EVOLUTION.md`](../../../gpy-agent/SCHEMA_EVOLUTION.md)
