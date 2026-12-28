//! Render epochs, status and detection order: a write whose inputs predate a
//! reload's re-render, whose status the status cache has replaced, or whose
//! detection the detection cache has replaced or dropped.

use super::git_bg_tests::{cache_with_repo, clean_status};
use super::*;
use crate::config::types::ColorSpec;
use crate::git::RepositoryState;
use crate::ipc::LanguageInfo;
use crate::language::detection_cache::Detection;
use crate::language::{DetectedLanguage, DetectionCache};
use crate::theme::ThemeManager;
use std::cell::{Cell, RefCell};
use std::sync::Arc;

/// A refresh that read the theme just before a reload swapped it, and
/// writes just after the reload re-rendered, must leave the reload's
/// rendering on disk, not its own.
#[test]
fn a_write_rendered_before_a_reload_does_not_replace_its_rerender() {
    let (_dir, cache, repo) = cache_with_repo();
    let status = clean_status();
    let config = Config::default();
    let palette = Palette::default();
    let builtin = |name| ThemeManager::builtin(name).expect("builtin theme").get();
    let (old_theme, new_theme) = (builtin("default"), builtin("text"));
    let read_before = cache.render_epoch();

    cache.begin_render_epoch();
    cache
        .write_git(&repo, &status, &config, &new_theme, None, &palette)
        .expect("re-render");
    let stale = GitRendering {
        as_of: None,
        ci: None,
        generation: Some(read_before.generation),
        newest: None,
        config: &config,
        theme: &old_theme,
        palette: &palette,
    };
    cache
        .write_git_as(&repo, &status, &stale, None)
        .expect("stale write");

    let write_with = |theme: &ThemeConfig| {
        cache
            .write_git(&repo, &status, &config, theme, None, &palette)
            .expect("write git")
    };
    assert!(
        !write_with(&new_theme),
        "the reload's rendering must still be on disk"
    );
    assert!(
        write_with(&old_theme),
        "control: the two themes render differently"
    );
}

/// A reload that begins while a refresh is between taking its epoch and
/// writing re-renders the older cached status with its new config. The
/// refresh's refused attempt must be rendered again, not dropped: its newer
/// status ends up on disk, rendered with the reload's config.
#[test]
fn a_refresh_overtaken_by_a_reload_publishes_its_status_with_the_reload_config() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let before = Config::default();
    let mut after = before.clone();
    after.ui.show_icons = !before.ui.show_icons;
    let cached = clean_status();
    let refreshed = RepositoryStatus {
        untracked: 1,
        state: RepositoryState::Dirty,
        ..clean_status()
    };
    let reloaded = Cell::new(false);
    let read_inputs = || {
        if !reloaded.replace(true) {
            // The reload: adopt its config, begin its epoch, re-render.
            cache.adopt_render_config(&after);
            cache.begin_render_epoch();
            cache
                .write_git(&repo, &cached, &after, &theme, None, &palette)
                .expect("re-render");
        }
        (Arc::clone(&theme), palette.clone())
    };

    let newest = || Some(refreshed.clone());
    let refresh = CachedStatus {
        status: &refreshed,
        newest: &newest,
        as_of: None,
    };
    cache
        .publish_git_reading(&repo, refresh, &before, None, read_inputs)
        .expect("publish");

    let write_with = |config: &Config| {
        cache
            .write_git(&repo, &refreshed, config, &theme, None, &palette)
            .expect("write git")
    };
    assert!(
        !write_with(&after),
        "the refreshed status must be on disk, rendered with the reload's config"
    );
    assert!(
        write_with(&before),
        "control: the two configs render differently"
    );
}

/// One language entry; drawn with its icon or its name per `ui.show_icons`.
fn rust_entry() -> Vec<LanguageInfo> {
    vec![LanguageInfo {
        name: "rust".to_owned(),
        version: Some("1.80.0".to_owned()),
        color: ColorSpec::white(),
    }]
}

/// Languages named `names`, as a detection finds them.
fn languages(names: &[&str]) -> Vec<DetectedLanguage> {
    names
        .iter()
        .map(|name| DetectedLanguage {
            name: (*name).to_owned(),
            confidence: 1.0,
            file_count: 1,
            total_bytes: 1,
        })
        .collect()
}

/// A detection of `names` that `detections` stores for `repo`.
fn detect(detections: &DetectionCache, repo: &Path, names: &[&str]) -> Detection {
    detections.detect_and_store(repo, None, || languages(names))
}

/// The entries of `detected`: each language by name, with a version, as
/// `language.show_versions` draws none without one.
fn entries(detected: &[DetectedLanguage]) -> Vec<LanguageInfo> {
    detected
        .iter()
        .map(|language| LanguageInfo {
            name: language.name.clone(),
            version: Some("1.0.0".to_owned()),
            color: ColorSpec::white(),
        })
        .collect()
}

/// How many dialects hold the language presence marker of `repo`.
fn marked_dialects(cache: &InstantPromptCache, repo: &Path) -> usize {
    let key = path_to_cache_key(&find_project_root(repo));
    PromptDialect::ALL
        .iter()
        .filter(|&&dialect| {
            let (dir, file_name) = cache_file_parts(
                &cache.cache_dir,
                &key,
                &lang::lang_marker(&key, name::PRESENCE_TOKEN, dialect).tail(),
            );
            dir.join(file_name).exists()
        })
        .count()
}

/// A language writer whose epoch ends before it writes (a reload adopted a
/// new config and began its epoch meanwhile) must compute its entries and
/// render them again with the reload's config, not land the old rendering
/// after the reload.
#[test]
fn a_language_write_overtaken_by_a_reload_renders_with_the_reload_config() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let before = Config::default();
    let mut after = before.clone();
    after.ui.show_icons = !before.ui.show_icons;
    let reloaded = Cell::new(false);
    let read_inputs = || {
        if !reloaded.replace(true) {
            // The reload, after the writer took its epoch.
            cache.adopt_render_config(&after);
            cache.begin_render_epoch();
        }
        (Arc::clone(&theme), palette.clone())
    };
    let computed_for = RefCell::new(Vec::new());
    let render = |config: &Config,
                  _theme: &ThemeConfig,
                  _languages: &[DetectedLanguage],
                  _venv: Option<&Path>| {
        computed_for.borrow_mut().push(config.ui.show_icons);
        rust_entry()
    };
    let detections = DetectionCache::new();
    let detected = detect(&detections, &repo, &["rust"]);
    let cached = CachedDetection {
        detection: &detected,
        cache: &detections,
        watched: true,
        root: &repo,
    };

    cache
        .publish_language_reading(
            &repo,
            &[None],
            LanguageReaders::Request(None),
            cached,
            &before,
            read_inputs,
            render,
        )
        .expect("publish");

    assert_eq!(
        computed_for.into_inner().last(),
        Some(&after.ui.show_icons),
        "the entries must be computed again for the reload's config"
    );
    let write_with = |config: &Config| {
        cache
            .write_language_variants(&repo, &rust_entry(), config, &theme, None, &palette)
            .expect("write language")
    };
    assert!(
        !write_with(&after),
        "the entries must be on disk rendered with the reload's config"
    );
    assert!(
        write_with(&before),
        "control: the two configs render differently"
    );
}

/// A language writer holds a detection when a `language.detection_mode`
/// reload lands, and the reload's re-detection stores and publishes the new
/// one before the writer writes. The writer must leave the re-detection's
/// entries on disk: it renders the newer detection instead of its own, so
/// it changes nothing (#230).
#[test]
fn a_language_write_whose_detection_was_replaced_renders_the_newer_one() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let write = |detected: &[DetectedLanguage]| {
        cache
            .write_language_variants(&repo, &entries(detected), &config, &theme, None, &palette)
            .expect("write language")
    };
    let detections = DetectionCache::new();
    let held = detect(&detections, &repo, &["python"]);
    let reloaded = Cell::new(false);
    let read_inputs = || {
        if !reloaded.replace(true) {
            // The reload keeps the detection of a project a shell is in, and
            // its re-detection stores and publishes the new one.
            detections.restart_detections(|_path| true);
            let redetected = detect(&detections, &repo, &["rust"]);
            write(&redetected.languages);
        }
        (Arc::clone(&theme), palette.clone())
    };
    let rendered = RefCell::new(Vec::new());
    let render = |_config: &Config,
                  _theme: &ThemeConfig,
                  detected: &[DetectedLanguage],
                  _venv: Option<&Path>| {
        rendered.borrow_mut().push(entries(detected));
        entries(detected)
    };
    let stale = CachedDetection {
        detection: &held,
        cache: &detections,
        watched: true,
        root: &repo,
    };

    let changed = cache
        .publish_language_reading(
            &repo,
            &[None],
            LanguageReaders::Request(None),
            stale,
            &config,
            read_inputs,
            render,
        )
        .expect("publish");

    assert_eq!(
        rendered.into_inner().last(),
        Some(&entries(&languages(&["rust"]))),
        "the writer must render the detection the cache holds"
    );
    assert!(
        !changed,
        "the re-detection's entries were on disk, so nothing changed"
    );
    assert!(
        !write(&languages(&["rust"])),
        "the re-detection's entries must stay on disk"
    );
    assert!(
        write(&held.languages),
        "control: the two detections render differently"
    );
}

/// A language writer's first attempt changes the entries; before its end
/// check another job stores a detection with the same languages (whose
/// publish changes nothing, so it rings no shell). The writer renders that
/// one again and finds every file current, but must still report the
/// change its first attempt made, or nobody repaints the shells.
#[test]
fn a_language_write_replaced_by_an_equal_detection_after_writing_reports_its_change() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let detections = DetectionCache::new();
    let held = detect(&detections, &repo, &["rust"]);
    let other_job = detections.clone();
    let hook_repo = repo.clone();
    *cache.after_language_writes.lock_or_recover() = Some(Box::new(move || {
        let _equal = detect(&other_job, &hook_repo, &["rust"]);
    }));
    let rendered = Cell::new(0_u32);
    let render = |_config: &Config,
                  _theme: &ThemeConfig,
                  detected: &[DetectedLanguage],
                  _venv: Option<&Path>| {
        rendered.set(rendered.get().saturating_add(1));
        entries(detected)
    };
    let cached = CachedDetection {
        detection: &held,
        cache: &detections,
        watched: true,
        root: &repo,
    };

    let changed = cache
        .publish_language_reading(
            &repo,
            &[None],
            LanguageReaders::Request(None),
            cached,
            &config,
            || (Arc::clone(&theme), palette.clone()),
            render,
        )
        .expect("publish");

    assert_eq!(
        rendered.get(),
        2,
        "control: the replaced detection is rendered again"
    );
    assert!(changed, "the first attempt's change must be reported");
}

/// A `language.detection_mode` reload keeps the detection of a project a
/// shell is in until its re-detection replaces it, and drops the others. A
/// writer holding a kept detection still writes it, presence marker
/// included, so that project keeps its language segment meanwhile; one
/// holding a dropped detection writes nothing.
#[test]
fn after_a_restart_a_kept_detection_is_written_and_a_dropped_one_is_not() {
    let (dir, cache, kept) = cache_with_repo();
    let dropped = dir.path().join("other");
    std::fs::create_dir_all(dropped.join(".git")).expect("git dir");
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let detections = DetectionCache::new();
    let kept_detection = detect(&detections, &kept, &["rust"]);
    let dropped_detection = detect(&detections, &dropped, &["rust"]);
    detections.restart_detections(|path| path == kept.as_path());
    let publish = |repo: &Path, detection: &Detection| {
        let cached = CachedDetection {
            detection,
            cache: &detections,
            watched: true,
            root: repo,
        };
        cache
            .publish_language_reading(
                repo,
                &[None],
                LanguageReaders::Request(None),
                cached,
                &config,
                || (Arc::clone(&theme), palette.clone()),
                |_config, _theme, detected, _venv| entries(detected),
            )
            .expect("publish")
    };

    assert!(
        publish(&kept, &kept_detection),
        "a kept detection is written"
    );
    assert_eq!(
        marked_dialects(&cache, &kept),
        PromptDialect::ALL.len(),
        "a kept detection marks its language present"
    );
    assert!(
        !publish(&dropped, &dropped_detection),
        "a dropped detection must write nothing"
    );
    assert_eq!(
        marked_dialects(&cache, &dropped),
        0,
        "a dropped detection must not mark its language present"
    );
}

/// A language write refused for its epoch leaves no presence marker: the
/// marker would tell the prompt an entry exists that was never written.
#[test]
fn a_language_write_refused_for_its_epoch_writes_no_presence_marker() {
    let (_dir, cache, repo) = cache_with_repo();
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let key = path_to_cache_key(&find_project_root(&repo));
    let read_before = cache.render_epoch();
    cache.begin_render_epoch();

    let stale = WriteGate {
        ci: None,
        generation: Some(read_before.generation),
        status: None,
        detection: None,
    };
    let response = Response::Language {
        languages: rust_entry(),
    };
    cache
        .write_variants(
            &key,
            CacheKind::Lang,
            &LangScope::default(),
            None,
            Some(&stale),
            |position, color| {
                let ctx = render_context(&config, &theme, &palette, position, color);
                Ok(render_all_dialects(&response, &ctx))
            },
        )
        .expect("refused write");

    for dialect in PromptDialect::ALL {
        let (dir, file_name) = cache_file_parts(
            &cache.cache_dir,
            &key,
            &lang::lang_marker(&key, name::PRESENCE_TOKEN, dialect).tail(),
        );
        assert!(
            !dir.join(file_name).exists(),
            "a refused write must not mark the language present ({dialect:?})"
        );
    }
}

/// A refresh can publish between a reload's re-render and its cleanup. The
/// cleanup must keep what the refresh wrote, or confirmed unchanged, in the
/// reload's epoch, and still delete every git file rendered before it: other
/// repositories', and one an earlier agent left for the refreshed one.
#[test]
fn the_reload_cleanup_keeps_what_a_refresh_published_in_its_epoch() {
    let (dir, cache, written) = cache_with_repo();
    let repo_in = |name: &str| {
        let repo = dir.path().join(name);
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
        repo
    };
    let (confirmed, untouched) = (repo_in("confirmed"), repo_in("untouched"));
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let config = Config::default();
    let clean = clean_status();
    let dirty = RepositoryStatus {
        untracked: 1,
        state: RepositoryState::Dirty,
        ..clean_status()
    };
    let write = |repo: &Path, status: &RepositoryStatus| {
        cache
            .write_git(repo, status, &config, &theme, None, &palette)
            .expect("write git")
    };
    for repo in [&written, &confirmed, &untouched] {
        write(repo, &clean);
    }
    let key = path_to_cache_key(&find_project_root(&written));
    let (stale_dir, stale_name) = cache_file_parts(&cache.cache_dir, &key, "git.oldbg.ansi");
    let earlier_agents = stale_dir.join(stale_name);
    std::fs::write(&earlier_agents, "old").expect("an earlier agent's entry");

    cache.begin_render_epoch();
    // Refreshes after the re-render: one status changed, one did not.
    let publish = |repo: &Path, status: &RepositoryStatus| {
        let newest = || Some(status.clone());
        let cached = CachedStatus {
            status,
            newest: &newest,
            as_of: None,
        };
        cache
            .publish_git_reading(repo, cached, &config, None, || {
                (Arc::clone(&theme), palette.clone())
            })
            .expect("publish")
    };
    assert!(publish(&written, &dirty), "control: the refresh writes");
    assert!(
        !publish(&confirmed, &clean),
        "control: the refresh confirms"
    );
    cache.remove_rendered_before_epoch(&HashSet::new());

    assert!(
        !write(&written, &dirty),
        "what the refresh wrote in the epoch must stay"
    );
    assert!(
        !write(&confirmed, &clean),
        "what the refresh confirmed in the epoch must stay"
    );
    assert!(
        !earlier_agents.exists(),
        "a file no write record names was rendered before the epoch"
    );
    assert!(
        write(&untouched, &clean),
        "a repository nothing wrote in the epoch must lose its entries"
    );
}

/// The cleanup keeps a language entry a refresh published in the epoch, and
/// an older one only for a key the reload is rendering again.
#[test]
fn language_entries_survive_the_cleanup_when_current_or_rerendering() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let cache = InstantPromptCache::new_in_dir(dir.path().join("cache")).expect("cache");
    let [published, rerendering, old] = ["published", "rerendering", "old"].map(|name| {
        let project = dir.path().join(name);
        std::fs::create_dir_all(project.join(".git")).expect("git dir");
        project
    });
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let write = |project: &Path| {
        cache
            .write_language_variants(
                project,
                &rust_entry(),
                &Config::default(),
                &theme,
                None,
                &Palette::default(),
            )
            .expect("write language")
    };
    write(&rerendering);
    write(&old);
    cache.begin_render_epoch();
    write(&published);

    let key = path_to_cache_key(&find_project_root(&rerendering));
    cache.remove_rendered_before_epoch(&HashSet::from([key]));

    let dialects = PromptDialect::ALL.len();
    assert_eq!(marked_dialects(&cache, &published), dialects);
    assert_eq!(marked_dialects(&cache, &rerendering), dialects);
    assert_eq!(marked_dialects(&cache, &old), 0);
    assert!(!write(&published), "its entries must stay too");
    assert!(!write(&rerendering), "its entries must stay too");
    assert!(write(&old), "control: its entries were deleted");
}
