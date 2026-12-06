# GPY Dependency Audit

The register of GPY's dependency advisories and duplicate crate versions.
`gpy-agent/deny.toml` holds the machine-readable lists that cargo-deny enforces.
`tests/repo/deny_skip_list.test.bash` checks that every crate in `deny.toml`'s
`[bans] skip` list is still duplicated in `Cargo.lock`.

**Audited:** 2026-10-13 against `gpy-agent/Cargo.lock` (320 crate dependencies)
**Next review:** 2027-03-01
**Tools:** `cargo audit` 0.22.2, `cargo deny` 0.20.2

## Current state

One advisory is waived in `gpy-agent/deny.toml`'s `[advisories] ignore` list:

| Advisory | Crate | Class | Path | Exposure | Exit condition |
|---|---|---|---|---|---|
| RUSTSEC-2024-0449 | unsafe-libyaml 0.2.11 | unmaintained | gengo-language 0.15.1 (build-dependency) → serde_yaml 0.9.34 → unsafe-libyaml | Build time only: gengo-language's build script parses its bundled language YAML. Not linked into `gpy-agent` or `gpy`. | gengo-language releases without serde_yaml; 0.15.0 is the latest as of this audit. |

`cargo audit` reports the same advisory as an allowed warning (it does not
fail on the unmaintained class).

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

`cargo tree --duplicates --target all` shows six crates with more than one version
in `gpy-agent/Cargo.lock` (crates listed twice at one version, such as `serde`
and `indexmap`, differ only in features). `gpy-agent/deny.toml`'s `[bans] skip`
covers `bitflags`, the one `cargo deny check bans` needs a skip for. The other
five (cfg_aliases, nix, syn, thiserror, thiserror-impl) pass `cargo deny check
bans` without a skip, because the second copy is used only in tests or benches
(portable-pty, zerocopy via criterion) and cargo-deny's bans graph does not count
those edges.

| crate | versions | why |
|---|---|---|
| bitflags | 1.3.2, 2.13.2 | 1.3.2 used only for the Unix PTY tests (portable-pty 0.9.0); 2.13.2 under notify, nix and exacl |

Impact is a slightly larger binary. No advisory is caused by duplication.

Reproduce with:

```bash
(cd gpy-agent && cargo tree --duplicates)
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
