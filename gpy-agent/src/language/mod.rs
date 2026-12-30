//! Programming language detection and version probing.

mod ancestors;
pub mod detection_cache;
pub mod detector;
/// Building [`crate::ipc::LanguageInfo`] display entries.
pub mod display;
mod filters;
mod linguist;
/// Language metadata (aliases, icons, default colors).
pub mod metadata;
mod probe_env;
mod probe_memo;
mod project_root;
mod rustup_guard;
pub mod venv;
pub mod version;

pub use detection_cache::DetectionCache;
pub use detector::{DetectedLanguage, Detector};
pub use project_root::{ProjectRoot, project_root};
