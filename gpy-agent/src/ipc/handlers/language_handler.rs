//! IPC handler for language detection requests; detection lives in [`crate::language`].

use super::git_handler::{Watch, WatcherSlot, watch_state};
use super::{HandlerError, RenderDeps, notify_if_changed, spawn_detached};
use crate::cache::instant_prompt::{CachedDetection, LanguageReaders};
use crate::config::Config;
use crate::git::cache::GitStatusCache;
use crate::ipc::single_flight::{JobGuard, SharedJob, SingleFlight};
use crate::ipc::{LanguageInfo, Response};
use crate::language::detection_cache::{Detection, LANGUAGE_REFRESH_INTERVAL};
use crate::language::display::{DisplayRequest, Versions, background_display_info, display_info};
use crate::language::venv::PythonVenv;
use crate::language::version::VersionPins;
use crate::language::{DetectedLanguage, DetectionCache};
use crate::sync_ext::MutexExt;
use crate::theme::ThemeConfig;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Handler for programming language detection queries.
pub struct LanguageHandler {
    /// Publishing handles; see [`LanguageHandler::publish_language_status`].
    render: RenderDeps,
    language_cache: DetectionCache,
    /// Status the detection job records its signature from, so the first
    /// status refresh does not find the fresh result due and walk again.
    git_cache: Arc<GitStatusCache>,
    in_flight: SingleFlight<PathBuf, Detection>,
    /// Whom each job in `in_flight` publishes for; see [`AskedFrom`].
    asked_from: Arc<AskedFrom>,
    /// Version probes running off the request path, one per [`ProbeKey`].
    probes_in_flight: SingleFlight<ProbeKey, ()>,
    /// Tells whether change events keep a repository's detection current.
    watcher: Option<WatcherSlot>,
}

/// What a version probe renders for: a request for anything else must not
/// join it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ProbeKey {
    root: PathBuf,
    /// The starter's venv directory.
    venv: Option<PathBuf>,
    /// [`VersionPins::stamp`]: a probe for a version file since edited caches
    /// its result under the old stamp, where the request would not find it.
    pins: Option<u64>,
}

/// What one request looks its versions up under, read once so that every
/// step of it finds what an earlier one cached.
#[derive(Clone, Default)]
struct VersionScope {
    /// The project's version files; `None` when versions are not shown.
    pins: Option<VersionPins>,
    venv: Option<PythonVenv>,
    /// The virtualenv the shell forwarded, as sent: it names the instant
    /// entries the shell reads, whether or not it resolved to `venv`.
    forwarded: Option<String>,
}

/// The project of one request.
#[derive(Clone, Copy)]
struct Project<'a> {
    /// Where its languages are detected, cached and probed for versions.
    root: &'a Path,
    /// Where its entries are published: the path the shell reads them under.
    cache_path: &'a Path,
    /// Whether change events keep its detection current; see
    /// [`LanguageHandler::is_watched`].
    watched: bool,
}

impl<'a> Project<'a> {
    /// `detection` of this project, held by `cache`, to publish.
    const fn cached(
        self,
        detection: &'a Detection,
        cache: &'a DetectionCache,
    ) -> CachedDetection<'a> {
        CachedDetection {
            detection,
            cache,
            root: self.root,
            watched: self.watched,
        }
    }
}

/// How many version probes one request waits for: a second one when a version
/// file was edited during the first.
const PROBE_ROUNDS: u32 = 2;

/// By project root, the paths whose entries its detection job publishes:
/// every [`Project::cache_path`] a request started or joined the job from.
/// Outside git the shells of one project read entries under different paths.
///
/// Locked while a request adds its path and starts or joins the job, and
/// while the job frees its slot and takes the paths, so no path is added to
/// a job that has already taken them. Nothing takes it while holding a lock
/// of the `in_flight` jobs.
type AskedFrom = Mutex<HashMap<PathBuf, HashSet<PathBuf>>>;

type LanguageJob = SharedJob<Detection>;
type LanguageJobGuard = JobGuard<PathBuf, Detection>;

impl LanguageHandler {
    /// Create a new `LanguageHandler`.
    #[must_use]
    pub fn new(
        render: RenderDeps,
        language_cache: DetectionCache,
        git_cache: Arc<GitStatusCache>,
    ) -> Self {
        Self {
            render,
            language_cache,
            git_cache,
            in_flight: SingleFlight::new(),
            asked_from: Arc::default(),
            probes_in_flight: SingleFlight::new(),
            watcher: None,
        }
    }

    /// Ask `watcher` whether a repository has a live watch: a stale hit in
    /// one without re-detects in the background; see
    /// [`Self::revalidate_stale_hit`].
    #[must_use]
    pub fn with_watcher(mut self, watcher: WatcherSlot) -> Self {
        self.watcher = Some(watcher);
        self
    }

    /// Handle language detection for a given path.
    ///
    /// The whole request, detection and version probes included, waits at most
    /// `agent.timeout_seconds`. A version probe that outlasts it keeps running,
    /// then writes the instant cache and rings the shells itself.
    ///
    /// # Errors
    /// Fails if a cold detection or version probe exceeds the timeout budget;
    /// the work keeps running and its result is served from cache next time.
    pub(crate) fn detect(
        &self,
        path: &crate::security::SafePath,
        _is_last: bool,
        prev_bg: Option<&str>,
        virtual_env: Option<&str>,
    ) -> Result<Response, HandlerError> {
        let config = self.render.config_manager.get();
        if !config.segment_enabled("language") {
            return Ok(Response::Language { languages: vec![] });
        }
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "AgentTimeout caps timeout_seconds at 300, so now plus it cannot overflow Instant"
        )]
        let deadline = Instant::now() + Duration::from_secs(config.agent.timeout_seconds.get());

        let theme = self.render.theme_manager.get();
        let request_path = path.as_path();
        // Detect at the git root, else the nearest marker ancestor. Outside git
        // the instant cache stays keyed by the request path (`realpath $PWD`).
        let project_root = crate::language::project_root(request_path);
        let in_git_repo = project_root.is_git();
        let repo_root = project_root.into_path();
        let cache_path = if in_git_repo {
            repo_root.as_path()
        } else {
            request_path
        };
        let project = Project {
            root: &repo_root,
            cache_path,
            watched: in_git_repo && self.is_watched(&repo_root, &config),
        };

        // Recorded before any job starts, so background writes render this
        // shell's entries too, even when this request times out. Resolved
        // against the project root: outside git, `cache_path` may be a
        // subdirectory without the project's `.venv`.
        self.render
            .instant_cache
            .note_language_reader(cache_path, virtual_env);
        let python_venv =
            crate::language::venv::resolve_python_venv(&repo_root, virtual_env.map(Path::new));

        // On a cold miss, wait on the single-flight job only up to a bounded budget.
        let detected_languages = if let Some(cached) = self.language_cache.detection(&repo_root) {
            // Never wait here: the stale value is served now and the job's
            // result reaches the shell through the repaint doorbell.
            self.revalidate_stale_hit(project, &cached);
            cached
        } else {
            let job = self.language_detection_job(project);
            let Some(detected) = job.wait_timeout(remaining(deadline)) else {
                // Error rather than empty success, so a slow scan never
                // clobbers a good prompt with a blank one.
                return Err(HandlerError::TimedOut("Language detection"));
            };
            detected
        };

        // Versions come from the caches; a cold one is probed by a background
        // job, waited on only for what is left of the budget.
        let mut scope = VersionScope {
            pins: config
                .language
                .show_versions
                .then(|| VersionPins::read(&repo_root)),
            venv: python_venv,
            forwarded: virtual_env.map(str::to_owned),
        };
        let mut probe_rounds = PROBE_ROUNDS;
        let (languages, publish) = loop {
            let request =
                DisplayRequest::new(&detected_languages.languages, &theme, &config.language)
                    .with_cwd(Some(&repo_root))
                    .with_pins(scope.pins.as_ref())
                    .with_venv(scope.venv.as_ref());
            if let Ok(languages) = display_info(&request, Versions::Cached) {
                break (languages, true);
            }
            let (probe, started_here) =
                self.version_probe_job(project, &detected_languages, &scope, prev_bg);
            // Error rather than a version-less render, for the same reason as
            // a slow detection.
            probe
                .wait_timeout(remaining(deadline))
                .ok_or(HandlerError::TimedOut("Language version probe"))?;
            // The wait can outlast an edit of a version file. The job then
            // cached and published for the files as they are now, and what
            // is cached for `scope` is the previous version, or nothing once
            // a change event cleared it.
            let current = scope.pins.as_ref().map(|_| VersionPins::read(&repo_root));
            let edited = current.as_ref().map(VersionPins::stamp)
                != scope.pins.as_ref().map(VersionPins::stamp);
            probe_rounds = probe_rounds.saturating_sub(1);
            if edited && probe_rounds > 0 {
                scope.pins = current;
                continue;
            }
            // The job has cached every result, so a version still cold (its
            // entry already expired, or the wall clock stepped back) shows
            // as none rather than failing a request that is in budget.
            let languages = display_info(&request, Versions::Settled).unwrap_or_default();
            // A job this request started already published its inputs. After
            // yet another edit these entries describe files that are gone;
            // the next request probes and publishes for the new ones.
            break (languages, !started_here && !edited);
        };

        // Refresh the instant cache and repaint other live shells on change.
        if publish {
            self.publish_request_languages(project, prev_bg, &config, &detected_languages, &scope);
        }

        Ok(Response::Language { languages })
    }

    /// Publish the entries of `detected`, the detection a request served for
    /// `project` (and `prev_bg`), with the cached
    /// versions and the request's `scope`. The entries are computed
    /// again for the inputs current at write time: a config reload's config,
    /// which the manager has not stored yet while the reload runs, may
    /// differ from the one the reply used, and no cheap test tells them
    /// apart. A detection stored after `detected` is published instead
    /// ([`CachedDetection`]).
    fn publish_request_languages(
        &self,
        project: Project<'_>,
        prev_bg: Option<&str>,
        config: &Config,
        detected: &Detection,
        scope: &VersionScope,
    ) {
        Self::publish_languages(
            &self.render,
            project.cache_path,
            prev_bg,
            LanguageReaders::Request(scope.forwarded.as_deref()),
            project.cached(detected, &self.language_cache),
            config,
            |render_config, render_theme, languages, _venv| {
                let display = DisplayRequest::new(languages, render_theme, &render_config.language)
                    .with_cwd(Some(project.root))
                    .with_pins(scope.pins.as_ref())
                    .with_venv(scope.venv.as_ref());
                display_info(&display, Versions::Settled).unwrap_or_default()
            },
        );
    }

    /// Probe `detected`'s cold versions off the request path, publish them for
    /// `project` (and `prev_bg`), repainting on change, then complete. One
    /// job per [`ProbeKey`]; a request that finds another request's job
    /// running waits for it, and is `false` in the returned pair. A
    /// detection stored after `detected` is probed and published instead
    /// ([`CachedDetection`]).
    fn version_probe_job(
        &self,
        project: Project<'_>,
        detected: &Detection,
        scope: &VersionScope,
        prev_bg: Option<&str>,
    ) -> (Arc<SharedJob<()>>, bool) {
        let render = self.render.clone();
        let language_cache = self.language_cache.clone();
        let cache_path_owned = project.cache_path.to_path_buf();
        let repo_root_owned = project.root.to_path_buf();
        let watched = project.watched;
        let detected_owned = detected.clone();
        let scope_owned = scope.clone();
        let prev_bg_owned = prev_bg.map(str::to_owned);
        let mut started = false;
        let job_key = ProbeKey {
            root: project.root.to_path_buf(),
            venv: scope.venv.as_ref().map(|venv| venv.dir().to_path_buf()),
            pins: scope.pins.as_ref().map(VersionPins::stamp),
        };
        let job = self.probes_in_flight.get_or_start(job_key, (), |guard| {
            started = true;
            spawn_detached(move || {
                let config = render.config_manager.get();
                let probed = Project {
                    root: &repo_root_owned,
                    cache_path: &cache_path_owned,
                    watched,
                };
                Self::publish_languages(
                    &render,
                    probed.cache_path,
                    prev_bg_owned.as_deref(),
                    LanguageReaders::Request(scope_owned.forwarded.as_deref()),
                    probed.cached(&detected_owned, &language_cache),
                    &config,
                    |render_config, theme, languages, _venv| {
                        let display =
                            DisplayRequest::new(languages, theme, &render_config.language)
                                .with_cwd(Some(&repo_root_owned))
                                .with_pins(scope_owned.pins.as_ref())
                                .with_venv(scope_owned.venv.as_ref());
                        display_info(&display, Versions::Probe).unwrap_or_default()
                    },
                );
                guard.finish(());
            });
        });
        (job, started)
    }

    /// Whether a live watch reports changes to the git repository at
    /// `repo_root`, so its detection is current until one does. It is not in
    /// a repository the git gate excludes (`git` unlisted or under a
    /// `git.skip_paths` entry), with `agent.live_updates` off, or without a
    /// live watch ([`Watch::Unwatched`]: the watcher is disabled or failed to
    /// start, the watch could not be armed, or no shell is registered
    /// there). A handler with no watcher slot takes a repository as watched.
    fn is_watched(&self, repo_root: &Path, config: &Config) -> bool {
        config.agent.live_updates
            && config.git_enabled_for(repo_root)
            && !matches!(
                watch_state(self.watcher.as_ref(), repo_root, config),
                Watch::Unwatched
            )
    }

    /// Start a background re-detection when `cached`, which a request is
    /// about to serve for `project`, is older than
    /// [`LANGUAGE_REFRESH_INTERVAL`] and no watch covers the project. The job
    /// publishes for `project`, whose entries stay as old as `cached` until
    /// then ([`CachedDetection::watched`]). Never awaited.
    fn revalidate_stale_hit(&self, project: Project<'_>, cached: &Detection) {
        if !project.watched
            && cached
                .age()
                .is_some_and(|age| age >= LANGUAGE_REFRESH_INTERVAL)
        {
            drop(self.language_detection_job(project));
        }
    }

    /// Detect the languages of `project` off the request path, one job per
    /// root, and publish them for each project path that asked meanwhile
    /// ([`AskedFrom`]).
    fn language_detection_job(&self, project: Project<'_>) -> Arc<LanguageJob> {
        let language_cache = self.language_cache.clone();
        let git_cache = Arc::clone(&self.git_cache);
        let render = self.render.clone();
        let repo_root_owned = project.root.to_path_buf();
        let watched = project.watched;
        let job_asked_from = Arc::clone(&self.asked_from);
        let mut asked_from = self.asked_from.lock_or_recover();
        asked_from
            .entry(project.root.to_path_buf())
            .or_default()
            .insert(project.cache_path.to_path_buf());
        // Fallback if the job panics before finishing: a detection the cache
        // never holds, so publishing it writes nothing.
        let job = self.in_flight.get_or_start(
            repo_root_owned.clone(),
            Detection::default(),
            move |guard| {
                Self::spawn_language_detection_job(
                    repo_root_owned,
                    watched,
                    job_asked_from,
                    language_cache,
                    git_cache,
                    render,
                    guard,
                );
            },
        );
        drop(asked_from);
        job
    }

    fn spawn_language_detection_job(
        repo_root: PathBuf,
        watched: bool,
        asked_from: Arc<AskedFrom>,
        language_cache: DetectionCache,
        git_cache: Arc<GitStatusCache>,
        render: RenderDeps,
        guard: LanguageJobGuard,
    ) {
        let job = move || {
            // The signature is taken before the walk, as a refresh does.
            let signature = git_cache
                .get_any(&repo_root)
                .map(|status| crate::agent::events::git_status_signature(&status));
            let detected = language_cache.detect_and_store(&repo_root, signature, || {
                // The render config: a config reload adopts its config there
                // before it restarts the detections, and the manager stores
                // it only after the reload.
                let detection_mode = render
                    .instant_cache
                    .render_config(render.config_manager.get())
                    .language
                    .detection_mode;
                crate::language::detector::Detector::detect_directory_bounded(
                    &repo_root,
                    detection_mode,
                )
            });
            let cache_paths = {
                let mut asked = asked_from.lock_or_recover();
                guard.finish(detected.clone());
                asked.remove(&repo_root).unwrap_or_default()
            };
            for cache_path in &cache_paths {
                let project = Project {
                    root: &repo_root,
                    cache_path,
                    watched,
                };
                Self::publish_language_status(&render, &language_cache, project, &detected);
            }
        };

        spawn_detached(job);
    }

    /// Write the instant-prompt cache of `project`, for every reader
    /// recorded there, and repaint live
    /// shells when the detected languages change the rendered output.
    /// `language_cache` holds `detected` for the project; a detection stored
    /// after it is published instead ([`CachedDetection`]).
    fn publish_language_status(
        deps: &RenderDeps,
        language_cache: &DetectionCache,
        project: Project<'_>,
        detected: &Detection,
    ) {
        // No request context, so prev_bg is None.
        Self::publish_languages(
            deps,
            project.cache_path,
            None,
            LanguageReaders::Recorded,
            project.cached(detected, language_cache),
            &deps.config_manager.get(),
            |render_config, theme, languages, venv| {
                let language = &render_config.language;
                background_display_info(languages, theme, language, project.root, venv)
            },
        );
    }

    /// Write the language entries `render` computes from `cached` into the
    /// instant cache for `cache_path` (and `prev_bg`), in the scope of each
    /// of `readers`, and repaint live
    /// shells there on change. They render with the inputs current at write
    /// time, the latest config reload's config included, else `config`, and
    /// `render` computes them for those inputs, from the detection the
    /// detection cache holds; see
    /// [`InstantPromptCache::publish_language`](crate::cache::InstantPromptCache::publish_language).
    fn publish_languages(
        deps: &RenderDeps,
        cache_path: &Path,
        prev_bg: Option<&str>,
        readers: LanguageReaders<'_>,
        cached: CachedDetection<'_>,
        config: &Config,
        render: impl FnMut(
            &Config,
            &ThemeConfig,
            &[DetectedLanguage],
            Option<&Path>,
        ) -> Vec<LanguageInfo>,
    ) {
        let result = deps.instant_cache.publish_language(
            cache_path,
            &[prev_bg],
            readers,
            cached,
            config,
            &deps.theme_manager,
            &deps.palette_cache,
            render,
        );
        notify_if_changed(deps, cache_path, result, "language");
    }
}

/// Time left until `deadline`, zero once it has passed.
fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::InstantPromptCache;
    use crate::config::Config;
    use crate::config::manager::ConfigManager;
    use crate::ipc::ClientDirectory;
    use crate::ipc::fixtures::render_deps;
    use crate::language::DetectedLanguage;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::SystemTime;

    fn make_handler() -> (LanguageHandler, Arc<ClientDirectory>) {
        make_handler_with(InstantPromptCache::new_for_test(), Config::default())
    }

    fn make_handler_with(
        instant_cache: InstantPromptCache,
        config: Config,
    ) -> (LanguageHandler, Arc<ClientDirectory>) {
        let config_manager = Arc::new(ConfigManager::from_config(config).expect("config"));
        let render = RenderDeps {
            instant_cache: Arc::new(instant_cache),
            ..render_deps(config_manager)
        };
        let registry = Arc::clone(&render.client_registry);
        (
            LanguageHandler::new(
                render,
                DetectionCache::new(),
                Arc::new(GitStatusCache::new()),
            ),
            registry,
        )
    }

    /// The repository at `root`, watched.
    const fn watched(root: &Path) -> Project<'_> {
        Project {
            root,
            cache_path: root,
            watched: true,
        }
    }

    /// Run a synchronous detection request for `repo_root`, forwarding `venv`.
    fn detect(
        handler: &LanguageHandler,
        repo_root: &Path,
        venv: Option<&Path>,
    ) -> Result<Response, HandlerError> {
        let path = crate::security::SafePath::new(repo_root.to_str().expect("utf8 path"))
            .expect("safe path");
        let forwarded = venv.map(|v| v.to_str().expect("utf8 path"));
        handler.detect(&path, false, None, forwarded)
    }

    /// `language` missing from `ui.enabled_segments` skips detection.
    #[test]
    fn unlisted_language_segment_skips_detection() {
        let mut config = Config::default();
        config
            .ui
            .enabled_segments
            .retain(|segment| segment != "language");
        let (handler, _registry) = make_handler_with(InstantPromptCache::new_for_test(), config);
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        std::fs::write(
            temp_dir.path().join("Cargo.toml"),
            "[package]\nname = \"x\"\n",
        )
        .expect("marker file");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonical root");

        let response = detect(&handler, &root, None).expect("detect answers");

        assert!(
            matches!(response, Response::Language { ref languages } if languages.is_empty()),
            "{response:?}"
        );
    }

    /// Whether the position-free ANSI entry the shell forwarding `reader`
    /// reads under `cache_dir` holds `version`.
    fn entry_holds(cache_dir: &Path, reader: Option<&Path>, version: &str) -> bool {
        let scope =
            crate::cache::instant_prompt::LangScope::of(reader.and_then(|venv| venv.to_str()));
        let name = if scope.label().is_empty() {
            ".lang.none.ansi".to_owned()
        } else {
            format!(".lang.none-{}.ansi", scope.label())
        };
        std::fs::read_dir(cache_dir)
            .expect("read cache dir")
            .flatten()
            .any(|file| {
                file.file_name().to_string_lossy().ends_with(&name)
                    && std::fs::read_to_string(file.path())
                        .is_ok_and(|content| content.contains(version))
            })
    }

    /// Two shells with different virtualenvs and one with none share a
    /// project: each request publishes entries only its own shell reads, a
    /// later request from another shell leaves them alone, and a background
    /// write renders each shell's entries with that shell's virtualenv.
    #[test]
    fn each_forwarded_virtualenv_gets_its_own_entries() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            Config::default(),
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let repo_root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");
        let venv = |dir: PathBuf, version: &str| {
            std::fs::create_dir_all(&dir).expect("venv dir");
            std::fs::write(
                dir.join("pyvenv.cfg"),
                format!("home = /x\nversion = {version}\n"),
            )
            .expect("pyvenv.cfg");
            dir
        };
        let first = venv(temp_dir.path().join("first"), "3.9.9");
        let second = venv(temp_dir.path().join("second"), "3.10.10");
        venv(repo_root.join(".venv"), "3.8.8");
        handler.language_cache.set(
            &repo_root,
            vec![DetectedLanguage {
                name: "python".to_owned(),
                confidence: 1.0,
                file_count: 1,
                total_bytes: 6,
            }],
        );
        let holds =
            |reader: Option<&Path>, version: &str| entry_holds(cache_dir.path(), reader, version);

        detect(&handler, &repo_root, Some(&first)).expect("first shell");
        assert!(holds(Some(&first), "3.9.9"));
        assert!(
            !holds(None, "3.9.9") && !holds(Some(&second), "3.9.9"),
            "the first shell's version must not reach another shell's entries"
        );

        detect(&handler, &repo_root, Some(&second)).expect("second shell");
        detect(&handler, &repo_root, None).expect("shell without a virtualenv");
        assert!(holds(Some(&first), "3.9.9"), "replaced by a later request");
        assert!(holds(Some(&second), "3.10.10"));
        assert!(holds(None, "3.8.8"), "the project venv is the fallback");

        // A re-detection has no request behind it: it renders every reader.
        venv(first.clone(), "3.9.10");
        let detected = handler
            .language_cache
            .detection(&repo_root)
            .expect("cached detection");
        LanguageHandler::publish_language_status(
            &handler.render,
            &handler.language_cache,
            watched(&repo_root),
            &detected,
        );
        assert!(holds(Some(&first), "3.9.10"), "not rendered again");
        assert!(holds(Some(&second), "3.10.10"));
        assert!(holds(None, "3.8.8"));
    }

    /// A forwarded path that is no virtualenv falls back to the project's.
    #[cfg(unix)]
    #[test]
    fn request_without_usable_virtual_env_uses_the_project_venv() {
        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        std::fs::write(repo_dir.join("pyproject.toml"), "[project]\nname=\"x\"\n")
            .expect("pyproject");
        std::fs::write(repo_dir.join("m.py"), "p = 1\n").expect("py file");
        let repo_root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");
        let ext_venv = temp_dir.path().join("extvenv");
        std::fs::create_dir_all(&ext_venv).expect("venv dir");
        std::fs::write(ext_venv.join("pyvenv.cfg"), "home = /x\nversion = 3.9.9\n")
            .expect("pyvenv.cfg");
        let project_venv = repo_root.join(".venv");
        std::fs::create_dir_all(&project_venv).expect("project venv dir");
        std::fs::write(
            project_venv.join("pyvenv.cfg"),
            "home = /x\nversion = 3.8.8\n",
        )
        .expect("project pyvenv.cfg");
        let not_a_venv = temp_dir.path().join("plain");
        std::fs::create_dir_all(&not_a_venv).expect("plain dir");

        handler.language_cache.set(
            &repo_root,
            vec![DetectedLanguage {
                name: "python".to_owned(),
                confidence: 1.0,
                file_count: 1,
                total_bytes: 6,
            }],
        );

        for follow_up in [None, Some(not_a_venv.as_path())] {
            let activated =
                detect(&handler, &repo_root, Some(&ext_venv)).expect("request with venv");
            assert_eq!(python_version(&activated).as_deref(), Some("3.9.9"));
            let fallback =
                detect(&handler, &repo_root, follow_up).expect("request without usable venv");
            assert_eq!(
                python_version(&fallback).as_deref(),
                Some("3.8.8"),
                "a request without a usable virtual_env must not keep the last one"
            );
        }
    }

    /// Python version a `LanguageDetect` response reports, if any.
    #[cfg(unix)]
    fn python_version(response: &Response) -> Option<String> {
        let Response::Language { languages } = response else {
            return None;
        };
        languages
            .iter()
            .find(|lang| lang.name == "python")
            .and_then(|lang| lang.version.clone())
    }

    /// Write an executable `<venv>/bin/python` that records each run in `log`.
    #[cfg(unix)]
    fn write_logging_python(venv: &Path, log: &Path, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        let python = crate::language::venv::venv_python_binary(venv);
        std::fs::create_dir_all(python.parent().expect("bin dir")).expect("bin dir");
        std::fs::write(
            &python,
            format!(
                "#!/bin/sh\necho x >> '{}'\necho 'Python {version}'\n",
                log.display()
            ),
        )
        .expect("python script");
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755))
            .expect("chmod python");
    }

    /// The project `.venv` interpreter never runs; a forwarded venv's does.
    #[cfg(unix)]
    #[test]
    fn only_a_forwarded_venv_interpreter_is_probed() {
        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let repo_root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");
        let project_log = temp_dir.path().join("project.log");
        write_logging_python(&repo_root.join(".venv"), &project_log, "3.11.9");
        let forwarded = temp_dir.path().join("activated");
        let forwarded_log = temp_dir.path().join("forwarded.log");
        write_logging_python(&forwarded, &forwarded_log, "3.8.2");
        handler.language_cache.set(
            &repo_root,
            vec![DetectedLanguage {
                name: "python".to_owned(),
                confidence: 1.0,
                file_count: 1,
                total_bytes: 6,
            }],
        );

        let response = detect(&handler, &repo_root, None).expect("request without venv");
        assert_eq!(python_version(&response), None);
        assert!(
            !project_log.exists(),
            "the project interpreter must not run"
        );

        let forwarded_response =
            detect(&handler, &repo_root, Some(&forwarded)).expect("request with forwarded venv");
        assert_eq!(
            python_version(&forwarded_response).as_deref(),
            Some("3.8.2")
        );
        assert!(
            forwarded_log.exists(),
            "the forwarded interpreter is probed"
        );
        assert!(
            !project_log.exists(),
            "the project interpreter must not run"
        );
    }

    /// A request made after a version file changed does not join the probe
    /// still running for the old one, whose result it would not find.
    #[cfg(unix)]
    #[test]
    fn a_probe_for_changed_version_files_does_not_join_the_running_one() {
        use std::os::unix::fs::PermissionsExt;

        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonical root");
        // A forwarded interpreter that answers only once `release` exists.
        let forwarded = root.join("activated");
        let python = crate::language::venv::venv_python_binary(&forwarded);
        let release = root.join("release");
        std::fs::create_dir_all(python.parent().expect("bin dir")).expect("bin dir");
        std::fs::write(
            &python,
            format!(
                "#!/bin/sh\nwhile [ ! -e '{}' ]; do sleep 0.05; done\necho 'Python 3.7.4'\n",
                release.display()
            ),
        )
        .expect("python");
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755))
            .expect("chmod python");
        let detected = handler
            .language_cache
            .detect_and_store(&root, None, || languages(&["python"]));
        let start = || {
            let scope = VersionScope {
                pins: Some(VersionPins::read(&root)),
                venv: Some(PythonVenv::Forwarded(forwarded.clone())),
                forwarded: forwarded.to_str().map(str::to_owned),
            };
            handler.version_probe_job(watched(&root), &detected, &scope, None)
        };

        let (old, old_started) = start();
        let (_, same_started) = start();
        std::fs::write(root.join(".python-version"), "3.12.2\n").expect("pin");
        let (new, new_started) = start();
        std::fs::write(&release, "").expect("release the probes");

        assert!(old_started);
        assert!(!same_started, "control: nothing changed, so it joins");
        assert!(new_started);
        for probe in [old, new] {
            probe
                .wait_timeout(Duration::from_secs(30))
                .expect("the probe finishes");
        }
    }

    /// Stands in for node's version command: prints its last word.
    #[cfg(unix)]
    struct FixedNode(&'static [&'static str]);

    #[cfg(unix)]
    impl crate::language::version::VersionSource for FixedNode {
        fn language_name(&self) -> &'static str {
            "node"
        }

        fn version_command(&self) -> &[&str] {
            self.0
        }

        fn parse_version(&self, output: &str) -> Option<String> {
            Some(output.trim().to_owned())
        }
    }

    /// Cache `command`'s output as node's version under the version files
    /// `root` has now, as a probe run with them does.
    #[cfg(unix)]
    fn cache_node_version(root: &Path, command: &'static [&'static str]) {
        let pins = VersionPins::read(root);
        let cached = crate::language::version::lookup_version_at(
            &FixedNode(command),
            Some(&pins),
            crate::language::version::ProbePolicy::Spawn,
        );
        assert!(matches!(cached, Ok(Some(_))), "{cached:?}");
    }

    /// A request waits on another request's slow probe while a version file
    /// is edited. The job publishes the new version; the request must not
    /// then publish the one cached for the files it read when it arrived.
    #[cfg(unix)]
    #[test]
    fn a_request_that_waited_through_a_version_file_edit_publishes_the_new_version() {
        use std::os::unix::fs::PermissionsExt;

        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            Config::default(),
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let root = std::fs::canonicalize(&repo_dir).expect("canonical root");
        // Python comes from a forwarded interpreter that answers only once
        // `release` exists, which holds the probe job open.
        let forwarded = temp_dir.path().join("activated");
        let python = crate::language::venv::venv_python_binary(&forwarded);
        let release = temp_dir.path().join("release");
        std::fs::create_dir_all(python.parent().expect("bin dir")).expect("bin dir");
        std::fs::write(
            &python,
            format!(
                "#!/bin/sh\nwhile [ ! -e '{}' ]; do sleep 0.05; done\necho 'Python 3.7.4'\n",
                release.display()
            ),
        )
        .expect("python");
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755))
            .expect("chmod python");
        std::fs::write(root.join(".nvmrc"), "1\n").expect("pin");
        cache_node_version(&root, &["echo", "1.0.0"]);
        handler
            .language_cache
            .detect_and_store(&root, None, || languages(&["python", "node"]));
        let node_version = |response: &Response| {
            let Response::Language { languages } = response else {
                return None;
            };
            languages
                .iter()
                .find(|lang| lang.name == "node")
                .and_then(|lang| lang.version.clone())
        };

        let (starter, joiner) = std::thread::scope(|scope| {
            let request = || detect(&handler, &root, Some(&forwarded)).expect("in budget");
            let starter = scope.spawn(request);
            let joiner = scope.spawn(request);
            // Both requests have read the version files and wait on the probe.
            std::thread::sleep(Duration::from_millis(500));
            std::fs::write(root.join(".nvmrc"), "2.0.0\n").expect("edit the pin");
            cache_node_version(&root, &["echo", "2.0.0"]);
            std::fs::write(&release, "").expect("release the probe");
            (
                starter.join().expect("starter"),
                joiner.join().expect("joiner"),
            )
        });

        assert!(
            !entry_holds(cache_dir.path(), Some(&forwarded), "1.0.0"),
            "the version cached for the old files must not be published over the new one"
        );
        assert!(entry_holds(cache_dir.path(), Some(&forwarded), "2.0.0"));
        assert_eq!(node_version(&starter).as_deref(), Some("2.0.0"));
        assert_eq!(node_version(&joiner).as_deref(), Some("2.0.0"));
    }

    /// A version probe that outlasts the request budget does not hold the
    /// request: it fails within the budget, and the probe publishes its result
    /// (instant cache written, shells rung) when it lands.
    #[cfg(unix)]
    #[test]
    fn slow_version_probe_is_published_after_the_request_gives_up() {
        use std::os::unix::fs::PermissionsExt;

        let mut config = Config::default();
        config.agent.timeout_seconds =
            crate::config::types::AgentTimeout::new(1).expect("1 s timeout");
        let (base, _registry) = make_handler_with(InstantPromptCache::new_for_test(), config);
        let (handler, rings) = with_counting_rings(&base);

        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let repo_root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");
        // A forwarded venv without a version in pyvenv.cfg: only its
        // interpreter can answer, and it takes 2 s.
        let forwarded = temp_dir.path().join("activated");
        let python = crate::language::venv::venv_python_binary(&forwarded);
        std::fs::create_dir_all(python.parent().expect("bin dir")).expect("bin dir");
        std::fs::write(&python, "#!/bin/sh\nsleep 2\necho 'Python 3.7.4'\n").expect("python");
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755))
            .expect("chmod python");
        handler.language_cache.set(
            &repo_root,
            vec![DetectedLanguage {
                name: "python".to_owned(),
                confidence: 1.0,
                file_count: 1,
                total_bytes: 6,
            }],
        );
        let notified_before = rings.load(Ordering::SeqCst);

        let started = std::time::Instant::now();
        let result = detect(&handler, &repo_root, Some(&forwarded));
        let elapsed = started.elapsed();
        assert!(
            matches!(result, Err(HandlerError::TimedOut(_))),
            "a cold probe past the budget must time out, got {result:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1800),
            "the request waited {elapsed:?} on a 2 s probe with a 1 s budget"
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while rings.load(Ordering::SeqCst) == notified_before
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            rings.load(Ordering::SeqCst) > notified_before,
            "the probe's result must be published and rung"
        );

        let warm_start = std::time::Instant::now();
        let response = detect(&handler, &repo_root, Some(&forwarded)).expect("warm request");
        assert_eq!(python_version(&response).as_deref(), Some("3.7.4"));
        assert!(
            warm_start.elapsed() < Duration::from_millis(500),
            "a warm request must not probe again"
        );
    }

    /// While a config reload runs, the manager still returns the old config
    /// but the instant cache renders with the reload's. A request in that
    /// window answers with the manager's settings and publishes entries
    /// computed again for the reload's: here the reload narrows the language
    /// list, so the reply names Rust and the published entries do not.
    #[test]
    fn request_during_a_config_reload_publishes_entries_for_the_reloaded_config() {
        let mut before = Config::default();
        // Cached data only: no version probe runs.
        before.language.show_versions = false;
        let mut after = before.clone();
        after.language.enabled_languages = vec!["python".to_owned()];
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            before,
        );
        handler.render.instant_cache.adopt_render_config(&after);
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let repo_root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");
        let detected = |name: &str| DetectedLanguage {
            name: name.to_owned(),
            confidence: 1.0,
            file_count: 1,
            total_bytes: 128,
        };
        handler
            .language_cache
            .set(&repo_root, vec![detected("rust"), detected("python")]);

        let Response::Language { languages: replied } =
            detect(&handler, &repo_root, None).expect("request")
        else {
            panic!("expected a language response");
        };
        assert!(
            replied.iter().any(|language| language.name == "rust"),
            "control: the reply uses the manager's config: {replied:?}"
        );

        let theme = handler.render.theme_manager.get();
        let palette = handler.render.palette_cache.get();
        let rewrite = |languages: &[LanguageInfo]| {
            handler
                .render
                .instant_cache
                .write_language_variants(&repo_root, languages, &after, &theme, None, &palette)
                .expect("write language cache")
        };
        let narrowed: Vec<LanguageInfo> = replied
            .iter()
            .filter(|language| language.name == "python")
            .cloned()
            .collect();
        assert!(
            !rewrite(&narrowed),
            "the published entries must be computed for the reloaded config"
        );
        assert!(
            rewrite(&replied),
            "control: the two entry lists render differently"
        );
    }

    /// A synchronous request repaints other live shells only on change.
    #[cfg(unix)]
    #[test]
    fn handle_language_detection_notifies_only_on_content_change() {
        let (base, _registry) = make_handler();
        let (handler, rings) = with_counting_rings(&base);
        // Unique temp path so the first write is always a change.
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        // The cache key must match the canonicalized root.
        let repo_root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");

        handler.language_cache.set(
            &repo_root,
            vec![DetectedLanguage {
                name: "rust".to_owned(),
                confidence: 1.0,
                file_count: 3,
                total_bytes: 512,
            }],
        );

        detect(&handler, &repo_root, None).expect("first request");
        assert_eq!(
            rings.load(Ordering::SeqCst),
            1,
            "a synchronous request that changes the cached output should repaint live shells"
        );

        detect(&handler, &repo_root, None).expect("second request");
        assert_eq!(
            rings.load(Ordering::SeqCst),
            1,
            "an unchanged refresh must not wake terminals"
        );
    }

    /// `handler` ringing a counted doorbell for one live client in every repo.
    #[cfg(unix)]
    fn with_counting_rings(handler: &LanguageHandler) -> (LanguageHandler, Arc<AtomicU64>) {
        let (registry, rings) = ClientDirectory::counting_rings();
        let render = RenderDeps {
            client_registry: registry.shared(),
            ..handler.render.clone()
        };
        (
            LanguageHandler::new(
                render,
                handler.language_cache.clone(),
                Arc::clone(&handler.git_cache),
            ),
            rings,
        )
    }

    /// Seed an empty cache entry for `root`, aged past the refresh interval.
    fn seed_stale_empty_entry(handler: &LanguageHandler, root: &Path) {
        handler.language_cache.set(root, Vec::new());
        handler.language_cache.age_entry_for_test(
            root,
            LANGUAGE_REFRESH_INTERVAL.saturating_add(Duration::from_secs(1)),
        );
    }

    fn write_rust_project(dir: &Path) {
        std::fs::create_dir_all(dir.join("src")).expect("src dir");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .expect("Cargo.toml");
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").expect("main.rs");
    }

    /// A stale non-git cache hit is served immediately and re-detects in the background.
    #[test]
    fn stale_non_git_hit_triggers_background_redetection() {
        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        write_rust_project(&root);
        seed_stale_empty_entry(&handler, &root);

        let response = detect(&handler, &root, None).expect("stale hit request");
        assert!(
            matches!(&response, Response::Language { languages } if languages.is_empty()),
            "a cache hit must be served immediately from the stale entry: {response:?}"
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let detected_rust = loop {
            let found = handler
                .language_cache
                .get(&root)
                .is_some_and(|langs| langs.iter().any(|l| l.name == "rust"));
            if found || std::time::Instant::now() >= deadline {
                break found;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            detected_rust,
            "stale non-git hit must re-detect in the background"
        );
    }

    /// A cold request records the signature of the status it saw, so the first
    /// status refresh after the interval finds the fresh result not due
    /// instead of walking the unchanged tree a second time.
    #[test]
    fn cold_detection_records_the_cached_status_signature() {
        assert_cold_detection_records_signature(None);
    }

    /// A quiet repository's status outlives the cache TTL between scans; its
    /// signature is recorded all the same.
    #[test]
    fn cold_detection_records_the_signature_of_a_status_past_its_ttl() {
        assert_cold_detection_records_signature(Some(Duration::from_mins(2)));
    }

    /// A cold request in a repository whose cached status had its last full
    /// scan `status_age` ago stores that status's signature.
    fn assert_cold_detection_records_signature(status_age: Option<Duration>) {
        use crate::git::{RepositoryState, RepositoryStatus};
        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        std::fs::create_dir_all(root.join(".git")).expect("git dir");
        write_rust_project(&root);
        let status = RepositoryStatus {
            branch: "main".to_owned(),
            ahead: 0,
            behind: 0,
            ahead_capped: false,
            behind_capped: false,
            staged: 0,
            unstaged: 1,
            untracked: 2,
            conflicts: 0,
            state: RepositoryState::Clean,
            stash_count: 0,
            detached: false,
            stale_error: false,
            rebase_progress: None,
        };
        let signature = crate::agent::events::git_status_signature(&status);
        handler
            .git_cache
            .set_canonical(&root, status, std::collections::HashMap::new());
        if let Some(age) = status_age {
            handler.git_cache.age_entry_for_test(&root, age, age);
            assert!(
                handler.git_cache.get_canonical(&root).is_none(),
                "the status must be past the TTL for this case to mean anything"
            );
        }

        detect(&handler, &root, None).expect("cold request");

        let due = |candidate| {
            handler
                .language_cache
                .should_refresh(&root, candidate, Duration::ZERO, true)
        };
        assert!(
            !due(signature),
            "the walk's own status must not be due again"
        );
        assert!(
            due(signature.wrapping_add(1)),
            "a changed status must still be due"
        );
    }

    /// A stale hit in a git repository under `git.skip_paths` is unwatched, so it
    /// re-detects in the background like a non-git directory.
    #[test]
    fn skipped_git_repository_revalidates_after_refresh_interval() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let root = std::fs::canonicalize(&repo_dir).expect("canonicalize");
        let mut config = Config::default();
        config.git.skip_paths = vec![root.to_string_lossy().into_owned()];
        let (handler, _registry) = make_handler_with(InstantPromptCache::new_for_test(), config);
        write_rust_project(&root);
        seed_stale_empty_entry(&handler, &root);

        detect(&handler, &root, None).expect("stale hit request");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let detected_rust = loop {
            let found = handler
                .language_cache
                .get(&root)
                .is_some_and(|langs| langs.iter().any(|l| l.name == "rust"));
            if found || std::time::Instant::now() >= deadline {
                break found;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            detected_rust,
            "a stale hit in a skipped git repository must re-detect in the background"
        );
    }

    /// With `agent.live_updates` off no watcher covers a git repository, so a
    /// stale hit re-detects in the background like a non-git directory.
    #[test]
    fn git_repository_revalidates_when_live_updates_are_off() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let root = std::fs::canonicalize(&repo_dir).expect("canonicalize");
        let mut config = Config::default();
        config.agent.live_updates = false;
        let (handler, _registry) = make_handler_with(InstantPromptCache::new_for_test(), config);
        write_rust_project(&root);
        seed_stale_empty_entry(&handler, &root);

        detect(&handler, &root, None).expect("stale hit request");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let detected_rust = loop {
            let found = handler
                .language_cache
                .get(&root)
                .is_some_and(|langs| langs.iter().any(|l| l.name == "rust"));
            if found || std::time::Instant::now() >= deadline {
                break found;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            detected_rust,
            "a stale hit with live updates off must re-detect in the background"
        );
    }

    /// Whether `root`'s cached detection comes to list `rust` within 5 s.
    fn comes_to_detect_rust(handler: &LanguageHandler, root: &Path) -> bool {
        let started = std::time::Instant::now();
        loop {
            let found = handler
                .language_cache
                .get(root)
                .is_some_and(|langs| langs.iter().any(|l| l.name == "rust"));
            if found || started.elapsed() >= Duration::from_secs(5) {
                break found;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A Rust project in a directory holding `.git`, and a default-config
    /// handler whose watcher slot is `slot`.
    fn unwatched_repo(slot: WatcherSlot) -> (tempfile::TempDir, PathBuf, LanguageHandler) {
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let root = std::fs::canonicalize(&repo_dir).expect("canonicalize");
        write_rust_project(&root);
        let (handler, _registry) = make_handler();
        (temp_dir, root, handler.with_watcher(slot))
    }

    /// Live updates are on, but no watcher runs (it failed to start, or
    /// `GPY_DISABLE_WATCHER`): a stale hit re-detects in the background.
    #[test]
    fn git_repository_revalidates_when_nothing_watches_it() {
        let (_temp, root, handler) = unwatched_repo(Arc::new(Mutex::new(None)));
        seed_stale_empty_entry(&handler, &root);

        detect(&handler, &root, None).expect("stale hit request");

        assert!(
            comes_to_detect_rust(&handler, &root),
            "a stale hit in a repository nothing watches must re-detect"
        );
    }

    /// A repository with a live watch is left to the watcher: a stale hit
    /// must not walk it on every request.
    #[test]
    fn watched_git_repository_starts_no_detection_on_a_stale_hit() {
        use crate::watcher::multi_repo::MultiRepoWatcher;
        use crate::watcher::{DebouncedEvent, WatcherConfig};

        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(&repo_dir).expect("repo dir");
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo_dir)
            .status()
            .expect("run git init");
        assert!(init.success(), "git init failed");
        let root = std::fs::canonicalize(&repo_dir).expect("canonicalize");
        write_rust_project(&root);
        let watcher = Arc::new(
            MultiRepoWatcher::builder()
                .config(WatcherConfig::default())
                .callback(Box::new(|_event: DebouncedEvent| {}))
                .build()
                .expect("watcher"),
        );
        watcher
            .attach_client(std::process::id(), &root)
            .expect("attach");
        assert!(watcher.watched_since(&root).is_some(), "no live watch");
        let (unwired, _registry) = make_handler();
        let handler = unwired.with_watcher(Arc::new(Mutex::new(Some(watcher))));
        seed_stale_empty_entry(&handler, &root);

        detect(&handler, &root, None).expect("stale hit request");

        // Absence window, as in `stale_git_hit_does_not_trigger_redetection`.
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            handler
                .language_cache
                .get(&root)
                .is_some_and(|langs| langs.is_empty()),
            "a watched repository's entry must be left to the watcher"
        );
    }

    /// An entry younger than the refresh interval is served as it is, watched
    /// or not.
    #[test]
    fn fresh_entry_in_an_unwatched_repository_is_not_redetected() {
        let (_temp, root, handler) = unwatched_repo(Arc::new(Mutex::new(None)));
        handler.language_cache.set(&root, Vec::new());

        detect(&handler, &root, None).expect("fresh hit request");

        std::thread::sleep(Duration::from_millis(300));
        assert!(
            handler
                .language_cache
                .get(&root)
                .is_some_and(|langs| langs.is_empty()),
            "an entry younger than the refresh interval must not be re-detected"
        );
    }

    /// A stale git-root hit starts no detection job (the watcher covers it).
    #[test]
    fn stale_git_hit_does_not_trigger_redetection() {
        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let root = std::fs::canonicalize(&repo_dir).expect("canonicalize");
        write_rust_project(&root);
        seed_stale_empty_entry(&handler, &root);

        detect(&handler, &root, None).expect("stale hit request");

        // Absence window: a detection job started by the request above would
        // have replaced the empty entry by now.
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            handler
                .language_cache
                .get(&root)
                .is_some_and(|langs| langs.is_empty()),
            "a git root's entry must be left untouched by a stale hit"
        );
    }

    /// A non-git subdirectory reports its project's languages; the instant cache
    /// stays keyed by the request path.
    #[test]
    fn non_git_subdirectory_detects_at_marker_ancestor() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            Config::default(),
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        write_rust_project(&root);
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).expect("docs dir");
        std::fs::write(docs.join("README.md"), "# d\n").expect("README.md");

        let response = detect(&handler, &docs, None).expect("docs request");
        assert!(
            matches!(&response, Response::Language { languages }
                if languages.iter().any(|l| l.name == "rust")),
            "docs/ must report the project's rust: {response:?}"
        );
        assert!(
            handler.language_cache.get(&root).is_some(),
            "detection must be cached under the marker ancestor"
        );

        // Key ends `docs` after the escaped separator (`_s` for `/`, `_b` for `\`).
        let docs_marker = if cfg!(windows) {
            "_bdocs.lang"
        } else {
            "_sdocs.lang"
        };
        let docs_entry_rendered = std::fs::read_dir(cache_dir.path())
            .expect("read cache dir")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(docs_marker))
            .any(|entry| {
                std::fs::read_to_string(entry.path()).is_ok_and(|prompt| !prompt.is_empty())
            });
        assert!(
            docs_entry_rendered,
            "the instant cache must stay keyed by the request path"
        );
    }

    /// A stale non-git hit from a subdirectory re-detects in the background and
    /// publishes under that subdirectory's key, the one its shell reads.
    #[test]
    fn background_redetection_publishes_under_the_request_path() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            Config::default(),
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        write_rust_project(&root);
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).expect("docs dir");
        seed_stale_empty_entry(&handler, &root);

        detect(&handler, &docs, None).expect("stale hit request");

        let docs_marker = if cfg!(windows) {
            "_bdocs.lang"
        } else {
            "_sdocs.lang"
        };
        let docs_entry_rendered = || {
            std::fs::read_dir(cache_dir.path())
                .expect("read cache dir")
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().contains(docs_marker))
                .any(|entry| {
                    std::fs::read_to_string(entry.path()).is_ok_and(|prompt| !prompt.is_empty())
                })
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !docs_entry_rendered() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            docs_entry_rendered(),
            "the background job must publish under the subdirectory's key"
        );
    }

    /// A marker-less non-git subdirectory follows an ancestor marker appearing
    /// and disappearing once its cached root and detection go stale.
    #[test]
    fn non_git_subdirectory_follows_ancestor_marker_changes() {
        let (handler, _registry) = make_handler();
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let project = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        let docs = project.join("docs");
        std::fs::create_dir_all(&docs).expect("docs dir");
        std::fs::write(docs.join("README.md"), "# d\n").expect("README.md");
        let names = |response: Response| match response {
            Response::Language { languages } => languages
                .into_iter()
                .map(|lang| lang.name)
                .collect::<Vec<_>>(),
            other => panic!("unexpected response: {other:?}"),
        };
        let request = || detect(&handler, &docs, None).expect("docs request");
        let go_stale = || {
            crate::language::ProjectRoot::backdate_non_git_memo(&docs, LANGUAGE_REFRESH_INTERVAL);
            handler.language_cache.age_entry_for_test(
                &docs,
                LANGUAGE_REFRESH_INTERVAL.saturating_add(Duration::from_secs(1)),
            );
        };

        assert_eq!(names(request()), Vec::<String>::new());

        write_rust_project(&project);
        go_stale();
        assert_eq!(
            names(request()),
            ["rust"],
            "a new ancestor marker is honored"
        );

        std::fs::remove_file(project.join("Cargo.toml")).expect("remove marker");
        go_stale();
        assert_eq!(
            names(request()),
            Vec::<String>::new(),
            "a removed ancestor marker is dropped"
        );
    }

    /// Languages named `names`, as a detection finds them.
    fn languages(names: &[&str]) -> Vec<DetectedLanguage> {
        names
            .iter()
            .map(|name| DetectedLanguage {
                name: (*name).to_owned(),
                confidence: 1.0,
                file_count: 1,
                total_bytes: 128,
            })
            .collect()
    }

    /// The language files of `dir` in `cache_dir`: name after the key,
    /// content and mtime, sorted.
    fn language_files(cache_dir: &Path, dir: &Path) -> Vec<(String, String, SystemTime)> {
        let prefix = format!("{}.lang", InstantPromptCache::cache_key(dir));
        let mut files: Vec<_> = std::fs::read_dir(cache_dir)
            .expect("read cache dir")
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let rest = name.strip_prefix(&prefix)?.to_owned();
                let content = std::fs::read_to_string(entry.path()).expect("cache file");
                let modified = entry.metadata().and_then(|meta| meta.modified());
                Some((rest, content, modified.expect("mtime")))
            })
            .collect();
        files.sort();
        assert!(!files.is_empty(), "nothing published for {}", dir.display());
        files
    }

    /// Age of a detection that is reused, not run again.
    const REUSED_AGE: Duration = Duration::from_secs(20);

    /// Whether the language files of `dir` are stamped with a time nearer to
    /// [`REUSED_AGE`] ago (`true`) than to the present; all alike.
    fn entries_look_reused(cache_dir: &Path, dir: &Path) -> bool {
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(10))
            .expect("seconds ago are representable");
        let files = language_files(cache_dir, dir);
        let reused = files
            .iter()
            .filter(|(_, _, modified)| *modified < cutoff)
            .count();
        assert!(
            reused == 0 || reused == files.len(),
            "mixed ages: {files:?}"
        );
        reused > 0
    }

    /// A default config that probes no versions.
    fn versionless() -> Config {
        let mut config = Config::default();
        config.language.show_versions = false;
        config
    }

    /// #348: where no watch vouches for a detection, publishing it again must
    /// not make it look newer, or the shell trusts it for another TTL on top
    /// of its age. With a watch it is current however old it is.
    #[test]
    fn a_request_publishes_an_unwatched_detection_as_old_as_it_is() {
        let nothing_watches = || -> WatcherSlot { Arc::new(Mutex::new(None)) };
        let mut live_updates_off = versionless();
        live_updates_off.agent.live_updates = false;
        let mut git_off = versionless();
        git_off.ui.enabled_segments.retain(|name| name != "git");
        let cases = [
            ("outside git", false, versionless(), None, true),
            (
                "no watcher",
                true,
                versionless(),
                Some(nothing_watches()),
                true,
            ),
            ("live updates off", true, live_updates_off, None, true),
            ("git excluded", true, git_off, None, true),
            ("watched", true, versionless(), None, false),
        ];
        for (case, in_git, config, slot, keeps_age) in cases {
            let cache_dir = tempfile::TempDir::new().expect("cache dir");
            let (mut handler, _registry) = make_handler_with(
                InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
                config,
            );
            if let Some(watcher) = slot {
                handler = handler.with_watcher(watcher);
            }
            let temp_dir = tempfile::TempDir::new().expect("temp dir");
            let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
            if in_git {
                std::fs::create_dir_all(root.join(".git")).expect("git dir");
            }
            handler.language_cache.set(&root, languages(&["rust"]));
            handler.language_cache.age_entry_for_test(&root, REUSED_AGE);

            for entries in ["new", "existing"] {
                detect(&handler, &root, None).expect("request");
                assert_eq!(
                    entries_look_reused(cache_dir.path(), &root),
                    keeps_age,
                    "{case}, {entries} entries"
                );
            }
        }
    }

    /// The version probe a request starts publishes the same reused
    /// detection, so it keeps its age too (#348).
    #[cfg(unix)]
    #[test]
    fn a_version_probe_publishes_an_unwatched_detection_as_old_as_it_is() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            Config::default(),
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        let forwarded = root.join("activated");
        let log = root.join("probe.log");
        write_logging_python(&forwarded, &log, "3.7.4");
        handler.language_cache.set(&root, languages(&["python"]));
        handler.language_cache.age_entry_for_test(&root, REUSED_AGE);

        let response = detect(&handler, &root, Some(&forwarded)).expect("request");

        assert_eq!(python_version(&response).as_deref(), Some("3.7.4"));
        assert!(log.exists(), "control: the probe job ran and published");
        assert!(entries_look_reused(cache_dir.path(), &root));
    }

    /// Outside git, shells in two directories of a project ask while one
    /// re-detection runs: it publishes for both, and once it has, neither a
    /// further request nor the stale entries it replaced start another.
    #[test]
    fn a_shared_redetection_publishes_for_every_directory_that_asked() {
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            versionless(),
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let root = std::fs::canonicalize(temp_dir.path()).expect("canonicalize");
        write_rust_project(&root);
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).expect("docs dir");
        handler.language_cache.set(&root, languages(&["python"]));
        handler.language_cache.age_entry_for_test(
            &root,
            LANGUAGE_REFRESH_INTERVAL.saturating_add(Duration::from_secs(1)),
        );
        // One blocking thread, held until both shells have asked: the job
        // they share starts after that, and `drain` returns after it.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .expect("runtime");
        let _entered = runtime.enter();
        let (release, held) = std::sync::mpsc::channel::<()>();
        runtime.spawn_blocking(move || held.recv());
        let drain = || {
            runtime
                .block_on(runtime.spawn_blocking(|| ()))
                .expect("the blocking thread is alive");
        };
        let shown = |dir: &Path| {
            language_files(cache_dir.path(), dir)
                .into_iter()
                .map(|(name, content, _)| (name, content))
                .collect::<Vec<_>>()
        };

        for dir in [&root, &docs] {
            detect(&handler, dir, None).expect("stale hit request");
            assert!(entries_look_reused(cache_dir.path(), dir));
        }
        let before = shown(&docs);
        drop(release);
        drain();

        assert_ne!(shown(&root), before, "control: the starter's directory");
        assert_eq!(shown(&docs), shown(&root), "the directory that joined");
        let redetected = handler
            .language_cache
            .detection(&root)
            .expect("cached detection");
        for dir in [&root, &docs] {
            assert!(!entries_look_reused(cache_dir.path(), dir));
            detect(&handler, dir, None).expect("request after the job");
        }
        drain();
        assert!(
            handler.language_cache.holds(&root, &redetected),
            "one stale detection must lead to one re-detection"
        );
    }

    /// A project holds a detection made under `markers` (Rust and a stray
    /// Python script), published; then a `language.detection_mode` reload to
    /// `hybrid` lands as `handle_config_reload` applies it to the caches the
    /// handler shares: it adopts its config, keeps the detection of the
    /// project a shell is in, and its re-detection (Rust only) is stored and
    /// published. `publish` then publishes the detection made before the
    /// reload, as a job that held it does late. The re-detection's entries
    /// must stay on disk (#230).
    fn assert_a_late_publish_leaves_the_redetection(
        publish: impl FnOnce(&LanguageHandler, &Path, &Detection),
    ) {
        let mut markers = Config::default();
        // Cached data only: no version probe runs.
        markers.language.show_versions = false;
        markers.language.detection_mode = crate::config::types::DetectionMode::Markers;
        let mut hybrid = markers.clone();
        hybrid.language.detection_mode = crate::config::types::DetectionMode::Hybrid;
        let cache_dir = tempfile::TempDir::new().expect("cache dir");
        let (handler, _registry) = make_handler_with(
            InstantPromptCache::new_in_dir(cache_dir.path().to_path_buf()).expect("cache"),
            markers,
        );
        let temp_dir = tempfile::TempDir::new().expect("temp dir");
        let repo_dir = temp_dir.path().join("repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("git dir");
        let root = std::fs::canonicalize(&repo_dir).expect("canonicalize repo root");
        let detect_and_publish = |names: &[&str]| {
            let detected = handler
                .language_cache
                .detect_and_store(&root, None, || languages(names));
            LanguageHandler::publish_language_status(
                &handler.render,
                &handler.language_cache,
                watched(&root),
                &detected,
            );
            detected
        };
        let held = detect_and_publish(&["rust", "python"]);
        handler.render.instant_cache.adopt_render_config(&hybrid);
        handler
            .language_cache
            .restart_detections(|path| path == root.as_path());
        let redetected = detect_and_publish(&["rust"]);

        publish(&handler, &root, &held);

        let theme = handler.render.theme_manager.get();
        let palette = handler.render.palette_cache.get();
        let holds = |detection: &Detection| {
            let entries = background_display_info(
                &detection.languages,
                &theme,
                &hybrid.language,
                &root,
                None,
            );
            !handler
                .render
                .instant_cache
                .write_language_variants(&root, &entries, &hybrid, &theme, None, &palette)
                .expect("write language cache")
        };
        assert!(
            holds(&redetected),
            "the re-detection's entries must stay on disk"
        );
        assert!(
            !holds(&held),
            "control: the two detections render differently"
        );
    }

    /// A detection job that stored its result before the reload publishes it
    /// after the re-detection did.
    #[test]
    fn a_detection_job_publishing_after_a_mode_reload_leaves_the_redetection() {
        assert_a_late_publish_leaves_the_redetection(|handler, root, held| {
            LanguageHandler::publish_language_status(
                &handler.render,
                &handler.language_cache,
                watched(root),
                held,
            );
        });
    }

    /// A version probe a request started before the reload finishes after
    /// the re-detection published.
    #[test]
    fn a_version_probe_finishing_after_a_mode_reload_leaves_the_redetection() {
        assert_a_late_publish_leaves_the_redetection(|handler, root, held| {
            let (probe, started) =
                handler.version_probe_job(watched(root), held, &VersionScope::default(), None);
            assert!(started, "control: no other probe runs");
            probe
                .wait_timeout(Duration::from_secs(30))
                .expect("the probe finishes");
        });
    }

    /// A request that read its detection before the reload publishes after
    /// the re-detection did.
    #[test]
    fn a_request_publishing_after_a_mode_reload_leaves_the_redetection() {
        assert_a_late_publish_leaves_the_redetection(|handler, root, held| {
            let config = handler.render.config_manager.get();
            let scope = VersionScope::default();
            handler.publish_request_languages(watched(root), None, &config, held, &scope);
        });
    }
}
