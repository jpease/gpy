# GPY Dependency Audit

The register of GPY's dependency advisories and duplicate crate versions.
`gpy-agent/deny.toml` holds the machine-readable lists that cargo-deny enforces.
`tests/repo/deny_skip_list.test.bash` checks that every crate in `deny.toml`'s
`[bans] skip` list is still duplicated in `Cargo.lock`.

**Audited:** 2026-10-13 against `gpy-agent/Cargo.lock` (320 crate dependencies)
**Dependency tables last updated:** 2026-12-06 against a lockfile of 209 packages, without a full re-audit
**Next review:** 2027-03-01
**Tools:** `cargo audit` 0.22.2, `cargo deny` 0.20.2

## Current state

No advisory is waived: `[advisories] ignore` in `gpy-agent/deny.toml` is empty
and there is no `gpy-agent/.cargo/audit.toml`. Three `serde_json` advisories
(RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659) were waived from
2026-12-07 to 2026-12-09 while their fix, 1.0.157, was inside the 3-day
publish cooldown (`.cargo/config.toml`); #195 bumped the crate and removed the
waivers.

(RUSTSEC-2024-0449, `unsafe-libyaml` reached through `gengo-language`'s build
script, was dropped with that crate in #171.)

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

`cargo tree --duplicates --target all` shows seven crates with more than one version
in `gpy-agent/Cargo.lock` (crates listed twice at one version, such as `serde`
and `indexmap`, differ only in features). All seven (bitflags, cfg_aliases, nix,
object, syn, thiserror, thiserror-impl) pass `cargo deny check bans` without a
skip, so `gpy-agent/deny.toml`'s `[bans] skip` list is empty. For six, the
second copy is used only in tests or benches (portable-pty, zerocopy via
criterion) and cargo-deny's bans graph does not count those edges. Neither
`object` version is in a default build: 0.39.1 comes through the
dev-dependency insta (pest, pest_stack_guard, psm, ar_archive_writer), and
0.40.0 through backtrace under dhat, the optional dependency of the
development-only `heap-profile` feature.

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
