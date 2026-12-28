//! Language entries per reader: each forwarded virtualenv has its own
//! files, the readers remembered per project are bounded, and the cleanups
//! that work per key cover every scope.

use super::git_bg_tests::cache_with_repo;
use super::lang::MAX_VENVS_PER_KEY;
use super::name::PRESENCE_TOKEN;
use super::*;
use crate::config::types::ColorSpec;
use crate::ipc::LanguageInfo;
use crate::language::DetectionCache;
use crate::theme::ThemeManager;

/// A Python entry at `version`.
fn python(version: &str) -> Vec<LanguageInfo> {
    vec![LanguageInfo {
        name: "python".to_owned(),
        version: Some(version.to_owned()),
        color: ColorSpec::white(),
    }]
}

/// Path of the file `{key}.{variant}.{token}.ansi` of `repo`, with the token `base`
/// taken in the scope of a shell forwarding `venv`.
fn scoped_path(
    cache: &InstantPromptCache,
    repo: &Path,
    variant: &str,
    base: &str,
    venv: Option<&str>,
) -> PathBuf {
    let key = path_to_cache_key(&find_project_root(repo));
    let token = LangScope::of(venv).token(base);
    let (dir, file_name) =
        cache_file_parts(&cache.cache_dir, &key, &format!("{variant}.{token}.ansi"));
    dir.join(file_name)
}

/// Publish `repo`'s entries for `readers`, with Python at the version
/// `version_for` gives each reader's virtualenv.
fn publish(
    cache: &InstantPromptCache,
    repo: &Path,
    readers: LanguageReaders<'_>,
    version_for: impl Fn(Option<&Path>) -> &'static str,
) {
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let palette = Palette::default();
    let detections = DetectionCache::new();
    let detection = detections.detect_and_store(repo, None, Vec::new);
    let cached = CachedDetection {
        detection: &detection,
        cache: &detections,
        watched: true,
        root: repo,
    };
    cache
        .publish_language_reading(
            repo,
            &[None],
            readers,
            cached,
            &Config::default(),
            || (Arc::clone(&theme), palette.clone()),
            |_config, _theme, _detected, venv| python(version_for(venv)),
        )
        .expect("publish");
}

/// The version each test virtualenv stands for.
fn version_of(venv: Option<&Path>) -> &'static str {
    match venv.and_then(Path::to_str) {
        Some("/venvs/a") => "3.9.9",
        Some("/venvs/b") => "3.10.10",
        Some(_) => "3.11.11",
        None => "3.8.8",
    }
}

fn holds(path: &Path, version: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.contains(version))
}

/// A request writes only the files its own shell reads, marker included;
/// a write with no request behind it renders every recorded reader with
/// that reader's virtualenv.
#[test]
fn each_reader_has_its_own_entries_and_marker() {
    let (_dir, cache, repo) = cache_with_repo();
    let entry = |venv| scoped_path(&cache, &repo, "lang", "none", venv);
    let marker = |venv| scoped_path(&cache, &repo, "lang", PRESENCE_TOKEN, venv);

    publish(
        &cache,
        &repo,
        LanguageReaders::Request(Some("/venvs/a")),
        version_of,
    );
    assert!(holds(&entry(Some("/venvs/a")), "3.9.9"));
    assert!(marker(Some("/venvs/a")).is_file());
    for other in [None, Some("/venvs/b")] {
        assert!(
            !entry(other).exists(),
            "{other:?} got another reader's entry"
        );
        assert!(
            !marker(other).exists(),
            "{other:?} got another reader's marker"
        );
    }

    publish(
        &cache,
        &repo,
        LanguageReaders::Request(Some("/venvs/b")),
        version_of,
    );
    publish(&cache, &repo, LanguageReaders::Request(None), version_of);
    assert!(holds(&entry(Some("/venvs/a")), "3.9.9"));
    assert!(holds(&entry(Some("/venvs/b")), "3.10.10"));
    assert!(holds(&entry(None), "3.8.8"));

    // Every reader's version moved: one background write follows them all.
    publish(
        &cache,
        &repo,
        LanguageReaders::Recorded,
        |venv| match version_of(venv) {
            "3.9.9" => "3.9.10",
            "3.10.10" => "3.10.11",
            _ => "3.8.9",
        },
    );
    assert!(holds(&entry(Some("/venvs/a")), "3.9.10"));
    assert!(holds(&entry(Some("/venvs/b")), "3.10.11"));
    assert!(holds(&entry(None), "3.8.9"));
}

/// An empty forwarded path is no virtualenv, and no scoped token can be
/// taken for an unscoped one: the presence marker's own `-` included.
#[test]
fn scopes_never_share_a_token() {
    let none = LangScope::default();
    let scoped = LangScope::of(Some("/venvs/a"));
    assert_eq!(LangScope::of(Some("")), none);
    assert_eq!(LangScope::of(None), none);
    assert_ne!(scoped, LangScope::of(Some("/venvs/b")));
    for base in ["none", "black", PRESENCE_TOKEN] {
        assert_eq!(none.token(base), base);
        assert!(none.owns(base), "{base}");
        assert!(!scoped.owns(base), "{base}");
        assert!(scoped.owns(&scoped.token(base)), "{base}");
        assert!(!none.owns(&scoped.token(base)), "{base}");
        assert!(!LangScope::of(Some("/venvs/b")).owns(&scoped.token(base)));
    }
}

/// The readers remembered for a project are capped; the least recently seen
/// goes first, and a project nobody asked about is rendered for a shell
/// forwarding no virtualenv.
#[test]
fn recorded_readers_are_bounded_and_least_recent_goes_first() {
    let (_dir, cache, repo) = cache_with_repo();
    let key = path_to_cache_key(&find_project_root(&repo));
    assert_eq!(cache.recorded_readers(&key), vec![None]);

    let venvs: Vec<String> = (0..=MAX_VENVS_PER_KEY)
        .map(|index| format!("/venvs/{index}"))
        .collect();
    cache.note_language_reader(&repo, None);
    for venv in venvs.iter().take(MAX_VENVS_PER_KEY.saturating_sub(1)) {
        cache.note_language_reader(&repo, Some(venv));
    }
    // Seen again: the shell with no virtualenv is now the most recent.
    cache.note_language_reader(&repo, None);
    cache.note_language_reader(&repo, venvs.last().map(String::as_str));

    let recorded = cache.recorded_readers(&key);
    assert_eq!(recorded.len(), MAX_VENVS_PER_KEY);
    assert!(recorded.contains(&None), "a reader seen again must stay");
    assert!(
        !recorded.contains(&venvs.first().cloned()),
        "the least recently seen reader must go: {recorded:?}"
    );
}

/// The reload cleanup keeps, of a project it renders again, the files of
/// the readers its job will render, in every scope, and deletes a scope
/// nothing will render again. The restart clear removes every scope.
#[test]
fn per_key_cleanups_cover_every_scope() {
    let (_dir, cache, repo) = cache_with_repo();
    let key = path_to_cache_key(&find_project_root(&repo));
    publish(
        &cache,
        &repo,
        LanguageReaders::Request(Some("/venvs/a")),
        version_of,
    );
    publish(&cache, &repo, LanguageReaders::Request(None), version_of);
    // A scope whose reader is no longer recorded, as after the cap evicted it.
    let theme = ThemeManager::builtin("default")
        .expect("builtin theme")
        .get();
    let response = Response::Language {
        languages: python("3.11.11"),
    };
    let (config, palette) = (Config::default(), Palette::default());
    cache
        .write_variants(
            &key,
            CacheKind::Lang,
            &LangScope::of(Some("/venvs/gone")),
            None,
            None,
            |position, color| {
                let ctx = render_context(&config, &theme, &palette, position, color);
                Ok(render_all_dialects(&response, &ctx))
            },
        )
        .expect("write the forgotten scope");
    let files = |venv| {
        [
            scoped_path(&cache, &repo, "lang", "none", venv),
            scoped_path(&cache, &repo, "lang", PRESENCE_TOKEN, venv),
        ]
    };
    assert!(files(Some("/venvs/gone")).iter().all(|file| file.is_file()));

    cache.begin_render_epoch();
    cache.remove_rendered_before_epoch(&HashSet::from([key]));

    for recorded in [Some("/venvs/a"), None] {
        for file in files(recorded) {
            assert!(file.is_file(), "{} must wait for its job", file.display());
        }
    }
    for file in files(Some("/venvs/gone")) {
        assert!(!file.exists(), "{} is rendered by nobody", file.display());
    }

    cache.clear_unrefreshable_files();
    for scope in [Some("/venvs/a"), None] {
        for file in files(scope) {
            assert!(!file.exists(), "{} survived a restart", file.display());
        }
    }
}
