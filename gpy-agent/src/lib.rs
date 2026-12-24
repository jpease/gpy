//! GPY agent: Git status and language detection for the Bash, Fish, and Zsh
//! prompts, served by a background daemon over IPC.
//!
//! Not published to crates.io. Modules are public only for integration tests
//! and carry no semver guarantee; the versioned contracts are the IPC schemas
//! (`schemas/`) and the CLI.

// `deny`, not `forbid`: the few libc calls with no safe wrapper (`fork(2)`,
// `proc_pidinfo(2)`) each carry a reasoned `allow`.
#![deny(unsafe_code)]
#![warn(missing_docs)]
#![expect(clippy::print_stderr, reason = "error reporting to stderr")]

/// The main agent process logic and lifecycle management.
pub mod agent;
/// Cache policy abstractions and timing parameters.
pub mod cache;
/// CI state of the checked-out commit.
pub mod ci;
/// CLI command implementations.
pub mod commands;
/// Configuration loading and schema definition.
pub mod config;
/// Bounded-wait deadlines for polling loops.
mod deadline;
/// Two-level logging: opt-in `debug_log!` and always-visible `warn_log!`.
pub mod debug;
/// Markdown table reader for the doc-drift tests.
#[cfg(test)]
mod doc_tables;
/// Environment-variable parsing shared by the tuning knobs.
mod env_config;
/// Centralized error and result types.
pub mod error;
/// Nerd Font capability detection for icon defaults.
pub mod font;
/// Output formatter layer (JSON, Fish, ANSI, etc.).
pub mod formatter;
/// Small filesystem predicates shared across handlers.
pub mod fs_util;
/// Git repository status detection.
pub mod git;
/// Opt-in heap profiling of the daemon.
#[cfg(all(unix, feature = "heap-profile"))]
mod heap_profile;
/// Importers for third-party prompt configurations (Starship).
pub mod import;
/// Ends the children of `gpy prompt` when a signal ends it.
#[cfg(unix)]
pub mod interrupt;
/// Inter-process communication (IPC) server and protocol.
pub mod ipc;
/// Programming language detection and version parsing.
pub mod language;
/// Named color palette loading and conversion.
pub mod palette;
/// Pure path resolution for the runtime, cache, and config roots.
pub mod paths;
/// Extensibility framework.
pub mod plugin;
/// Shared subprocess wait-with-timeout primitive.
pub mod process;
/// Simple profiling utilities for performance analysis.
pub mod profiling;
/// `gpy prompt`: the whole Bash prompt from one process.
#[cfg(unix)]
pub mod prompt;
/// Security features like path validation and rate limiting.
pub mod security;
/// Shell identification and syntax templates.
pub mod shell;
/// Lock helpers that recover a poisoned lock (reachable only under unwinding tests and benches).
mod sync_ext;
/// Starship-compatible prompt template engine (parser + evaluator).
pub mod template;
/// Theme management with hot-reload support.
pub mod theme;
/// Reader for the shared `tests/fixtures/*.tsv` vector files (tests only).
#[cfg(test)]
mod vector_cells;
/// Filesystem watching for real-time updates.
pub mod watcher;
/// Windows Subsystem for Linux detection.
pub mod wsl;

pub use error::{Error, Result};
pub use shell::Shell;

/// Agent version, from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
