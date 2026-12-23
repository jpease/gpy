//! Classification below registered reload paths.

use super::{FileEvent, ReloadKind, WatchRegistry, should_trigger_update};
use std::assert_matches;
use std::path::{Path, PathBuf};

/// Everything below a registered config directory is a config change, except
/// `gpy/themes`, which stays with the theme watcher, and git metadata; the
/// nearest registration decides, and none is left once it is dropped.
#[test]
fn registered_reload_paths_classify_what_lies_below_them() {
    let registry = WatchRegistry::new();
    let config = Path::new("/home/u/.config/gpy");
    let spellings = registry.register_reload_path(config, ReloadKind::Config);
    let theme_dir = config.join("plugins/linked/themes");
    let theme_spellings = registry.register_reload_path(&theme_dir, ReloadKind::Theme);
    let event_for =
        |path: PathBuf| should_trigger_update(&path, &registry).map(|pending| pending.event);

    for below in ["palettes/p.toml", "plugins/demo/themes/base.toml", "build"] {
        assert_matches!(
            event_for(config.join(below)),
            Some(FileEvent::Config { .. }),
            "{below}"
        );
    }
    assert_matches!(
        event_for(config.to_path_buf()),
        Some(FileEvent::Config { .. })
    );
    assert_matches!(
        event_for(config.join("themes/t.toml")),
        Some(FileEvent::Theme { .. })
    );
    assert_matches!(
        event_for(theme_dir.join("base.toml")),
        Some(FileEvent::Theme { .. })
    );
    assert_matches!(
        event_for(config.join(".git/index")),
        Some(FileEvent::Git { .. })
    );
    assert_matches!(event_for(config.join(".git/COMMIT_EDITMSG")), None);
    assert_matches!(
        event_for(PathBuf::from("/home/u/.config/other/p.toml")),
        None
    );
    assert_matches!(event_for(config.join("agent.log")), None);

    for spelling in spellings.iter().chain(&theme_spellings) {
        registry.unregister_reload_path(spelling);
    }
    assert_matches!(event_for(config.join("palettes/p.toml")), None);
}
