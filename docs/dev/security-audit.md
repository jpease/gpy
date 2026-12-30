# GPY Dependency Audit

The register of GPY's dependency advisories and duplicate crate versions.
`gpy-agent/deny.toml` holds the machine-readable lists that cargo-deny enforces.
`tests/repo/deny_skip_list.test.bash` checks that every crate in `deny.toml`'s
`[bans] skip` list is still duplicated in `Cargo.lock`.

**Audited:** 2026-10-13 against `gpy-agent/Cargo.lock` (320 crate dependencies)
**Dependency tables last updated:** 2026-12-30 against a lockfile of 211 packages, without a full re-audit
**Next review:** 2027-03-01
**Tools:** `cargo audit` 0.22.2, `cargo deny` 0.20.2

## Current state

No advisory is waived: `[advisories] ignore` in `gpy-agent/deny.toml` is empty
and there is no `gpy-agent/.cargo/audit.toml`.

`gpy-agent/deny.toml` also sets `[advisories] unsound = "all"` and
`unmaintained = "all"`. cargo-deny 0.20 skips the `unsound` class by default; these
two lines make a future advisory in either class fail the check instead of passing
unreviewed.

## Review triggers

Re-run this audit on the earliest of:

- 2027-03-01, the scheduled date
- a new advisory reported by `cargo audit` against this lockfile
- a change that adds a dependency, since that can change which crates in the
  duplicate-version table below are still accurate

## Duplicate dependencies

Nine crates have two versions in `gpy-agent/Cargo.lock`. `cargo deny check bans`
only warns about duplicates, so `[bans] skip` in `gpy-agent/deny.toml` is empty.

| crate | versions | why |
|---|---|---|
| bitflags | 1.3.2, 2.13.2 | 1.3.2 only in tests (`portable-pty`) |
| cfg_aliases | 0.1.1, 0.2.2 | 0.1.1 only in tests (`nix` 0.28 under `portable-pty`) |
| nix | 0.28.0, 0.32.0 | 0.28.0 only in tests (`portable-pty`) |
| object | 0.39.1, 0.40.0 | 0.39.1 only in tests (`insta`); 0.40.0 only with the `heap-profile` feature (`dhat`) |
| syn | 2.0.119, 3.0.10 | 2.0.119 only in tests and benches (`portable-pty`, `criterion`) |
| thiserror | 1.0.69, 2.0.21 | 1.0.69 only in tests (`portable-pty`) |
| thiserror-impl | 1.0.69, 2.0.21 | follows `thiserror` |
| windows-link | 0.2.1, 0.101.0 | Windows builds only; dependencies pin different versions |
| windows-sys | 0.61.2, 0.101.0 | Windows builds only; dependencies pin different versions |

No advisory is caused by duplication.

Reproduce with:

```bash
(cd gpy-agent && cargo tree --duplicates --target all)
(cd gpy-agent && cargo tree -i <crate>[@version] -e normal,build,dev --target all)
```

## Out of scope

- Vulnerability reporting. See `SECURITY.md`.
- License and source policy. Enforced by `cargo deny check licenses sources`; the
  allowed set is in `gpy-agent/deny.toml`.

## Verification

```bash
(cd gpy-agent && cargo audit)
(cd gpy-agent && cargo deny check advisories licenses bans sources)
bash tests/repo/deny_skip_list.test.bash
```
