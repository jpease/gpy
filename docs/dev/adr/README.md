# Architecture Decision Records

This directory contains Architecture Decision Records (ADRs) for GPY.

## What is an ADR?

An Architecture Decision Record (ADR) captures an important architectural decision made along with its context and consequences.

## Format

Each ADR follows this structure:

```markdown
# ADR-NNNN: [Title]

## Status
[Proposed | Accepted | Deprecated | Superseded]

## Context
What is the issue that we're seeing that is motivating this decision or change?

## Decision
What is the change that we're proposing and/or doing?

## Consequences
What becomes easier or more difficult to do because of this change?
```

## Index

- [ADR-0001](adr-0001-hybrid-rust-fish-architecture.md) - Hybrid Rust Agent and Shell Integration Architecture (**superseded in part** by ADR-0014)
- [ADR-0002](adr-0002-unix-domain-sockets-for-ipc.md) - Unix Domain Sockets for IPC (**superseded in part** by ADR-0014)
- [ADR-0003](adr-0003-gix-for-git-operations.md) - Gix (Gitoxide) for Git Operations (**superseded** by the native git subprocess backend)
- [ADR-0004](adr-0004-sigusr1-live-updates.md) - Signal-Driven Live Prompt Updates (**superseded in part** by ADR-0006 and ADR-0007)
- [ADR-0005](adr-0005-theme-hot-reload.md) - Theme and Config Hot-Reload (**superseded in part** by ADR-0007)
- [ADR-0006](adr-0006-async-terminal-updates.md) - Async Terminal Updates and the Fish Repaint Pattern (**superseded in part** by ADR-0007 and ADR-0014)
- [ADR-0007](adr-0007-sigurg-doorbell-notifications.md) - SIGURG Doorbell and Flag Files for Shell Notifications (**superseded in part** by ADR-0014)
- [ADR-0008](adr-0008-fail-fast-on-panic.md) - Fail Fast on Panic (**superseded in part** by ADR-0014)
- [ADR-0009](adr-0009-deferred-language-version-probes.md) - Deferred Language Version Probes
- [ADR-0010](adr-0010-config-key-single-source.md) - Single Source of Truth for Config Keys
- [ADR-0011](adr-0011-plugin-shell-coverage.md) - Plugin Segments Across Shells (**superseded in part** by ADR-0014)
  - [ADR-0011 Addendum](adr-0011-addendum-script-segment-security.md) - Script Segment Security (**superseded in part** by ADR-0014)
- [ADR-0012](adr-0012-theme-overlays.md) - Theme Overlays (**superseded in part** by ADR-0014)
- [ADR-0013](adr-0013-ci-status-through-forge-clis.md) - CI Status Through the Forge CLIs
- [ADR-0014](adr-0014-gpy-prompt-renders-every-prompt.md) - Every Prompt Through `gpy prompt`

## Creating a New ADR

1. Create `adr-NNNN-short-title.md` from the [Format](#format) block above.
2. Fill in the sections
3. Update this index
4. Create a pull request
