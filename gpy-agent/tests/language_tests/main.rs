//! Language detection: normalization, theme colors, version parsing, and
//! Markers/Content/Hybrid directory scans.

#![allow(clippy::panic)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use gpy_agent::config::{
    Config,
    metadata::set_config_value,
    types::{DetectionMode, LanguageFilter},
};
use gpy_agent::language::display::{DisplayRequest, Versions, display_info};
use gpy_agent::language::{
    detector::{DetectedLanguage, Detector, normalize_language_name},
    version::*,
};
use std::fs;
use tempfile::tempdir;

fn create_test_repo(files: &[(&str, usize)]) -> tempfile::TempDir {
    let dir = tempdir().expect("create temp dir");
    let path = dir.path();

    for (name, size) in files {
        let file_path = path.join(name);
        let content = "a".repeat(*size);
        fs::write(&file_path, content).expect("write test file");
    }

    dir
}

mod confidence;
mod configuration;
mod content;
mod detection_modes;
mod versions;
