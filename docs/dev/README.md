# GPY Developer Documentation

## Architecture & Design

- [Architecture Overview](architecture.md) - High-level system design.
- [Background Behavior](background-behavior.md) - Agent socket, timers and idle cost.
- [Live Updates](live-updates.md) - How a file change reaches an idle prompt, and what happens when no event arrives.
- [Design Decisions](design-decisions.md) - Core principles and rationale.
- [Architectural Decision Records (ADR)](adr/README.md) - Historical record of key technical choices.

## Development Guides

- [Adding a New Segment](add-new-segment.md) - Step-by-step checklist for adding a segment.
- [Plugin Framework](plugins.md) - Manifest, discovery, and runtime segment loading contract.
- [Build a Segment Plugin](build-segment-plugin.md) - Step-by-step guide for community segment plugins.
- [Create a Theme](create-theme.md) - Step-by-step guide for community theme authors.
- [Starship Importer](starship-import.md) - CLI flags, module-by-module mapping, and style translation rules.
- [Completions](completions.md) - Generated and dynamic shell completion.

Plugin segments are POSIX `sh` scripts and run in every shell; see [Plugin Framework](plugins.md#script-segments).

## Testing

- [Testing Tiers](testing.md) - Every test tier (Rust, CLI, Fish content and PTY sessions, Bash/Zsh live daemon, installers, release smoke, container fresh install, Windows, coverage), what each proves, and the command that runs it.

## Releasing

- [Releasing GPY](releasing.md) - Cutting a release, the version-bearing files, and which distribution channels are operational.

## Security & Audits

- [Security Model](security-model.md) - Design record behind SECURITY.md: trust boundaries and hardening.
- [Security Audit Notes](security-audit.md) - Dependency analysis and vulnerability tracking.

## Performance

- [Benchmarking Methodology](performance/benchmarking.md) - Repeatable benchmark workflow.
- [Plugin Budgets](performance/plugin-budgets.md) - Plugin discovery performance budgets and checks.
- [GPY vs Starship benchmark](../../benchmarks/compare-starship/README.md) - Pinned-fixture, pinned-version comparison harness (`just bench-compare`) with live machine-load checks.
