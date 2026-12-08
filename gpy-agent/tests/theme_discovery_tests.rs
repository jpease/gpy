//! `ThemeManager::discover_available_themes`: builtin, user and plugin themes
//! and their precedence.
//!
//! These tests point the process-global `XDG_CONFIG_HOME` (and related keys)
//! at temp directories through [`EnvGuard`], and run `#[serial]`.
#![allow(clippy::unwrap_used, reason = "test setup fails loudly")]
#![allow(clippy::expect_used, reason = "test setup fails loudly")]

#[path = "common/env_guard.rs"]
mod env_guard;

use env_guard::EnvGuard;
use gpy_agent::config::discovery::Source;
use gpy_agent::theme::load::{load_named_theme, load_theme};
use gpy_agent::theme::overlay::resolve_top;
use gpy_agent::theme::user_copy::is_builtin;
use gpy_agent::theme::{ChainLink, ThemeManager};
use serial_test::serial;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const THEME: &str = "[segments.clock]\nbg_color = \"blue\"\ntext_color = \"white\"\n";

fn write_user_theme(config_dir: &Path, name: &str) {
    let themes_dir = config_dir.join("themes");
    fs::create_dir_all(&themes_dir).unwrap();
    fs::write(themes_dir.join(format!("{name}.toml")), THEME).unwrap();
}

#[test]
#[serial]
fn test_theme_discovery_includes_starship_builtin() {
    let temp_dir = TempDir::new().unwrap();

    let mut env = EnvGuard::default();
    env.set("XDG_CONFIG_HOME", temp_dir.path());
    env.remove("GPY_BUNDLED_PLUGIN_DIR");

    let themes = ThemeManager::discover_available_themes();
    let starship = themes
        .iter()
        .find(|theme| theme.name == "starship")
        .expect("starship preset present as builtin");
    assert_eq!(starship.source, Source::Builtin);

    // The other builtins remain discoverable.
    assert!(themes.iter().any(|t| t.name == "default"));
    assert!(themes.iter().any(|t| t.name == "text"));
}

#[test]
#[serial]
fn test_theme_discovery_includes_user_themes() {
    let temp_dir = TempDir::new().unwrap();
    write_user_theme(&temp_dir.path().join("gpy"), "community");

    let mut env = EnvGuard::default();
    env.set("XDG_CONFIG_HOME", temp_dir.path());
    env.remove("GPY_BUNDLED_PLUGIN_DIR");

    let themes = ThemeManager::discover_available_themes();
    let community = themes
        .iter()
        .find(|theme| theme.name == "community")
        .expect("community theme present");
    assert_eq!(community.source, Source::User);
    assert!(community.path.is_some());
}

#[test]
#[serial]
fn test_theme_discovery_prefers_user_over_plugin() {
    let user_temp = TempDir::new().unwrap();
    let bundled_temp = TempDir::new().unwrap();

    // User theme
    write_user_theme(&user_temp.path().join("gpy"), "shared");

    // Bundled plugin with same theme name
    let plugin_dir = bundled_temp.path().join("demo");
    let themes_dir = plugin_dir.join("themes");
    fs::create_dir_all(&themes_dir).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        r#"
id = "demo"
name = "Demo"
version = "0.1.0"
api_version = "v1"
entry_type = "script"
provided_segments = ["demo"]
"#,
    )
    .unwrap();
    fs::create_dir_all(plugin_dir.join("segments")).unwrap();
    fs::write(
        plugin_dir.join("segments/demo.toml"),
        "command = \"run.sh\"\n",
    )
    .unwrap();
    fs::write(plugin_dir.join("run.sh"), "echo demo\n").unwrap();
    fs::write(themes_dir.join("shared.toml"), THEME).unwrap();

    let mut env = EnvGuard::default();
    env.set("XDG_CONFIG_HOME", user_temp.path());
    env.set("GPY_BUNDLED_PLUGIN_DIR", bundled_temp.path());

    let themes = ThemeManager::discover_available_themes();
    let shared = themes
        .iter()
        .find(|theme| theme.name == "shared")
        .expect("shared theme present");
    assert_eq!(shared.source, Source::User);
}

/// A valid script plugin `id` under `root` with one theme file per name in
/// `themes`, each setting the prompt symbol to `symbol`.
fn write_plugin(root: &Path, id: &str, themes: &[&str], symbol: &str) {
    let plugin_dir = root.join(id);
    fs::create_dir_all(plugin_dir.join("segments")).unwrap();
    fs::create_dir_all(plugin_dir.join("themes")).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\napi_version = \"v1\"\n\
             entry_type = \"script\"\nprovided_segments = [\"{id}\"]\n"
        ),
    )
    .unwrap();
    fs::write(
        plugin_dir.join("segments").join(format!("{id}.toml")),
        "command = \"run.sh\"\n",
    )
    .unwrap();
    fs::write(plugin_dir.join("run.sh"), "echo demo\n").unwrap();
    for name in themes {
        fs::write(
            plugin_dir.join("themes").join(format!("{name}.toml")),
            format!("[ui]\n\n[segments.character]\nsuccess_symbol = \"{symbol}\"\n"),
        )
        .unwrap();
    }
}

/// Temp roots for one layout: `XDG_CONFIG_HOME` and the bundled plugin root.
struct Layout {
    config_home: TempDir,
    bundled: TempDir,
    _env: EnvGuard,
}

impl Layout {
    fn new() -> Self {
        let config_home = TempDir::new().unwrap();
        let bundled = TempDir::new().unwrap();
        let mut env = EnvGuard::default();
        env.set("XDG_CONFIG_HOME", config_home.path());
        env.set("GPY_BUNDLED_PLUGIN_DIR", bundled.path());
        Self {
            config_home,
            bundled,
            _env: env,
        }
    }

    fn config_dir(&self) -> std::path::PathBuf {
        self.config_home.path().join("gpy")
    }
}

/// `name` resolved through the full discovery listing: the user file, else
/// the listing's file-backed entry, else the builtin.
fn resolved_through_discovery(config_dir: &Path, name: &str) -> Option<ChainLink> {
    let link = |source, path: std::path::PathBuf, on_disk| ChainLink {
        name: name.to_owned(),
        source,
        path,
        on_disk,
    };
    let user = config_dir.join("themes").join(format!("{name}.toml"));
    if user.exists() {
        return Some(link(Source::User, user, true));
    }
    let listed = ThemeManager::discover_available_themes()
        .into_iter()
        .find(|theme| theme.name == name);
    if let Some(found) = listed
        && let Some(path) = found.path
    {
        let on_disk = path.exists();
        return Some(link(found.source, path, on_disk));
    }
    is_builtin(name).then(|| ChainLink::embedded(name))
}

/// `resolve_top` skips plugin discovery when no `themes/` directory lists the
/// name. It must still answer as the discovery listing does, whatever is
/// installed.
#[test]
#[serial]
fn resolve_top_agrees_with_the_discovery_listing_in_every_layout() {
    type Install = fn(&Layout);
    let layouts: [(&str, Install); 9] = [
        ("nothing installed", |_| {}),
        ("plugins without themes", |layout| {
            write_plugin(layout.bundled.path(), "hostname", &[], "P");
            write_plugin(&layout.config_dir().join("plugins"), "mine", &[], "P");
        }),
        ("bundled plugin theme named like a builtin", |layout| {
            write_plugin(layout.bundled.path(), "demo", &["default", "acme"], "P");
        }),
        ("user plugin theme", |layout| {
            let plugins = layout.config_dir().join("plugins");
            write_plugin(&plugins, "mine", &["text", "acme"], "P");
        }),
        ("two plugins provide the theme", |layout| {
            write_plugin(layout.bundled.path(), "alpha", &["acme"], "A");
            write_plugin(layout.bundled.path(), "beta", &["acme"], "B");
        }),
        ("plugin with a broken manifest holds the theme", |layout| {
            write_plugin(layout.bundled.path(), "broken", &["default", "acme"], "P");
            fs::write(layout.bundled.path().join("broken/plugin.toml"), "id = [").unwrap();
        }),
        ("directory without a manifest holds the theme", |layout| {
            let themes = layout.bundled.path().join("stray/themes");
            fs::create_dir_all(&themes).unwrap();
            fs::write(themes.join("default.toml"), THEME).unwrap();
            fs::write(themes.join("acme.toml"), THEME).unwrap();
        }),
        ("user file beside a plugin theme", |layout| {
            write_plugin(layout.bundled.path(), "demo", &["acme", "starship"], "P");
            write_user_theme(&layout.config_dir(), "acme");
        }),
        ("dangling user theme link beside a plugin theme", |layout| {
            let themes = layout.config_dir().join("themes");
            fs::create_dir_all(&themes).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(themes.join("gone"), themes.join("default.toml")).unwrap();
            write_plugin(layout.bundled.path(), "demo", &["default"], "P");
        }),
    ];

    let mut sources = Vec::new();
    for (label, install) in layouts {
        let layout = Layout::new();
        install(&layout);
        for name in ["default", "text", "starship", "acme", "missing"] {
            let resolved = resolve_top(name);
            assert_eq!(
                resolved,
                resolved_through_discovery(&layout.config_dir(), name),
                "{label}: theme '{name}'"
            );
            sources.push(resolved.map(|link| link.source));
        }
    }

    // The layouts reach every kind of answer, so the comparison is not vacuous.
    for wanted in [
        Some(Source::Builtin),
        Some(Source::User),
        Some(Source::Plugin {
            plugin_id: "beta".to_owned(),
        }),
        None,
    ] {
        assert!(
            sources.contains(&wanted),
            "no layout resolved to {wanted:?}"
        );
    }
}

/// A plugin theme named like a builtin outranks the embedded one; a plugin
/// discovery rejects does not.
#[test]
#[serial]
fn plugin_theme_named_like_a_builtin_replaces_it_only_from_a_valid_plugin() {
    let builtin = {
        let _layout = Layout::new();
        load_theme("default")
            .unwrap()
            .segments
            .character
            .success_symbol
    };

    let layout = Layout::new();
    write_plugin(layout.bundled.path(), "demo", &["default"], "P");
    assert_eq!(
        resolve_top("default").map(|link| link.source),
        Some(Source::Plugin {
            plugin_id: "demo".to_owned()
        })
    );
    assert_eq!(
        load_theme("default")
            .unwrap()
            .segments
            .character
            .success_symbol,
        "P"
    );

    fs::write(layout.bundled.path().join("demo/plugin.toml"), "id = [").unwrap();
    assert_eq!(
        resolve_top("default").map(|link| link.source),
        Some(Source::Builtin)
    );
    assert_eq!(
        load_theme("default")
            .unwrap()
            .segments
            .character
            .success_symbol,
        builtin
    );
}

/// A user overlay's base is looked up below the user source. Plugins are
/// discovered for that only when a plugin directory lists the base's name,
/// and the base found is the plugin's exactly when a valid plugin provides it.
#[test]
#[serial]
fn overlay_base_is_the_plugin_theme_only_when_a_valid_plugin_provides_it() {
    let chain = |name: &str| load_named_theme(name).unwrap().chain.to_string();

    let layout = Layout::new();
    let themes = layout.config_dir().join("themes");
    fs::create_dir_all(&themes).unwrap();
    fs::write(themes.join("mine.toml"), "extends = \"default\"\n").unwrap();
    // The wizard's default output: an overlay named like its base.
    fs::write(themes.join("starship.toml"), "extends = \"starship\"\n").unwrap();
    write_plugin(layout.bundled.path(), "hostname", &[], "P");
    assert_eq!(chain("mine"), "mine (user) → default (builtin)");
    assert_eq!(chain("starship"), "starship (user) → starship (builtin)");

    write_plugin(layout.bundled.path(), "demo", &["default", "starship"], "P");
    assert_eq!(chain("mine"), "mine (user) → default (plugin:demo)");
    assert_eq!(
        chain("starship"),
        "starship (user) → starship (plugin:demo)"
    );

    fs::write(layout.bundled.path().join("demo/plugin.toml"), "id = [").unwrap();
    assert_eq!(chain("mine"), "mine (user) → default (builtin)");
    assert_eq!(chain("starship"), "starship (user) → starship (builtin)");
}
