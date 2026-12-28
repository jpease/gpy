//! Background agent process: IPC server, file watcher, clock and pruning
//! timers, and graceful shutdown, driven by one `tokio::select!` loop in
//! [`Agent::start_background`].
//!
//! Cross-subsystem coordination (git cache invalidation, repaint/reload
//! doorbells, watcher registration) lives here so git, watcher, config, and
//! theme modules never call each other directly.

pub mod events;
/// Agent lifecycle management (start/stop/status).
pub mod lifecycle;
pub mod oneshot;
pub mod startup;

use crate::debug_log;
use crate::git::cache::GitStatusCache;
#[cfg(unix)]
use crate::ipc::registry::{ShellRenudger, renudge_unregistered_shells};
use crate::ipc::{
    ClientDirectory,
    server::{EndpointDeps, EndpointHandle},
};
use crate::paths::SocketPath;
use crate::sync_ext::MutexExt;
use crate::theme::ThemeManager;
use crate::watcher::WatcherConfig;
use crate::watcher::hot_reload::HOT_RELOAD_DEBOUNCE;
use crate::{Error, Result};
use events::SharedWatcherSlot;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Whether `GPY_DISABLE_WATCHER` disables the file watcher. Startup and
/// hot-reload both check it so a reload never re-enables the watcher.
fn watcher_disabled_by_env() -> bool {
    crate::env_config::DISABLE_WATCHER.flag()
}

/// Longest reconcile interval honoured (one day): tokio adds the period to
/// `Instant::now()`, which panics, aborting the daemon, on overflow.
const MAX_RECONCILE_INTERVAL_SECS: u64 = 86_400;

/// Longest shutdown waits for the IPC server task to stop, so a stuck
/// connection handler cannot keep the agent from exiting.
const SERVER_STOP_WAIT_MAX: Duration = Duration::from_secs(5);

/// Resolve the reconcile interval from `GPY_RECONCILE_INTERVAL_SECS`, else
/// [`crate::env_config::DEFAULT_RECONCILE_INTERVAL_SECS`], capped at
/// [`MAX_RECONCILE_INTERVAL_SECS`]. For setups where `FSEvents` never arrive.
fn reconcile_interval_secs() -> u64 {
    crate::env_config::RECONCILE_INTERVAL_SECS
        .positive()
        .min(MAX_RECONCILE_INTERVAL_SECS)
}

/// Most reconcile ticks a quiet repository goes between scans: 270 s at the
/// default 45 s tick, the longest stretch of whole ticks within 5 minutes.
const QUIET_RECONCILE_MAX_STRIDE: u32 = 6;

/// How far the reconcile scan may back off a quiet repository, in ticks
/// (see [`events::ReconcilePace`]): [`QUIET_RECONCILE_MAX_STRIDE`], or 1
/// (every tick) when `GPY_RECONCILE_INTERVAL_SECS` is set, since whoever
/// sets it asks for scans at that interval.
fn reconcile_max_stride() -> u32 {
    let (_, source) = crate::env_config::RECONCILE_INTERVAL_SECS.effective();
    if source == crate::env_config::Source::Env {
        1
    } else {
        QUIET_RECONCILE_MAX_STRIDE
    }
}

/// Runs `scan_fn` over `repos` on a blocking thread (git status is a subprocess).
/// Where panics unwind (debug and test builds; release aborts), a panic in
/// `scan_fn` is logged, not propagated.
async fn run_reconcile_pass<F>(repos: Vec<PathBuf>, scan_fn: F)
where
    F: Fn(Vec<PathBuf>) + Send + 'static,
{
    if repos.is_empty() {
        return;
    }
    let result = tokio::task::spawn_blocking(move || scan_fn(repos)).await;
    if let Err(join_err) = result {
        debug_log!("agent", "Reconcile scan task failed: {}", join_err);
    }
}

/// Runs one reconcile pass, then one catch-up pass if a tick was skipped meanwhile.
///
/// Callers must set `in_flight` before spawning this and never spawn a second
/// call while it is set; this function alone clears it. A tick arriving during
/// the catch-up pass stays `pending` for the next invocation.
async fn run_reconcile_scan<R, F>(
    initial_repos: Vec<PathBuf>,
    in_flight: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    roots_fn: R,
    scan_fn: F,
) where
    R: Fn() -> Vec<PathBuf> + Send + 'static,
    F: Fn(Vec<PathBuf>) + Send + Clone + 'static,
{
    run_reconcile_pass(initial_repos, scan_fn.clone()).await;

    // Re-fetch roots: repos may have changed since `initial_repos` was taken.
    if pending.swap(false, Ordering::AcqRel) {
        debug_log!(
            "agent",
            "Reconcile catch-up: running scan for tick skipped while previous scan was in flight"
        );
        let catch_up_repos = roots_fn();
        run_reconcile_pass(catch_up_repos, scan_fn).await;
    }

    in_flight.store(false, Ordering::Release);
}

/// Prune dead clients from `registry`, then bring the watcher in line on
/// another thread: every watcher call here may wait for a tree walk that is
/// arming a repository, and this runs on the event loop.
fn prune_dead_clients(registry: &Arc<ClientDirectory>, watcher_slot: &SharedWatcherSlot) {
    let pruned_pids = registry.prune_dead_clients();
    if !pruned_pids.is_empty() {
        debug_log!(
            "agent",
            "Pruned {} dead clients from registry",
            pruned_pids.len()
        );
    }

    let current_watcher = watcher_slot.lock_or_recover().clone();
    if let Some(watcher) = current_watcher {
        let clients = Arc::clone(registry);
        crate::ipc::handlers::spawn_detached(move || {
            release_unregistered_clients(&clients, &watcher);
            watcher.release_idle_repos();
            watcher.rearm_replaced_repos();
        });
    }
}

/// Unregister from `watcher` every client `registry` no longer holds: those
/// just pruned, and those a broadcast dropped. Judged by the registry as it is
/// now, not by a list of pruned PIDs, one of which may be a new shell's.
fn release_unregistered_clients(
    registry: &ClientDirectory,
    watcher: &crate::watcher::multi_repo::MultiRepoWatcher,
) {
    // Snapshot first so the watcher is never called with registry state held.
    for pid in watcher.client_pids() {
        if !registry.is_registered(pid) {
            watcher.unregister_client(pid);
        }
    }
}

/// Stop the repository, theme and config watchers.
fn stop_watchers(watcher_slot: &SharedWatcherSlot, ctx: &events::AgentContext) {
    {
        let mut guard = watcher_slot.lock_or_recover();
        if let Some(watcher) = guard.take() {
            watcher.stop();
        }
    }
    ctx.theme_manager.stop_watching();
    ctx.config_manager.stop_watching();
}

/// How long the clock may sleep before [`handle_clock_tick`] has to look
/// again; `None` while no prompt shows a clock that repaints.
fn clock_wait(ctx: &events::AgentContext) -> Option<Duration> {
    // Not the manager's config: it stores a reload only after the callback
    // that rings `rearm_timers` has returned.
    let config = ctx.instant_cache.render_config(ctx.config_manager.get());
    (config.agent.live_updates && config.segment_enabled("clock"))
        .then(|| startup::until_next_second(std::time::SystemTime::now()))
}

/// Whether due CI queries have to be looked for.
fn ci_polling_on(ctx: &events::AgentContext) -> bool {
    let config = ctx.instant_cache.render_config(ctx.config_manager.get());
    config.agent.live_updates && config.git.ci_enabled
}

/// Ring the clock repaint doorbell if this tick warrants it. Returns the
/// `last_notified_minute` to carry forward (unchanged while the clock is disabled).
fn handle_clock_tick(
    ctx: &events::AgentContext,
    registry: &ClientDirectory,
    last_notified_minute: u64,
) -> u64 {
    let config = ctx.config_manager.get();

    if !config.segment_enabled("clock") {
        return last_notified_minute;
    }

    let clock_show_seconds = ctx.theme_manager.get().segments.clock.show_seconds();
    debug_log!("agent", "Clock tick: show_seconds={}", clock_show_seconds);

    let current_minute = startup::current_minute();
    let (should_send, new_minute) =
        startup::clock_signal_decision(clock_show_seconds, current_minute, last_notified_minute);

    if should_send {
        let client_count = registry.len();
        debug_log!(
            "agent",
            "Clock: ringing repaint doorbell for {} clients",
            client_count
        );
        if client_count > 0 {
            registry.notify_repaint(None);
        }
    } else {
        debug_log!("agent", "Clock: should_send=false, skipping this tick");
    }

    new_minute
}

/// Start a reconcile scan unless one is running (then just mark `pending`).
/// Clears `in_flight` here if there is nothing to scan; otherwise
/// [`run_reconcile_scan`] owns clearing it. Each pass scans the watched
/// repositories that are due under [`events::ReconcilePace`], which backs a
/// quiet repository off to every `max_stride`-th tick at most.
fn spawn_reconcile_scan(
    ctx: &events::AgentContext,
    watcher_slot: &SharedWatcherSlot,
    config: Arc<crate::config::Config>,
    in_flight: &Arc<AtomicBool>,
    pending: &Arc<AtomicBool>,
    max_stride: u32,
) {
    if in_flight.swap(true, Ordering::AcqRel) {
        pending.store(true, Ordering::Release);
        debug_log!(
            "agent",
            "Reconcile tick skipped: previous reconcile scan still in flight; marked pending for catch-up"
        );
        return;
    }

    // Only a repository whose working tree has a live watch backs off:
    // without one, this scan is all that notices a working-tree change.
    let watcher_for_reconcile = Arc::clone(watcher_slot);
    let pace = Arc::clone(&ctx.reconcile_pace);
    let watch_registry = Arc::clone(&ctx.watch_registry);
    let roots_fn = move || {
        let watched = watcher_for_reconcile
            .lock_or_recover()
            .as_ref()
            .map_or_default(|w| w.watched_roots());
        pace.due(watched, |root| watch_registry.root_worktree_watched(root))
    };
    let repos = roots_fn();
    if repos.is_empty() {
        in_flight.store(false, Ordering::Release);
        return;
    }

    // Await the blocking scan in an outer task so a panic is logged and the
    // in-flight guard is always cleared.
    let reconcile_ctx = ctx.clone();
    let in_flight_for_scan = Arc::clone(in_flight);
    let pending_for_scan = Arc::clone(pending);
    let scan_fn = move |scan_repos: Vec<PathBuf>| {
        for git_root in scan_repos {
            events::reconcile_scan(&reconcile_ctx, &git_root, &config, max_stride);
        }
    };
    tokio::spawn(run_reconcile_scan(
        repos,
        in_flight_for_scan,
        pending_for_scan,
        roots_fn,
        scan_fn,
    ));
}

/// Main agent process that coordinates all subsystems.
pub struct Agent {
    server: EndpointHandle,
    watcher: SharedWatcherSlot,
    /// Shared subsystem handles (managers, registry, caches, refresh coordinator).
    ctx: events::AgentContext,
    /// The default socket, when this agent listens on another one: the shells
    /// tracked under the runtime dir talk to it, not to this agent.
    #[cfg(unix)]
    default_socket: Option<PathBuf>,
}

impl Agent {
    /// Create a new agent instance that will listen on `socket`.
    ///
    /// # Errors
    /// Returns an error if the config, theme, instant-prompt cache, cache dir
    /// or runtime dir cannot be initialized.
    pub fn new(socket: SocketPath) -> Result<Self> {
        let watcher_config = WatcherConfig::from_env();
        let client_registry = ClientDirectory::new().shared();
        let git_cache = Arc::new(GitStatusCache::new());

        let config_manager = Self::init_config_manager()?;
        let initial_config = config_manager.get();
        crate::language::version::set_version_cache_ttl(
            initial_config.language.cache_ttl_hours.get(),
        );
        // One registry shared by all coordinators: `classify_event` consults it
        // on every coordinator, so they must see the same config paths.
        let watch_registry = Arc::new(crate::watcher::WatchRegistry::new());
        watch_registry.set_worktree_enabled(initial_config.git.watch_worktree);
        watch_registry.set_repo_filter(events::git_repo_filter(&initial_config));

        let theme_manager = Self::init_theme_manager(&initial_config)?;

        if let Err(e) = theme_manager.start_watching_with(HOT_RELOAD_DEBOUNCE, &watch_registry) {
            // eprintln! vanishes once daemonized (stdio -> /dev/null); log instead.
            debug_log!("agent", "Warning: Failed to start theme watching ({e})");
        }

        let instant_cache_inner = crate::cache::InstantPromptCache::new()?;
        instant_cache_inner.clear_unrefreshable_files();
        let instant_cache = Arc::new(instant_cache_inner);

        let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));
        let language_cache = crate::language::DetectionCache::new();
        let palette_cache = Arc::new(crate::palette::PaletteCache::from_config(&initial_config));

        let ctx = events::AgentContext {
            registry: Arc::clone(&client_registry),
            cache: Arc::clone(&git_cache),
            config_manager: Arc::clone(&config_manager),
            theme_manager: Arc::clone(&theme_manager),
            instant_cache,
            language_cache: language_cache.clone(),
            palette_cache: Arc::clone(&palette_cache),
            dispatch_guard: Arc::new(events::RepoRefreshCoordinator::default()),
            watch_registry,
            announce_gate: Arc::new(Mutex::new(())),
            reconcile_pace: Arc::default(),
            rearm_timers: Arc::default(),
            ci_source: Arc::new(crate::ci::cli::CliSource::from_env()),
        };

        Self::setup_hot_reload(&ctx, &watcher_slot, watcher_config);

        Self::init_watcher(&initial_config, watcher_config, &ctx, &watcher_slot);

        crate::agent::lifecycle::ensure_runtime_dir(&socket)?;
        #[cfg(unix)]
        let socket_dir_repair = crate::agent::lifecycle::socket_dir_repair(&socket);
        #[cfg(unix)]
        let default_socket = startup::overridden_default_socket(&socket);
        let server = EndpointHandle::new(EndpointDeps {
            socket_path: socket.into_path(),
            #[cfg(unix)]
            socket_dir_repair,
            security_config: crate::security::GuardSettings::default(),
            watcher_slot: Arc::clone(&watcher_slot),
            client_registry: Arc::clone(&ctx.registry),
            git_cache: Arc::clone(&ctx.cache),
            config_manager: Arc::clone(&ctx.config_manager),
            theme_manager: Arc::clone(&ctx.theme_manager),
            instant_cache: Arc::clone(&ctx.instant_cache),
            language_cache,
            palette_cache: Arc::clone(&ctx.palette_cache),
        });

        Ok(Self {
            server,
            watcher: watcher_slot,
            ctx,
            #[cfg(unix)]
            default_socket,
        })
    }

    /// # Errors
    /// Returns an error if the config manager fails to initialize.
    fn init_config_manager() -> Result<Arc<crate::config::manager::ConfigManager>> {
        let config_manager_inner = crate::config::manager::ConfigManager::new()
            .or_else(|e| {
                crate::debug::warn_fallback("Config loading", "using defaults", &e);
                crate::config::manager::ConfigManager::with_defaults()
            })
            .map_err(|err| {
                Error::agent(format!(
                    "Failed to initialize config manager: {err}. \
                     This is a fatal error - neither user config nor defaults could be loaded."
                ))
            })?;
        Ok(Arc::new(config_manager_inner))
    }

    /// Load the configured theme, else `default` standing in for it until it
    /// loads (every theme reload retries it).
    ///
    /// # Errors
    /// Returns an error if the theme manager fails to initialize.
    fn init_theme_manager(config: &crate::config::Config) -> Result<Arc<ThemeManager>> {
        let theme_name = &config.ui.theme;
        let theme_manager_inner = ThemeManager::new(theme_name.as_str())
            .or_else(|e| {
                crate::debug::warn_fallback(
                    &format!("Theme '{theme_name}' loading"),
                    "using default until it loads",
                    &e,
                );
                ThemeManager::standing_in_for(theme_name.as_str(), "default")
            })
            .map_err(|err| {
                Error::agent(format!(
                    "Failed to initialize theme manager: {err}. \
                     This is a fatal error - neither user theme nor default theme could be loaded."
                ))
            })?;
        Ok(Arc::new(theme_manager_inner))
    }

    fn setup_hot_reload(
        ctx: &events::AgentContext,
        watcher_slot: &SharedWatcherSlot,
        watcher_config: WatcherConfig,
    ) {
        let disable_watcher = watcher_disabled_by_env();

        let watcher_config_for_callback = watcher_config;
        let ctx_for_callback = ctx.clone();
        let watcher_slot_for_callback = Arc::clone(watcher_slot);

        ctx.config_manager
            .set_reload_callback(Arc::new(move |old_config, new_config| {
                events::handle_config_reload(
                    &ctx_for_callback,
                    &watcher_slot_for_callback,
                    watcher_config_for_callback,
                    disable_watcher,
                    old_config,
                    new_config,
                )
            }));

        // Theme reloads must refresh instant caches before the doorbell.
        let ctx_for_theme_callback = ctx.clone();
        ctx.theme_manager
            .set_reload_callback(Arc::new(move |reload| {
                events::handle_theme_reload(&ctx_for_theme_callback, reload);
            }));
        // A reloaded theme whose templates fail with the palette is not
        // applied (ADR-0005); config reloads check against their own palette.
        let palette_for_check = Arc::clone(&ctx.palette_cache);
        let config_for_check = Arc::clone(&ctx.config_manager);
        ctx.theme_manager.set_reload_check(Arc::new(
            move |loaded: &crate::theme::LoadedTheme, active: &crate::theme::ThemeConfig| {
                events::check_reloaded_theme(
                    &palette_for_check,
                    &config_for_check.get(),
                    loaded,
                    active,
                )
            },
        ));

        if let Err(e) = ctx
            .config_manager
            .start_watching_with(HOT_RELOAD_DEBOUNCE, &ctx.watch_registry)
        {
            debug_log!(
                "config",
                "Warning: Failed to start config watching ({e}), config changes won't reload automatically"
            );
        } else {
            debug_log!("config", "Config hot-reload enabled");
        }
    }

    fn init_watcher(
        initial_config: &crate::config::Config,
        watcher_config: WatcherConfig,
        ctx: &events::AgentContext,
        watcher_slot: &SharedWatcherSlot,
    ) {
        let disable_watcher = watcher_disabled_by_env();

        if !disable_watcher
            && initial_config.agent.live_updates
            && initial_config.any_agent_segment_enabled()
        {
            match events::create_watcher(watcher_config, ctx) {
                Ok(initial_watcher) => {
                    *watcher_slot.lock_or_recover() = Some(initial_watcher);
                }
                Err(err) => {
                    debug_log!(
                        "agent",
                        "Warning: File watcher creation failed - running without live updates ({err})"
                    );
                }
            }
        } else if disable_watcher {
            debug_log!("agent", "Watcher disabled via GPY_DISABLE_WATCHER");
        } else if !initial_config.agent.live_updates {
            debug_log!(
                "agent",
                "Live updates disabled via config; skipping watcher startup"
            );
        } else {
            debug_log!("agent", "Git segment disabled; skipping watcher startup");
        }
    }

    /// Start the agent in background mode.
    ///
    /// # Errors
    /// Returns an error if signal setup fails, or if the IPC server fails or its task panics.
    #[expect(
        clippy::too_many_lines,
        reason = "single ordered startup/shutdown orchestration"
    )]
    pub async fn start_background(self) -> Result<()> {
        let Self {
            mut server,
            watcher,
            ctx,
            #[cfg(unix)]
            default_socket,
        } = self;
        startup::startup_checks(server.socket_path());
        // Set once the IPC server task ends, so a pending start announcement gives up.
        let server_stopped = Arc::new(AtomicBool::new(false));
        // Whether the tracked shells belong to an agent on the default socket;
        // unknown (so assumed) on an overridden socket until the announcement decides.
        #[cfg(unix)]
        let shells_foreign = Arc::new(AtomicBool::new(default_socket.is_some()));

        // Once the socket accepts, announce the start to tracked shells on a
        // blocking thread: `.reload` and `.reregister`, one ring each. Only the
        // daemon runs this, so each tracked shell is announced to once.
        #[cfg(unix)]
        {
            let socket_path = server.socket_path().to_path_buf();
            let server_stopped_for_announce = Arc::clone(&server_stopped);
            let shells_foreign_for_announce = Arc::clone(&shells_foreign);
            tokio::task::spawn_blocking(move || {
                let foreign = startup::announce_start_when_accepting(
                    &socket_path,
                    default_socket.as_deref(),
                    &server_stopped_for_announce,
                    startup::announce_start_to_tracked_shells,
                );
                shells_foreign_for_announce.store(foreign, Ordering::Release);
            });
        }

        let registry_for_clock = Arc::clone(&ctx.registry);
        let registry_for_pruning = Arc::clone(&ctx.registry);
        let watcher_for_pruning = Arc::clone(&watcher);
        let mut pruning_timer = startup::create_pruning_timer();
        let mut cache_sweep_timer = startup::create_cache_sweep_timer();
        // The earliest the next look for due CI queries may be.
        let mut ci_due = tokio::time::Instant::now();
        // Bounded per-PID re-nudge budget; see [`ShellRenudger`].
        #[cfg(unix)]
        let mut shell_renudger = ShellRenudger::default();
        // Reconcile catches mutations the OS watcher dropped and signals only on
        // a real diff. Skip the immediate first tick: no clients yet.
        let mut reconcile_timer =
            tokio::time::interval(Duration::from_secs(reconcile_interval_secs()));
        reconcile_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        reconcile_timer.reset();
        // Prevents overlapping reconcile scans.
        let reconcile_in_flight = Arc::new(AtomicBool::new(false));
        // Set when a tick is skipped mid-scan; consumed by the catch-up pass.
        let reconcile_pending = Arc::new(AtomicBool::new(false));
        let reconcile_stride_max = reconcile_max_stride();
        let shutdown_tx = server.shutdown_sender();
        let mut server_task = tokio::spawn(async move { server.start().await });
        let mut shutdown_signal = startup::create_shutdown_signal();
        let mut last_notified_minute = startup::current_minute();

        loop {
            // The clock and CI arms sleep only while something needs them. A
            // reload that changes that rings `rearm_timers`, which ends this
            // pass, so both are worked out again.
            let clock_tick = startup::sleep_for(clock_wait(&ctx));
            let ci_tick = startup::sleep_for(
                ci_polling_on(&ctx)
                    .then(|| ci_due.saturating_duration_since(tokio::time::Instant::now())),
            );
            tokio::select! {
                joined = &mut server_task => {
                    server_stopped.store(true, Ordering::Release);
                    let result = joined.unwrap_or_else(|join_error| {
                        Err(Error::agent(format!("IPC server task failed: {join_error}")))
                    });
                    // IPC `Shutdown` or a removed/rebound socket: expected exits.
                    match &result {
                        Ok(()) => {
                            debug_log!("agent", "Server stopped; shutting down");
                        }
                        Err(e) => {
                            debug_log!("agent", "Server failed with error: {e}");
                        }
                    }
                    stop_watchers(&watcher, &ctx);
                    return result;
                }
                shutdown_result = &mut shutdown_signal => {
                    if shutdown_result.is_ok() {
                        debug_log!("agent", "Received shutdown signal");
                    }
                    // Ends the accept loop, which unlinks the socket if it is still ours.
                    let _ = shutdown_tx.send(());
                    server_stopped.store(true, Ordering::Release);
                    match tokio::time::timeout(SERVER_STOP_WAIT_MAX, &mut server_task).await {
                        Ok(Ok(Err(e))) => {
                            debug_log!("agent", "IPC server stopped with error: {e}");
                        }
                        Ok(Err(e)) => {
                            debug_log!("agent", "IPC server task failed: {e}");
                        }
                        Err(_) => {
                            debug_log!(
                                "agent",
                                "IPC server did not stop within {}s",
                                SERVER_STOP_WAIT_MAX.as_secs()
                            );
                        }
                        Ok(Ok(Ok(()))) => {}
                    }
                    stop_watchers(&watcher, &ctx);
                    shutdown_result?;

                    debug_log!("agent", "Agent stopped");

                    return Ok(());
                }
                () = ctx.rearm_timers.notified() => {}
                () = clock_tick => {
                    if ctx.config_manager.get().agent.live_updates {
                        last_notified_minute =
                            handle_clock_tick(&ctx, &registry_for_clock, last_notified_minute);
                    }
                }
                _ = pruning_timer.tick() => {
                    prune_dead_clients(&registry_for_pruning, &watcher_for_pruning);

                    // Re-nudge live tracked shells missing from the registry
                    // (e.g. their circuit breaker was backing off at restart).
                    #[cfg(unix)]
                    if !shells_foreign.load(Ordering::Acquire) {
                        renudge_unregistered_shells(&mut shell_renudger, &registry_for_pruning);
                    }
                }
                _ = cache_sweep_timer.tick() => {
                    // Age sweep of instant-prompt files a long-lived agent
                    // would otherwise keep until restart; walks the cache dir,
                    // so off the event loop.
                    let instant_cache = Arc::clone(&ctx.instant_cache);
                    tokio::task::spawn_blocking(move || instant_cache.sweep_stale_entries());
                }
                () = ci_tick => {
                    ci_due = tokio::time::Instant::now() + crate::ci::poller::POLL_TICK;
                    if ctx.config_manager.get().agent.live_updates {
                        ctx.ci_poller().poll_due();
                    }
                }
                _ = reconcile_timer.tick() => {
                    let reconcile_config = ctx.config_manager.get();
                    if reconcile_config.agent.live_updates {
                        spawn_reconcile_scan(
                            &ctx,
                            &watcher,
                            reconcile_config,
                            &reconcile_in_flight,
                            &reconcile_pending,
                            reconcile_stride_max,
                        );
                    }
                }
            }
        }
    }

    /// Handle a single JSON oneshot request (no background agent).
    ///
    /// # Errors
    /// Returns an error if the request is invalid or detection fails.
    pub fn handle_oneshot(request: &str) -> Result<String> {
        oneshot::handle_oneshot(request)
    }

    /// The palette the agent currently renders with.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn active_palette_for_testing(&self) -> crate::template::Palette {
        self.ctx.palette_cache.get()
    }

    /// The config and theme the agent currently renders with.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn active_config_and_theme_for_testing(
        &self,
    ) -> (Arc<crate::config::Config>, Arc<crate::theme::ThemeConfig>) {
        (self.ctx.config_manager.get(), self.ctx.theme_manager.get())
    }

    /// Register client `pid` in `repo_path` with the registry and the watcher.
    #[cfg(feature = "test-support")]
    pub fn register_test_client(&self, pid: u32, repo_path: &std::path::Path) {
        self.ctx
            .registry
            .register(pid, Some(repo_path.to_path_buf()));
        if let Some(watcher) = self.watcher.lock_or_recover().as_ref()
            && let Err(e) = watcher.attach_client(pid, repo_path)
        {
            crate::debug_log!("agent", "Watcher registration failed for PID={pid}: {e}");
        }
    }
}

#[cfg(test)]
mod tests;
