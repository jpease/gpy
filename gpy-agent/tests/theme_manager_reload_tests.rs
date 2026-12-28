//! Tests for `ThemeManager` reload and watching across user, plugin and builtin
//! theme sources. Isolation as in `theme_manager_tests.rs`: `EnvGuard` plus
//! `#[serial]`.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

#[cfg(unix)]
#[path = "common/dir_change.rs"]
mod dir_change;
#[path = "common/env_guard.rs"]
mod env_guard;
#[path = "common/wait.rs"]
mod wait;

use env_guard::EnvGuard;
use gpy_agent::config::Config;
use gpy_agent::config::manager::ConfigManager;
use gpy_agent::theme::ThemeManager;
use gpy_agent::watcher::WatchRegistry;
use serial_test::serial;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use wait::wait_until;

/// A minimal valid theme told apart by its prompt symbol.
fn icon_theme(icon: &str) -> String {
    format!("[ui]\n\n[segments.character]\nsuccess_symbol = \"{icon}\"\n")
}

/// Install plugin `acme` providing theme `name` with `content`; returns the
/// plugin's directory. The manifest is written last, so a poll never sees
/// the plugin without its theme.
fn install_acme_theme(config_home: &Path, name: &str, content: &str) -> PathBuf {
    let plugin_dir = config_home.join("gpy").join("plugins").join("acme");
    fs::create_dir_all(plugin_dir.join("themes")).unwrap();
    fs::write(
        plugin_dir.join("themes").join(format!("{name}.toml")),
        content,
    )
    .unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        "id = \"acme\"\nname = \"Acme\"\nversion = \"0.1.0\"\napi_version = \"v1\"\n\
         entry_type = \"script\"\nprovided_segments = [\"acme_seg\"]\n",
    )
    .unwrap();
    fs::create_dir_all(plugin_dir.join("segments")).unwrap();
    fs::write(
        plugin_dir.join("segments/acme_seg.toml"),
        "command = \"run.sh\"\n",
    )
    .unwrap();
    fs::write(plugin_dir.join("run.sh"), "echo hi\n").unwrap();
    plugin_dir
}

/// Install plugin `acme` providing theme `community`; returns the user
/// override path that outranks it.
fn install_plugin_theme(config_home: &Path) -> PathBuf {
    install_acme_theme(config_home, "community", &icon_theme("P"));
    let user_themes = config_home.join("gpy").join("themes");
    fs::create_dir_all(&user_themes).unwrap();
    user_themes.join("community.toml")
}

fn prompt_symbol(manager: &ThemeManager) -> String {
    manager.get().segments.character.success_symbol.clone()
}

/// `reload` follows the active name when a user override is added above a
/// plugin or builtin theme, edited in place, or removed, and reports a change
/// only when the loaded theme actually differs.
#[test]
#[serial]
fn reload_follows_a_user_override_above_plugin_and_builtin_themes() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let override_path = install_plugin_theme(temp_dir.path());

    let plugin = ThemeManager::new("community").unwrap();
    assert_eq!(prompt_symbol(&plugin), "P");
    assert!(!plugin.reload().unwrap(), "nothing changed on disk");
    fs::write(&override_path, icon_theme("U")).unwrap();
    assert!(plugin.reload().unwrap(), "the override replaces the plugin");
    assert_eq!(prompt_symbol(&plugin), "U");
    fs::write(&override_path, icon_theme("E")).unwrap();
    assert!(plugin.reload().unwrap(), "an in-place edit is a change");
    assert_eq!(prompt_symbol(&plugin), "E");
    assert!(
        !plugin.reload().unwrap(),
        "reloading an applied edit is not a change"
    );
    fs::remove_file(&override_path).unwrap();
    assert!(plugin.reload().unwrap(), "removal falls back to the plugin");
    assert_eq!(prompt_symbol(&plugin), "P");

    let builtin = ThemeManager::new("default").unwrap();
    let builtin_icon = prompt_symbol(&builtin);
    assert!(!builtin.reload().unwrap(), "the builtin never changes");
    let builtin_override = override_path.with_file_name("default.toml");
    fs::write(&builtin_override, icon_theme("U")).unwrap();
    assert!(
        builtin.reload().unwrap(),
        "the override replaces the builtin"
    );
    assert_eq!(prompt_symbol(&builtin), "U");
    fs::remove_file(&builtin_override).unwrap();
    assert!(
        builtin.reload().unwrap(),
        "removal falls back to the builtin"
    );
    assert_eq!(prompt_symbol(&builtin), builtin_icon);
}

/// A read-only config tree (no user themes dir, none creatable) costs only
/// override detection: watching still starts and follows the active source.
#[cfg(unix)]
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn watching_survives_an_uncreatable_user_themes_dir() {
    use std::os::unix::fs::PermissionsExt;

    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    install_plugin_theme(temp_dir.path());
    let gpy_dir = temp_dir.path().join("gpy");
    fs::remove_dir(gpy_dir.join("themes")).unwrap();
    let plugin_path = gpy_dir.join("plugins/acme/themes/community.toml");

    let manager = ThemeManager::new("community").unwrap();
    fs::set_permissions(&gpy_dir, fs::Permissions::from_mode(0o500)).unwrap();
    let started = manager.start_watching(Duration::from_millis(50));
    let followed = started.is_ok()
        && wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
            fs::write(&plugin_path, icon_theme("Q")).unwrap();
            prompt_symbol(&manager) == "Q"
        });
    manager.stop_watching();
    fs::set_permissions(&gpy_dir, fs::Permissions::from_mode(0o700)).unwrap();
    started.expect("watching must start without a user themes dir");
    assert!(
        followed,
        "edits to the active plugin theme must still reload"
    );
}

/// The watcher sees a user override created above an active plugin theme,
/// re-arms on the plugin source when the override is removed, and keeps
/// following later edits there.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn watcher_follows_a_user_override_above_a_plugin_theme() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let override_path = install_plugin_theme(temp_dir.path());
    let plugin_path = temp_dir
        .path()
        .join("gpy/plugins/acme/themes/community.toml");

    let manager = ThemeManager::new("community").unwrap();
    manager.start_watching(Duration::from_millis(50)).unwrap();

    // A watch has no "armed" signal: re-apply each idempotent change until seen.
    let wait_for_icon = |icon: &str, apply: &dyn Fn()| {
        wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
            apply();
            prompt_symbol(&manager) == icon
        })
    };
    assert!(
        wait_for_icon("U", &|| fs::write(&override_path, icon_theme("U")).unwrap()),
        "a new user override must replace the plugin theme"
    );
    // Re-deleting a gone file makes no event, so if the OS drops or coalesces
    // the delete (seen under FSEvents load), each poll also rewrites an
    // unrelated file in the watched user themes dir: a reload on that event
    // must still resolve the plugin theme.
    let unrelated = override_path.with_file_name("unrelated.txt");
    let nudges = std::cell::Cell::new(0_u32);
    assert!(
        wait_for_icon("P", &|| {
            let _ = fs::remove_file(&override_path);
            nudges.set(nudges.get() + 1);
            fs::write(&unrelated, nudges.get().to_string()).unwrap();
        }),
        "removing the override must fall back to the plugin theme"
    );
    assert!(
        wait_for_icon("Q", &|| {
            fs::write(&plugin_path, icon_theme("Q")).unwrap();
        }),
        "edits to the plugin theme must reload after the fallback"
    );
    manager.stop_watching();
}

/// An overlay of `base` that sets only the root prompt icon.
fn overlay_theme(base: &str, root_icon: &str) -> String {
    format!("extends = \"{base}\"\n\n[ui]\nroot_prompt_icon = \"{root_icon}\"\n")
}

fn root_prompt_icon(manager: &ThemeManager) -> String {
    manager.get().ui.root_prompt_icon.to_string()
}

/// A user overlay of a plugin theme: the watcher follows edits to the plugin
/// base, whose `themes/` directory joins the watches, and to the overlay.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn watcher_reloads_edits_to_an_overlay_and_its_plugin_base() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let user_override = install_plugin_theme(temp_dir.path());
    let overlay_path = user_override.with_file_name("mine.toml");
    let base_path = temp_dir
        .path()
        .join("gpy/plugins/acme/themes/community.toml");
    fs::write(&overlay_path, overlay_theme("community", "1")).unwrap();

    let manager = ThemeManager::new("mine").unwrap();
    assert_eq!(
        manager.chain_for_test().to_string(),
        "mine (user) → community (plugin:acme)"
    );
    assert_eq!(prompt_symbol(&manager), "P");
    assert_eq!(root_prompt_icon(&manager), "1");
    manager.start_watching(Duration::from_millis(50)).unwrap();

    // A watch has no "armed" signal: re-apply each idempotent edit until seen.
    let base_edited = wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
        fs::write(&base_path, icon_theme("Q")).unwrap();
        prompt_symbol(&manager) == "Q"
    });
    let overlay_edited = wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
        fs::write(&overlay_path, overlay_theme("community", "2")).unwrap();
        root_prompt_icon(&manager) == "2"
    });
    manager.stop_watching();
    assert!(base_edited, "an edit to the plugin base must reload");
    assert!(overlay_edited, "an edit to the overlay must reload");
    assert_eq!(
        prompt_symbol(&manager),
        "Q",
        "the overlay is still merged over the edited base"
    );
}

/// With worktree watching off, edits to a plugin base still reload: below the
/// config root through the config manager's registration, elsewhere
/// (`GPY_BUNDLED_PLUGIN_DIR`) through the theme manager's own.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn plugin_base_edits_reload_without_worktree_watching() {
    for bundled in [false, true] {
        let temp_dir = TempDir::new().unwrap();
        let config_home = temp_dir.path().join("config");
        let mut env = EnvGuard::cleared(&["GPY_CONFIG_PATH"]);
        env.set("HOME", temp_dir.path());
        env.set("XDG_CONFIG_HOME", &config_home);
        env.set("GPY_WATCH_WORKTREE", "0");
        let plugin_home = if bundled {
            let elsewhere = temp_dir.path().join("elsewhere");
            env.set("GPY_BUNDLED_PLUGIN_DIR", elsewhere.join("gpy/plugins"));
            elsewhere
        } else {
            config_home.clone()
        };
        let plugin_dir = install_acme_theme(&plugin_home, "community", &icon_theme("P"));
        let base_path = plugin_dir.join("themes/community.toml");
        let user_themes = config_home.join("gpy/themes");
        fs::create_dir_all(&user_themes).unwrap();
        fs::write(
            user_themes.join("mine.toml"),
            overlay_theme("community", "1"),
        )
        .unwrap();

        let registry = Arc::new(WatchRegistry::new());
        let config = ConfigManager::from_config(Config::default()).unwrap();
        let manager = ThemeManager::new("mine").unwrap();
        assert_eq!(prompt_symbol(&manager), "P");
        config
            .start_watching_with(Duration::from_millis(50), &registry)
            .unwrap();
        manager
            .start_watching_with(Duration::from_millis(50), &registry)
            .unwrap();

        let reloaded = wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
            fs::write(&base_path, icon_theme("Q")).unwrap();
            prompt_symbol(&manager) == "Q"
        });
        manager.stop_watching();
        config.stop_watching();
        assert!(reloaded, "bundled={bundled}: the base edit must reload");
    }
}

/// An overlay created over the active builtin switches the source to the
/// chain `default (user) → default (builtin)`, inherits the builtin's other
/// keys, and reloads on its own later edits.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn an_overlay_appearing_over_the_active_builtin_switches_the_source() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let user_themes = temp_dir.path().join("gpy").join("themes");
    fs::create_dir_all(&user_themes).unwrap();
    let overlay_path = user_themes.join("default.toml");

    let manager = ThemeManager::new("default").unwrap();
    let builtin_icon = prompt_symbol(&manager);
    assert_eq!(manager.chain_for_test().to_string(), "default (builtin)");
    manager.start_watching(Duration::from_millis(50)).unwrap();

    let appeared = wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
        fs::write(&overlay_path, overlay_theme("default", "1")).unwrap();
        root_prompt_icon(&manager) == "1"
    });
    let switched_chain = manager.chain_for_test().to_string();
    let edited = wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
        fs::write(&overlay_path, overlay_theme("default", "2")).unwrap();
        root_prompt_icon(&manager) == "2"
    });
    manager.stop_watching();
    assert!(appeared, "an overlay over the active builtin must reload");
    assert_eq!(switched_chain, "default (user) → default (builtin)");
    assert_eq!(
        prompt_symbol(&manager),
        builtin_icon,
        "the overlay inherits the builtin's other keys"
    );
    assert!(edited, "an edit to the new overlay must reload");
}

/// A plugin providing a self-named overlay's base moves the base from the
/// builtin to the plugin, and back when the plugin goes. The plugin's
/// directory is not watched before it appears, so the poll fallback, which
/// re-resolves the chain on every tick, must see it.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn a_plugin_providing_a_self_named_base_appearing_and_disappearing_reloads() {
    let temp_dir = TempDir::new().unwrap();
    let mut env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let user_themes = temp_dir.path().join("gpy").join("themes");
    fs::create_dir_all(&user_themes).unwrap();
    fs::write(
        user_themes.join("default.toml"),
        overlay_theme("default", "1"),
    )
    .unwrap();

    let manager = ThemeManager::new("default").unwrap();
    let builtin_icon = prompt_symbol(&manager);
    assert_eq!(
        manager.chain_for_test().to_string(),
        "default (user) → default (builtin)"
    );
    env.set("GPY_THEME_WATCH_POLL_MS", "25");
    manager.start_watching(Duration::from_millis(50)).unwrap();

    let plugin_dir = install_acme_theme(temp_dir.path(), "default", &icon_theme("P"));
    let installed = wait_until(Duration::from_secs(10), Duration::from_millis(100), || {
        prompt_symbol(&manager) == "P"
    });
    let installed_chain = manager.chain_for_test().to_string();
    // Uninstall by removing its files, not its watched directories, which a
    // Windows watch can keep from being deleted.
    fs::remove_file(plugin_dir.join("themes").join("default.toml")).unwrap();
    fs::remove_file(plugin_dir.join("plugin.toml")).unwrap();
    let removed = wait_until(Duration::from_secs(10), Duration::from_millis(100), || {
        prompt_symbol(&manager) == builtin_icon
    });
    let removed_chain = manager.chain_for_test().to_string();
    manager.stop_watching();

    assert!(installed, "a plugin providing the base must reload");
    assert_eq!(installed_chain, "default (user) → default (plugin:acme)");
    assert!(removed, "removing the plugin must fall back to the builtin");
    assert_eq!(removed_chain, "default (user) → default (builtin)");
    assert_eq!(
        root_prompt_icon(&manager),
        "1",
        "the overlay is merged over every base"
    );
}

/// A plugin theme named like the active builtin replaces it when the plugin
/// appears, and the builtin returns when the plugin goes. Until the plugin
/// exists no `themes/` directory lists the name and resolution skips plugin
/// discovery, so the poll fallback must still see the file arrive.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn a_plugin_theme_named_like_the_active_builtin_appearing_and_disappearing_reloads() {
    let temp_dir = TempDir::new().unwrap();
    let mut env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    let manager = ThemeManager::new("default").unwrap();
    let builtin_icon = prompt_symbol(&manager);
    assert_eq!(manager.chain_for_test().to_string(), "default (builtin)");
    env.set("GPY_THEME_WATCH_POLL_MS", "25");
    manager.start_watching(Duration::from_millis(50)).unwrap();

    let plugin_dir = install_acme_theme(temp_dir.path(), "default", &icon_theme("P"));
    let installed = wait_until(Duration::from_secs(10), Duration::from_millis(100), || {
        prompt_symbol(&manager) == "P"
    });
    let installed_chain = manager.chain_for_test().to_string();
    // Uninstall by removing its files, not its watched directories, which a
    // Windows watch can keep from being deleted.
    fs::remove_file(plugin_dir.join("themes").join("default.toml")).unwrap();
    fs::remove_file(plugin_dir.join("plugin.toml")).unwrap();
    let removed = wait_until(Duration::from_secs(10), Duration::from_millis(100), || {
        prompt_symbol(&manager) == builtin_icon
    });
    let removed_chain = manager.chain_for_test().to_string();
    manager.stop_watching();

    assert!(installed, "a plugin providing the active theme must reload");
    assert_eq!(installed_chain, "default (plugin:acme)");
    assert!(removed, "removing the plugin must fall back to the builtin");
    assert_eq!(removed_chain, "default (builtin)");
}

/// A fallback standing in for a theme that failed to load is replaced by
/// that theme on the first reload after it is fixed, with no restart.
#[test]
#[serial]
fn a_fallback_is_replaced_by_the_requested_theme_once_it_loads() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let user_themes = temp_dir.path().join("gpy").join("themes");
    fs::create_dir_all(&user_themes).unwrap();
    let mine = user_themes.join("mine.toml");
    fs::write(&mine, "[ui\n").unwrap();
    assert!(ThemeManager::new("mine").is_err(), "the broken theme fails");

    let manager = ThemeManager::standing_in_for("mine", "default").unwrap();
    let fallback_icon = prompt_symbol(&manager);
    assert!(
        !manager.reload().unwrap(),
        "still broken: the fallback stays"
    );
    assert_eq!(prompt_symbol(&manager), fallback_icon);

    fs::write(&mine, icon_theme("M")).unwrap();
    assert!(
        manager.reload().unwrap(),
        "the fixed theme replaces the fallback"
    );
    assert_eq!(prompt_symbol(&manager), "M");
    assert_eq!(manager.chain_for_test().to_string(), "mine (user)");
    assert!(!manager.reload().unwrap(), "and is then the active theme");
}

/// A reload whose theme fails the registered check keeps the current theme;
/// the next one that passes applies.
#[test]
#[serial]
fn a_reload_failing_the_check_keeps_the_current_theme() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let user_themes = temp_dir.path().join("gpy").join("themes");
    fs::create_dir_all(&user_themes).unwrap();
    let mine = user_themes.join("mine.toml");
    fs::write(&mine, icon_theme("A")).unwrap();
    let manager = ThemeManager::new("mine").unwrap();
    manager.set_reload_check(std::sync::Arc::new(
        |loaded: &gpy_agent::theme::LoadedTheme, _active: &gpy_agent::theme::ThemeConfig| {
            if loaded.theme.segments.character.success_symbol == "B" {
                Err(gpy_agent::Error::config("rejected"))
            } else {
                Ok(())
            }
        },
    ));

    fs::write(&mine, icon_theme("B")).unwrap();
    assert!(
        manager.reload().is_err(),
        "a theme failing the check is rejected"
    );
    assert_eq!(prompt_symbol(&manager), "A", "the current theme is kept");
    assert!(
        manager.switch_theme("mine").is_err(),
        "a switch is checked too"
    );
    assert_eq!(prompt_symbol(&manager), "A");

    fs::write(&mine, icon_theme("C")).unwrap();
    assert!(manager.reload().unwrap(), "a passing theme applies");
    assert_eq!(prompt_symbol(&manager), "C");
}

/// Theme edits keep reloading after the whole config directory is moved,
/// relinked or replaced. The change reaches the theme manager through the
/// config reload it causes, as in the agent.
#[cfg(unix)]
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn theme_edits_reload_after_the_config_directory_is_replaced() {
    for change in &dir_change::DIR_CHANGES {
        let temp_dir = TempDir::new().unwrap();
        let base = fs::canonicalize(temp_dir.path()).unwrap();
        let config_home = base.join("config");
        let mut env = EnvGuard::cleared(&["GPY_CONFIG_PATH", "GPY_WATCH_WORKTREE"]);
        env.set("HOME", &base);
        env.set("XDG_CONFIG_HOME", &config_home);
        let gpy_dir = config_home.join("gpy");
        let elsewhere = base.join("elsewhere");
        fs::create_dir_all(gpy_dir.join("themes")).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        let theme_path = gpy_dir.join("themes/mine.toml");
        fs::write(&theme_path, icon_theme("A")).unwrap();
        (change.prepare)(&gpy_dir, &elsewhere);

        let registry = Arc::new(WatchRegistry::new());
        let themes = Arc::new(ThemeManager::new("mine").unwrap());
        let config = ConfigManager::from_config(Config::default()).unwrap();
        let reloaded_by_config = Arc::clone(&themes);
        config.set_reload_callback(Arc::new(move |_old, _new| {
            reloaded_by_config.reload().map(drop)
        }));
        themes
            .start_watching_with(Duration::from_millis(50), &registry)
            .unwrap();
        config
            .start_watching_with(Duration::from_millis(50), &registry)
            .unwrap();
        let edit = |icon: &str| {
            wait_until(Duration::from_secs(10), Duration::from_millis(200), || {
                fs::write(&theme_path, icon_theme(icon)).unwrap();
                prompt_symbol(&themes) == icon
            })
        };
        let live = edit("B");
        (change.apply)(&gpy_dir, &elsewhere);
        std::thread::sleep(Duration::from_millis(1500));
        let followed = edit("C");
        config.stop_watching();
        themes.stop_watching();
        assert!(live, "{}: live before the change", change.name);
        assert!(followed, "{}: an edit after the change", change.name);
    }
}

/// While the config directory is gone, switching themes must not recreate it:
/// a user linking it back would get the link inside the new directory.
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn switching_themes_does_not_recreate_a_missing_config_directory() {
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());
    let manager = ThemeManager::new("default").unwrap();
    manager.start_watching(Duration::from_millis(50)).unwrap();
    let gpy_dir = temp_dir.path().join("gpy");
    assert!(
        gpy_dir.join("themes").is_dir(),
        "created on the first start"
    );

    fs::remove_dir_all(&gpy_dir).unwrap();
    manager.switch_theme("text").unwrap();
    manager.reload().unwrap();
    manager.stop_watching();
    assert!(!gpy_dir.exists());
}

/// A theme linked into another directory: every save that replaces the target
/// reloads, not just the first; after the link is switched, edits to the new
/// target reload and edits to the old one run no reload; a target missing for
/// a while is seen to return; and other files beside the target run none.
#[cfg(unix)]
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn a_linked_theme_follows_its_target() {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SETTLE: Duration = Duration::from_millis(1500);
    let temp_dir = TempDir::new().unwrap();
    let base = fs::canonicalize(temp_dir.path()).unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", &base);
    let user_themes = base.join("gpy/themes");
    fs::create_dir_all(&user_themes).unwrap();
    let (first, second) = (base.join("one/t.toml"), base.join("two/u.toml"));
    for target in [&first, &second] {
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, icon_theme("A")).unwrap();
    }
    let link = user_themes.join("mine.toml");
    symlink(&first, &link).unwrap();

    let manager = ThemeManager::new("mine").unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    manager.set_reload_callback(Arc::new(move |reload| {
        counted.fetch_add(1, Ordering::SeqCst);
        reload();
    }));
    manager.start_watching(Duration::from_millis(50)).unwrap();
    std::thread::sleep(SETTLE);
    // Saved once: repeating it would hide a watch lost to an earlier save.
    let save = |target: &Path, icon: &str| {
        let staged = target.with_extension("tmp");
        fs::write(&staged, icon_theme(icon)).unwrap();
        fs::rename(&staged, target).unwrap();
    };
    let shows = |icon: &str| {
        wait_until(Duration::from_secs(10), Duration::from_millis(50), || {
            prompt_symbol(&manager) == icon
        })
    };
    for icon in ["B", "C", "D"] {
        save(&first, icon);
        assert!(shows(icon), "save {icon}");
        std::thread::sleep(SETTLE);
    }

    // To an identical file: only the target changes, not the theme.
    save(&second, "D");
    let staged = base.join("staged");
    symlink(&second, &staged).unwrap();
    fs::rename(&staged, &link).unwrap();
    std::thread::sleep(SETTLE);
    save(&second, "E");
    assert!(shows("E"), "an edit to the new target");
    std::thread::sleep(SETTLE);

    let before = runs.load(Ordering::SeqCst);
    save(&first, "X");
    fs::write(second.with_file_name("other.txt"), "x").unwrap();
    std::thread::sleep(SETTLE);
    assert_eq!(
        runs.load(Ordering::SeqCst),
        before,
        "neither the old target nor a neighbour may reload"
    );

    fs::remove_file(&second).unwrap();
    std::thread::sleep(SETTLE);
    assert_eq!(
        prompt_symbol(&manager),
        "E",
        "a dangling link keeps the theme"
    );
    save(&second, "F");
    assert!(shows("F"), "the target returned");
    manager.stop_watching();
}

/// User themes that are links into another directory, with the poll
/// fallback running: a target outside the active chain is seen only by polling.
#[cfg(unix)]
struct PolledThemes {
    dir: TempDir,
    _env: EnvGuard,
}

#[cfg(unix)]
impl PolledThemes {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("gpy/themes")).unwrap();
        fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
        let mut env = EnvGuard::set_one("XDG_CONFIG_HOME", dir.path());
        env.set("GPY_THEME_WATCH_POLL_MS", "25");
        Self { dir, _env: env }
    }

    fn edit(&self, name: &str, content: &str) {
        fs::write(
            self.dir.path().join(format!("elsewhere/{name}.toml")),
            content,
        )
        .unwrap();
    }

    fn add(&self, name: &str, content: &str) {
        self.edit(name, content);
        std::os::unix::fs::symlink(
            self.dir.path().join(format!("elsewhere/{name}.toml")),
            self.dir.path().join(format!("gpy/themes/{name}.toml")),
        )
        .unwrap();
    }
}

/// The requested theme's own file is fine and only its base is broken: the
/// poll fallback sees the base fixed and ends the stand-in.
#[cfg(unix)]
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn polling_sees_the_broken_base_of_a_requested_theme_fixed() {
    let themes = PolledThemes::new();
    themes.add("mine", "extends = \"base\"\n");
    themes.add("base", "[ui\n");
    let manager = ThemeManager::standing_in_for("mine", "default").unwrap();
    manager.start_watching(Duration::from_millis(25)).unwrap();

    themes.edit("base", &icon_theme("F"));

    let fixed = wait_until(Duration::from_secs(5), Duration::from_millis(25), || {
        prompt_symbol(&manager) == "F"
    });
    manager.stop_watching();
    assert!(fixed, "the fixed base must bring the requested theme back");
}

/// An edit that moves a theme to another base, itself broken, fails to load.
/// The poll fallback sees that base fixed, whether the theme was active or
/// another stood in for it.
#[cfg(unix)]
#[test]
#[serial]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn polling_sees_a_broken_base_a_failed_edit_moved_to_fixed() {
    for active in [true, false] {
        let themes = PolledThemes::new();
        themes.add("mine", "extends = \"first\"\n");
        themes.add("second", "[ui\n");
        let manager = if active {
            themes.add("first", &icon_theme("A"));
            ThemeManager::new("mine").unwrap()
        } else {
            themes.add("first", "[ui\n");
            ThemeManager::standing_in_for("mine", "default").unwrap()
        };
        manager.start_watching(Duration::from_millis(25)).unwrap();

        themes.edit("mine", "extends = \"second\"\n");
        // Many ticks, so the edit has failed to load before the next one.
        std::thread::sleep(Duration::from_millis(500));
        themes.edit("second", &icon_theme("S"));

        let fixed = wait_until(Duration::from_secs(5), Duration::from_millis(25), || {
            prompt_symbol(&manager) == "S"
        });
        manager.stop_watching();
        assert!(fixed, "active={active}: the fixed base must reload");
    }
}
