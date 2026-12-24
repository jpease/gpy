//! A config reload that changes `language.detection_mode`: detections cached
//! under the old mode are replaced or dropped (#228), and never published
//! after the new mode's (#230).

use super::*;
use crate::agent::events::reload::regen_language_caches;
use crate::config::types::DetectionMode;
use crate::language::{DetectedLanguage, Detector};

/// A git repository holding `files` (name, content).
fn repo_with(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let (tmp, repo) = create_temp_repo();
    for (name, content) in files {
        fs::write(repo.join(name), content).expect("write fixture file");
    }
    (tmp, repo)
}

/// A Rust project with a stray Python script: `markers` shows Python (its
/// `.py` extension is a marker), `hybrid` drops it (no Python marker file).
fn rust_project_with_a_python_script() -> (tempfile::TempDir, PathBuf) {
    repo_with(&[
        ("Cargo.toml", "[package]\nname = \"x\"\n"),
        ("main.rs", "fn main() {}\n"),
        ("helper.py", "print('x')\n"),
    ])
}

/// Name and file count of each language, in order.
fn summary(languages: &[DetectedLanguage]) -> Vec<(String, usize)> {
    languages
        .iter()
        .map(|language| (language.name.clone(), language.file_count))
        .collect()
}

/// Cached data only: no version probe runs.
fn config_with(mode: DetectionMode) -> Config {
    let mut config = Config::default();
    config.language.show_versions = false;
    config.language.detection_mode = mode;
    config
}

/// Apply the reload `old` -> `new`. Its jobs run on this runtime's blocking
/// pool; dropping the runtime waits for them.
fn reload(ctx: &AgentContext, old: &Config, new: &Config) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let entered = runtime.enter();
    handle_config_reload(
        ctx,
        &Arc::new(Mutex::new(None)),
        WatcherConfig::default(),
        true,
        old,
        new,
    )
    .expect("config reload should succeed");
    drop(entered);
    drop(runtime);
}

/// Detect `repo`'s languages under the mode of the context's config manager
/// (the default, `markers`) and write their entries in the contexts the
/// reload renders, so a re-render that changes nothing writes nothing.
fn detect_now(ctx: &AgentContext, repo: &Path, config: &Config) -> bool {
    regen_language_caches(ctx, repo, repo, config, LanguageRefreshMode::Immediate)
}

/// A project a shell is in is re-detected under the new mode, its entries
/// re-rendered from that result, and the doorbell rung because they changed.
/// Without this the `markers` result stayed: a language request serves the
/// cached detection at any age in a watched repository, and a status refresh
/// re-detects only when the entry is due (`DetectionCache::should_refresh`).
#[cfg(unix)]
#[test]
#[serial_test::serial(global_ttl)]
fn a_detection_mode_reload_redetects_a_project_a_shell_is_in() {
    let (_tmp, repo) = rust_project_with_a_python_script();
    let cache_tmp = tempdir().expect("cache dir");
    let mut ctx = make_hermetic_ctx(cache_tmp.path());
    let rings = count_rings(&mut ctx);
    ctx.registry
        .register(std::process::id(), Some(repo.clone()));
    let (markers, hybrid) = (
        config_with(DetectionMode::Markers),
        config_with(DetectionMode::Hybrid),
    );

    assert!(
        detect_now(&ctx, &repo, &markers),
        "control: detection under markers writes the entries"
    );
    let before = ctx.language_cache.get(&repo).expect("detection cached");
    let under_hybrid = Detector::detect_directory_bounded(&repo, DetectionMode::Hybrid);
    assert!(
        before.iter().any(|language| language.name == "python")
            && !under_hybrid
                .iter()
                .any(|language| language.name == "python"),
        "control: markers shows python, hybrid does not: {before:?} vs {under_hybrid:?}"
    );

    let rung_before = rung(&rings);
    reload(&ctx, &markers, &hybrid);

    let after = ctx.language_cache.get(&repo).expect("detection cached");
    assert_eq!(
        summary(&after),
        summary(&under_hybrid),
        "the reload must re-detect under the new mode"
    );
    assert!(
        rung(&rings) > rung_before,
        "the re-rendered entries changed, so the doorbell must ring"
    );
    let theme = ctx.theme_manager.get();
    let palette = ctx.palette_cache.get();
    let rendered = crate::language::display::background_display_info(
        &under_hybrid,
        &theme,
        &hybrid.language,
        &repo,
        None,
    );
    assert!(
        !ctx.instant_cache
            .write_language_variants(&repo, &rendered, &hybrid, &theme, None, &palette)
            .expect("write language cache"),
        "the reload must publish the languages detected under the new mode"
    );
}

/// Re-detection whose rendered entries come out the same leaves the doorbell
/// silent: both modes show only Rust here.
#[cfg(unix)]
#[test]
#[serial_test::serial(global_ttl)]
fn a_detection_mode_reload_that_renders_the_same_does_not_ring() {
    let (_tmp, repo) = repo_with(&[
        ("Cargo.toml", "[package]\nname = \"x\"\n"),
        ("main.rs", "fn main() {}\n"),
    ]);
    let cache_tmp = tempdir().expect("cache dir");
    let mut ctx = make_hermetic_ctx(cache_tmp.path());
    let rings = count_rings(&mut ctx);
    ctx.registry
        .register(std::process::id(), Some(repo.clone()));
    let (markers, hybrid) = (
        config_with(DetectionMode::Markers),
        config_with(DetectionMode::Hybrid),
    );
    assert!(
        detect_now(&ctx, &repo, &markers),
        "control: entries written"
    );
    let before = summary(&ctx.language_cache.get(&repo).expect("detection cached"));
    let under_hybrid = summary(&Detector::detect_directory_bounded(
        &repo,
        DetectionMode::Hybrid,
    ));
    assert_ne!(
        before, under_hybrid,
        "control: the modes count different evidence"
    );

    let rung_before = rung(&rings);
    reload(&ctx, &markers, &hybrid);

    assert_eq!(
        summary(&ctx.language_cache.get(&repo).expect("detection cached")),
        under_hybrid,
        "the reload must re-detect under the new mode"
    );
    assert_eq!(
        rung(&rings),
        rung_before,
        "entries that render the same must not ring the doorbell"
    );
}

/// A project no shell is in is not re-detected by the reload; its cached
/// detection is dropped, so its next request detects under the new mode.
/// A reload that leaves the mode alone drops nothing.
#[test]
#[serial_test::serial(global_ttl)]
fn a_detection_mode_reload_drops_detections_of_projects_no_shell_is_in() {
    let (_tmp, repo) = rust_project_with_a_python_script();
    let (_other_tmp, other) = rust_project_with_a_python_script();
    let cache_tmp = tempdir().expect("cache dir");
    let ctx = make_hermetic_ctx(cache_tmp.path());
    ctx.registry
        .register(std::process::id(), Some(repo.clone()));
    let (markers, hybrid) = (
        config_with(DetectionMode::Markers),
        config_with(DetectionMode::Hybrid),
    );
    assert!(
        detect_now(&ctx, &repo, &markers),
        "control: entries written"
    );
    assert!(
        detect_now(&ctx, &other, &markers),
        "control: entries written"
    );

    let mut unrelated = markers.clone();
    unrelated.agent.timeout_seconds =
        crate::config::types::AgentTimeout::new(markers.agent.timeout_seconds.get() + 1)
            .expect("valid agent timeout");
    reload(&ctx, &markers, &unrelated);
    assert!(
        ctx.language_cache.get(&other).is_some(),
        "a reload that keeps the mode must keep cached detections"
    );

    reload(&ctx, &unrelated, &hybrid);
    assert!(
        ctx.language_cache.get(&other).is_none(),
        "a project no shell is in must lose its detection under the old mode"
    );
    assert_eq!(
        ctx.language_cache.get(&repo).as_deref().map(summary),
        Some(summary(&Detector::detect_directory_bounded(
            &repo,
            DetectionMode::Hybrid
        ))),
        "a project a shell is in holds a detection under the new mode"
    );
}

/// A language job holds a detection made under the old mode when a
/// detection-mode reload lands (here a re-render an earlier reload queued,
/// which reads the cached detection), and the reload's re-detection
/// publishes before the job does. The job must leave the new mode's entries
/// on disk and change nothing.
#[test]
#[serial_test::serial(global_ttl)]
fn a_job_holding_a_detection_from_before_a_detection_mode_reload_leaves_the_new_one() {
    let (_tmp, repo) = rust_project_with_a_python_script();
    let cache_tmp = tempdir().expect("cache dir");
    let ctx = make_hermetic_ctx(cache_tmp.path());
    ctx.registry
        .register(std::process::id(), Some(repo.clone()));
    let (markers, hybrid) = (
        config_with(DetectionMode::Markers),
        config_with(DetectionMode::Hybrid),
    );
    assert!(
        detect_now(&ctx, &repo, &markers),
        "control: entries written"
    );
    let held = detected_languages_for(&ctx, &repo, LanguageRefreshMode::CachedOnly)
        .expect("control: the queued re-render reads the cached detection");

    reload(&ctx, &markers, &hybrid);
    let wrote = publish_detected_languages(&ctx, LanguagePaths::at(&repo), &markers, &held, None);

    let theme = ctx.theme_manager.get();
    let palette = ctx.palette_cache.get();
    let holds = |detected: &[DetectedLanguage]| {
        let entries = background_display_info(detected, &theme, &hybrid.language, &repo, None);
        !ctx.instant_cache
            .write_language_variants(&repo, &entries, &hybrid, &theme, None, &palette)
            .expect("write language cache")
    };
    assert!(
        holds(&Detector::detect_directory_bounded(
            &repo,
            DetectionMode::Hybrid
        )),
        "the re-detection's entries must stay on disk"
    );
    assert!(!wrote, "the job's older detection must change nothing");
    assert!(
        !holds(&held.languages),
        "control: the two modes' entries render differently"
    );
}
