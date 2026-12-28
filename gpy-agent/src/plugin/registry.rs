//! Plugin discovery and registry construction.

use super::manifest::{
    EntryType, GpyVersion, PluginApiVersion, PluginId, PluginManifest, SegmentName,
    first_token_collision,
};
use super::script::{ScriptSegmentManifest, script_segment_manifest_path};
use super::script_trust::TrustMemo;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Cap on `plugin.toml` reads: a manifest with declared fields, config-sized.
const PLUGIN_MANIFEST_READ_CAP: usize = 65_536;

/// Source location for a discovered plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginSource {
    /// First-party metadata for built-in GPY segments.
    FirstParty,
    /// Bundled plugin distributed with GPY.
    Bundled,
    /// User-installed plugin from configuration directory.
    User,
}

impl std::fmt::Display for PluginSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::FirstParty => "first-party",
            Self::Bundled => "bundled",
            Self::User => "user",
        })
    }
}

impl PluginSource {
    /// Whose it is, in the words every command uses: `builtin` for what ships
    /// with GPY (built in or bundled), `user` for what you installed.
    #[must_use]
    pub const fn scope(self) -> &'static str {
        match self {
            Self::FirstParty | Self::Bundled => "builtin",
            Self::User => "user",
        }
    }

    const fn precedence(self) -> u8 {
        match self {
            Self::FirstParty => 0,
            Self::Bundled => 1,
            Self::User => 2,
        }
    }
}

/// A valid plugin discovered on disk.
#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    /// Parsed plugin manifest.
    pub manifest: PluginManifest,
    /// Filesystem root directory containing `plugin.toml`; `None` for first-party metadata.
    pub root: Option<PathBuf>,
    /// Plugin source location.
    pub source: PluginSource,
    /// Validated segment manifests of a `script` plugin, one per provided
    /// segment; empty for other entry types.
    pub script_segments: BTreeMap<SegmentName, ScriptSegmentManifest>,
}

impl DiscoveredPlugin {
    /// The root, or an empty path for first-party metadata.
    fn root_or_default(&self) -> PathBuf {
        self.root.clone().unwrap_or_default()
    }

    /// Load every provided segment's manifest of a `script` plugin, then
    /// apply the scripts' ownership check to `plugin.toml`, `segments/` and
    /// the segment manifests themselves.
    ///
    /// # Errors
    /// Returns the first manifest error, naming its file and key, or the first
    /// manifest another user could rewrite.
    pub fn load_script_segments(
        manifest: &PluginManifest,
        root: &Path,
    ) -> crate::Result<BTreeMap<SegmentName, ScriptSegmentManifest>> {
        Self::load_script_segments_with(manifest, root, &mut TrustMemo::default())
    }

    /// [`Self::load_script_segments`] within a pass over several plugins: a
    /// path that already passed a trust check in `memo`, such as a directory
    /// above a root the plugins share, is not inspected again.
    ///
    /// # Errors
    /// As [`Self::load_script_segments`].
    fn load_script_segments_with(
        manifest: &PluginManifest,
        root: &Path,
        memo: &mut TrustMemo,
    ) -> crate::Result<BTreeMap<SegmentName, ScriptSegmentManifest>> {
        if !matches!(manifest.entry_type, EntryType::Script) {
            return Ok(BTreeMap::new());
        }
        let by_name = manifest
            .provided_segments
            .iter()
            .map(|segment| {
                ScriptSegmentManifest::load_with(root, segment, memo)
                    .map(|loaded| (segment.clone(), loaded))
            })
            .collect::<crate::Result<BTreeMap<_, _>>>()?;
        check_manifests_not_shared(root, manifest, memo)?;
        Ok(by_name)
    }
}

/// The manifests of a `script` plugin decide what runs and with what
/// (`command`, `inputs`, `env`), so `plugin.toml`, `segments/` and each
/// `segments/<name>.toml` must stay inside the plugin root and pass
/// [`crate::plugin::check_owned_and_not_shared`], as the script and its
/// directories do. The root and its ancestors are checked when each script
/// resolves.
fn check_manifests_not_shared(
    root: &Path,
    manifest: &PluginManifest,
    memo: &mut TrustMemo,
) -> crate::Result<()> {
    let (canonical_root, checks) = memo.for_root(root)?;
    let paths = [root.join("plugin.toml"), root.join("segments")]
        .into_iter()
        .chain(
            manifest
                .provided_segments
                .iter()
                .map(|segment| script_segment_manifest_path(root, segment)),
        );
    for path in paths {
        let canonical = path.canonicalize().map_err(|e| {
            crate::Error::invalid(format!("Cannot resolve {}: {e}", path.display()))
        })?;
        if !canonical.starts_with(canonical_root) {
            return Err(crate::Error::invalid(format!(
                "{} resolves outside the plugin root",
                path.display()
            )));
        }
        checks.owned_and_not_shared(&canonical).map_err(|e| {
            crate::Error::invalid(format!("{}: {}", path.display(), super::newtype::detail(e)))
        })?;
    }
    Ok(())
}

/// A non-fatal plugin discovery/parse issue.
#[derive(Debug, Clone)]
pub struct PluginDiagnostic {
    /// Directory where the diagnostic originated.
    pub plugin_dir: PathBuf,
    /// Source root being scanned.
    pub source: PluginSource,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// Result of plugin discovery.
#[derive(Debug, Default, Clone)]
pub struct PluginDiscovery {
    /// Successfully discovered plugins after precedence resolution.
    pub plugins: Vec<DiscoveredPlugin>,
    /// Non-fatal diagnostics collected during discovery.
    pub diagnostics: Vec<PluginDiagnostic>,
}

/// Return the user plugin installation root.
///
/// # Errors
/// Returns an error when there is no config root ([`crate::paths::config_root`]).
pub fn user_plugins_dir() -> crate::Result<PathBuf> {
    Ok(crate::paths::config_root()?.join("plugins"))
}

/// Return the bundled plugin root: `GPY_BUNDLED_PLUGIN_DIR` when set (only
/// an absolute value counts), else `plugins` in the data root, where
/// `gpy setup` installs the plugins GPY ships (`username`, `hostname`).
/// `None` without either (never a relative `.local/share/gpy`): there are no
/// bundled plugins then.
#[must_use]
pub fn bundled_plugins_dir() -> Option<PathBuf> {
    crate::env_config::BUNDLED_PLUGIN_DIR
        .path()
        .or_else(|| crate::paths::data_root().map(|root| root.join(BUNDLED_PLUGINS_SOURCE_DIR)))
}

/// Directory name of the bundled plugin root under the data root.
const BUNDLED_PLUGINS_SOURCE_DIR: &str = "plugins";

/// The roots discovery scans; a root that cannot be located is skipped.
fn plugin_roots() -> Vec<(PluginSource, PathBuf)> {
    let bundled = bundled_plugins_dir().map(|dir| (PluginSource::Bundled, dir));
    let user = user_plugins_dir().ok().map(|dir| (PluginSource::User, dir));
    bundled.into_iter().chain(user).collect()
}

/// Plugin id of the built-in segment metadata.
pub const FIRST_PARTY_ID: &str = "gpy-core";

/// Metadata for the built-in segments. Every value is statically known; the
/// `first_party_manifest_*` tests pin that construction succeeds.
static FIRST_PARTY: LazyLock<DiscoveredPlugin> = LazyLock::new(|| {
    #[expect(
        clippy::expect_used,
        reason = "inputs are compile-time constants validated by tests"
    )]
    let manifest = PluginManifest {
        id: PluginId::new(FIRST_PARTY_ID).expect("first-party id is valid"),
        name: "GPY Core Segments".to_owned(),
        version: GpyVersion::new(env!("CARGO_PKG_VERSION")).expect("crate version is valid"),
        api_version: PluginApiVersion::V1,
        description: Some("First-party metadata for built-in GPY prompt segments".to_owned()),
        provided_segments: super::BUILTIN_ORDER
            .iter()
            .map(|builtin| SegmentName::new(builtin.as_str()).expect("builtin name is valid"))
            .collect(),
        entry_type: EntryType::Builtin,
        compatibility_constraints: None,
    };
    DiscoveredPlugin {
        manifest,
        root: None,
        source: PluginSource::FirstParty,
        script_segments: BTreeMap::new(),
    }
});

/// Read and parse `plugin.toml` from a plugin directory.
///
/// # Errors
/// Returns a `PluginDiagnostic` when the manifest cannot be read or parsed.
fn read_plugin_manifest(
    plugin_dir: &Path,
    source: PluginSource,
) -> std::result::Result<PluginManifest, PluginDiagnostic> {
    let manifest_path = plugin_dir.join("plugin.toml");
    let content = crate::fs_util::read_small_file(&manifest_path, PLUGIN_MANIFEST_READ_CAP)
        .map_err(|e| PluginDiagnostic {
            plugin_dir: plugin_dir.to_path_buf(),
            source,
            message: format!("Failed to read {}: {e}", manifest_path.display()),
        })?;

    PluginManifest::parse(&content).map_err(|e| PluginDiagnostic {
        plugin_dir: plugin_dir.to_path_buf(),
        source,
        message: format!("Invalid manifest {}: {e}", manifest_path.display()),
    })
}

/// Parse, validate, and register a single candidate plugin directory.
///
/// Higher-precedence sources override; same-source duplicates keep the
/// lexically smaller root and report the conflict. `memo` carries the trust
/// answers of the discovery this call is part of.
fn register_discovered_plugin(
    plugin_dir: PathBuf,
    source: PluginSource,
    winners: &mut HashMap<String, DiscoveredPlugin>,
    diagnostics: &mut Vec<PluginDiagnostic>,
    memo: &mut TrustMemo,
) {
    let manifest = match read_plugin_manifest(&plugin_dir, source) {
        Ok(manifest) => manifest,
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            return;
        }
    };

    // Unsupported entry types get a diagnostic distinct from a malformed manifest.
    if !manifest.entry_type.is_runtime_supported() {
        diagnostics.push(PluginDiagnostic {
            plugin_dir,
            source,
            message: format!(
                "Unsupported entry_type '{}' for plugin '{}': only 'script' plugins are loadable by this runtime",
                manifest.entry_type.as_str(),
                manifest.id
            ),
        });
        return;
    }

    let checked = GpyVersion::new(env!("CARGO_PKG_VERSION"))
        .and_then(|current| manifest.check_min_gpy_version(&current))
        .and_then(|()| manifest.check_no_builtin_segments())
        .and_then(|()| DiscoveredPlugin::load_script_segments_with(&manifest, &plugin_dir, memo));
    let script_segments = match checked {
        Ok(script_segments) => script_segments,
        Err(e) => {
            diagnostics.push(PluginDiagnostic {
                plugin_dir,
                source,
                message: e.to_string(),
            });
            return;
        }
    };

    let plugin_id = manifest.id.as_str().to_owned();
    let candidate = DiscoveredPlugin {
        manifest,
        root: Some(plugin_dir),
        source,
        script_segments,
    };

    let Some(existing) = winners.get(&plugin_id) else {
        winners.insert(plugin_id, candidate);
        return;
    };

    let candidate_precedence = candidate.source.precedence();
    let existing_precedence = existing.source.precedence();
    if candidate_precedence > existing_precedence {
        // user > bundled > first-party.
        winners.insert(plugin_id, candidate);
    } else if candidate_precedence == existing_precedence {
        // Same source: the lexically smaller root was visited first; keep it.
        diagnostics.push(PluginDiagnostic {
            plugin_dir: candidate.root_or_default(),
            source,
            message: format!(
                "Duplicate plugin id '{plugin_id}': keeping '{}', ignoring '{}'",
                existing.root_or_default().display(),
                candidate.root_or_default().display()
            ),
        });
    }
}

fn discover_plugins_in_roots(roots: &[(PluginSource, PathBuf)]) -> PluginDiscovery {
    let mut winners: HashMap<String, DiscoveredPlugin> = HashMap::from([(
        FIRST_PARTY_ID.to_owned(),
        LazyLock::force(&FIRST_PARTY).clone(),
    )]);
    let mut diagnostics = Vec::new();
    // One memo for the whole discovery: plugins under one root, and the
    // bundled and user roots, share most of the directories above them.
    let mut memo = TrustMemo::default();

    for (source, root) in roots {
        if !root.exists() {
            continue;
        }
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(e) => {
                diagnostics.push(PluginDiagnostic {
                    plugin_dir: root.clone(),
                    source: *source,
                    message: format!("Failed to read plugin root {}: {e}", root.display()),
                });
                continue;
            }
        };

        // Sorted so the winner never depends on `read_dir` order.
        let mut plugin_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && path.join("plugin.toml").exists())
            .collect();
        plugin_dirs.sort();

        for plugin_dir in plugin_dirs {
            register_discovered_plugin(
                plugin_dir,
                *source,
                &mut winners,
                &mut diagnostics,
                &mut memo,
            );
        }
    }

    let mut sorted: Vec<DiscoveredPlugin> = winners.into_values().collect();
    sorted.sort_by(|a, b| a.manifest.id.as_str().cmp(b.manifest.id.as_str()));
    let plugins = reject_segment_clashes(sorted, &mut diagnostics);

    PluginDiscovery {
        plugins,
        diagnostics,
    }
}

/// Accept plugins one at a time (first-party, then user, then bundled; by id
/// within a source) and drop each one that provides a segment name an accepted
/// plugin owns, or whose shell variable token one already uses: loading both
/// would let one segment's file and styles shadow the other's. Each drop is a
/// diagnostic.
///
/// Only an accepted plugin claims anything, so a dropped one never takes
/// another down with it. Every consumer (`gpy segments`, `doctor`,
/// `gpy prompt`) then sees one provider per name instead of each picking its own.
fn reject_segment_clashes(
    mut plugins: Vec<DiscoveredPlugin>,
    diagnostics: &mut Vec<PluginDiagnostic>,
) -> Vec<DiscoveredPlugin> {
    // Stable, so the id order the caller sorted by holds within a source.
    plugins.sort_by_key(|plugin| {
        (
            plugin.source != PluginSource::FirstParty,
            Reverse(plugin.source.precedence()),
        )
    });
    let mut accepted: Vec<DiscoveredPlugin> = Vec::with_capacity(plugins.len());
    for plugin in plugins {
        match segment_clash(&plugin, &accepted) {
            None => accepted.push(plugin),
            Some(message) => diagnostics.push(PluginDiagnostic {
                plugin_dir: plugin.root.unwrap_or_default(),
                source: plugin.source,
                message,
            }),
        }
    }
    accepted.sort_by(|a, b| a.manifest.id.as_str().cmp(b.manifest.id.as_str()));
    accepted
}

/// Why `plugin` cannot load beside the `accepted` ones, a clash of names
/// before one of tokens; `None` when it can.
fn segment_clash(plugin: &DiscoveredPlugin, accepted: &[DiscoveredPlugin]) -> Option<String> {
    let owner_of = |segment: &SegmentName| {
        accepted
            .iter()
            .find(|earlier| earlier.manifest.provided_segments.contains(segment))
    };
    let id = &plugin.manifest.id;
    let provided = &plugin.manifest.provided_segments;
    if let Some((segment, owner)) = provided
        .iter()
        .find_map(|segment| owner_of(segment).map(|owner| (segment, owner)))
    {
        let (name, owner_id) = (segment.as_str(), &owner.manifest.id);
        return Some(if owner.source == plugin.source {
            format!(
                "Plugin '{id}' ignored: segment '{name}' is also provided by plugin '{owner_id}'"
            )
        } else {
            format!(
                "Plugin '{id}' ignored: segment '{name}' is provided by {} plugin '{owner_id}'",
                owner.source
            )
        });
    }
    let claimed = accepted
        .iter()
        .flat_map(|earlier| earlier.manifest.provided_segments.iter());
    let collision = first_token_collision(claimed.chain(provided))?;
    let owner =
        owner_of(&collision.first).map_or("another plugin", |earlier| earlier.manifest.id.as_str());
    Some(format!(
        "Plugin '{id}' ignored: {collision} (segment '{}' comes from plugin '{owner}')",
        collision.first
    ))
}

/// Discover plugins from bundled and user plugin roots.
///
/// Deterministic: precedence user > bundled > first-party, same-source
/// duplicates resolve lexically, output is sorted by id, a plugin providing a
/// built-in segment name is dropped with a diagnostic, and so is one providing
/// a segment name or shell variable token a loaded plugin already uses (user
/// over bundled, else smaller id).
#[must_use]
pub fn discover_plugins() -> PluginDiscovery {
    let discover = || {
        let _tally = crate::profiling::Tally::start(crate::profiling::Tallied::PluginDiscovery);
        discover_plugins_in_roots(&plugin_roots())
    };
    // Only `gpy prompt` opens a pass, and it is built for Unix alone.
    #[cfg(unix)]
    return in_pass(discover);
    #[cfg(not(unix))]
    return discover();
}

/// Where the [`DiscoveryPass`] of a thread stands.
#[cfg(unix)]
enum PassState {
    /// No pass is open: every call discovers.
    Closed,
    /// A pass is open and has not discovered yet.
    Open,
    /// What the open pass discovered.
    Discovered(PluginDiscovery),
}

#[cfg(unix)]
thread_local! {
    static PASS: std::cell::RefCell<PassState> = const { std::cell::RefCell::new(PassState::Closed) };
}

/// While one is held, [`discover_plugins`] on this thread reads every
/// manifest once and answers again from that. For `gpy prompt`, which draws
/// one prompt and ends, and asks both for its script segments and for a
/// theme a plugin provides. Everything longer-lived discovers afresh.
#[cfg(unix)]
pub(crate) struct DiscoveryPass {
    /// Whether this value opened the pass, and so closes it.
    opened: bool,
}

#[cfg(unix)]
impl DiscoveryPass {
    /// Open a pass on this thread, unless one is open.
    pub(crate) fn begin() -> Self {
        let opened = PASS.with(|cell| {
            let mut state = cell.borrow_mut();
            let closed = matches!(*state, PassState::Closed);
            if closed {
                *state = PassState::Open;
            }
            closed
        });
        Self { opened }
    }
}

#[cfg(unix)]
impl Drop for DiscoveryPass {
    fn drop(&mut self) {
        if self.opened {
            PASS.with(|cell| *cell.borrow_mut() = PassState::Closed);
        }
    }
}

/// `discover()`, or within a [`DiscoveryPass`] what it returned the first
/// time. No borrow is held while it runs.
#[cfg(unix)]
fn in_pass(discover: impl FnOnce() -> PluginDiscovery) -> PluginDiscovery {
    let known = PASS.with(|cell| match &*cell.borrow() {
        PassState::Discovered(known) => Some(known.clone()),
        PassState::Closed | PassState::Open => None,
    });
    if let Some(discovered) = known {
        return discovered;
    }
    let discovered = discover();
    PASS.with(|cell| {
        let mut state = cell.borrow_mut();
        if matches!(*state, PassState::Open) {
            *state = PassState::Discovered(discovered.clone());
        }
    });
    discovered
}

/// Every directory directly under a plugin root, listed without reading a
/// manifest. Each discovered plugin's root is one of them, so a file none of
/// them holds is a file no plugin provides.
pub(crate) fn candidate_dirs() -> impl Iterator<Item = PathBuf> {
    plugin_roots().into_iter().flat_map(|(_, root)| {
        std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// Within a pass the manifests are read once; outside one, and once it
    /// has ended, every call reads them.
    #[cfg(unix)]
    #[test]
    fn a_discovery_pass_discovers_once() {
        let runs = std::cell::Cell::new(0_u32);
        let discover = || {
            runs.set(runs.get().saturating_add(1));
            PluginDiscovery::default()
        };

        drop(in_pass(discover));
        drop(in_pass(discover));
        assert_eq!(runs.get(), 2, "no pass is open");

        let pass = DiscoveryPass::begin();
        let nested = DiscoveryPass::begin();
        drop(in_pass(discover));
        drop(nested);
        drop(in_pass(discover));
        assert_eq!(
            runs.get(),
            3,
            "a pass is open, and a nested one ends nothing"
        );

        drop(pass);
        drop(in_pass(discover));
        assert_eq!(runs.get(), 4, "the pass has ended");
    }

    fn valid_manifest(id: &str) -> String {
        format!(
            r#"
id = "{id}"
name = "{id}"
version = "0.1.0"
api_version = "v1"
provided_segments = ["{id}"]
entry_type = "script"
"#
        )
    }

    fn command_manifest(id: &str) -> String {
        format!(
            r#"
id = "{id}"
name = "{id}"
version = "0.1.0"
api_version = "v1"
provided_segments = ["{id}"]
entry_type = "command"
"#
        )
    }

    /// Write `plugin.toml` and, for a parseable script manifest, a minimal
    /// `segments/<name>.toml` plus `run.sh` per provided segment.
    fn write_plugin(root: &Path, dir_name: &str, manifest: &str) {
        let plugin_dir = root.join(dir_name);
        fs::create_dir_all(plugin_dir.join("segments")).expect("create plugin dir");
        fs::write(plugin_dir.join("plugin.toml"), manifest).expect("write manifest");
        let Ok(parsed) = PluginManifest::parse(manifest) else {
            return;
        };
        if parsed.entry_type != EntryType::Script {
            return;
        }
        fs::write(plugin_dir.join("run.sh"), "echo hi\n").expect("write script");
        for segment in &parsed.provided_segments {
            fs::write(
                plugin_dir.join("segments").join(format!("{segment}.toml")),
                "command = \"run.sh\"\n",
            )
            .expect("write segment manifest");
        }
    }

    #[test]
    fn discover_plugins_same_source_duplicate_is_deterministic() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        // Created in reverse lexical order to prove independence from read_dir order.
        write_plugin(&root, "z-dup", &valid_manifest("demo"));
        write_plugin(&root, "a-dup", &valid_manifest("demo"));

        let roots = vec![(PluginSource::User, root)];
        let discovery = discover_plugins_in_roots(&roots);

        let demo = discovery
            .plugins
            .iter()
            .find(|plugin| plugin.manifest.id.as_str() == "demo")
            .expect("demo discovered");
        assert!(
            demo.root
                .as_deref()
                .is_some_and(|dir| dir.ends_with("a-dup")),
        );
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("Duplicate plugin id 'demo'")
                    && diagnostic.message.contains("z-dup")
            }),
            "expected a duplicate diagnostic naming the ignored directory"
        );
    }

    #[test]
    fn discover_plugins_rejects_unsupported_entry_type() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        write_plugin(&root, "cmd", &command_manifest("cmd-demo"));

        let roots = vec![(PluginSource::User, root)];
        let discovery = discover_plugins_in_roots(&roots);

        assert!(
            !discovery
                .plugins
                .iter()
                .any(|plugin| plugin.manifest.id.as_str() == "cmd-demo"),
            "command plugin must not be registered as discoverable"
        );
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| diagnostic
                .message
                .contains("Unsupported entry_type 'command'")),
            "expected an unsupported-entry-type diagnostic"
        );
    }

    #[test]
    fn discover_plugins_rejects_removed_file_entry_type_with_a_pointer() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        let manifest = valid_manifest("old-fish").replace("\"script\"", "\"file\"");
        write_plugin(&root, "old-fish", &manifest);

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        assert!(
            !discovery
                .plugins
                .iter()
                .any(|plugin| plugin.manifest.id.as_str() == "old-fish")
        );
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| diagnostic.message.contains(
                "plugin 'old-fish': entry_type \"file\" (Fish .fish plugins) is no longer supported; \
                 rewrite it as a script plugin (entry_type = \"script\"), see docs/dev/plugins.md"
            )),
            "{:?}",
            discovery.diagnostics
        );
    }

    #[test]
    fn discover_plugins_rejects_unmet_min_gpy_version() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        let manifest = format!(
            "{}\n[compatibility_constraints]\nmin_gpy_version = \"999.0.0\"\n",
            valid_manifest("future")
        );
        write_plugin(&root, "future", &manifest);

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        assert!(
            !discovery
                .plugins
                .iter()
                .any(|plugin| plugin.manifest.id.as_str() == "future"),
            "a plugin needing a newer GPY must not load"
        );
        assert!(
            discovery
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("requires GPY 999.0.0")),
            "expected a min_gpy_version diagnostic"
        );
    }

    #[test]
    fn discover_plugins_rejects_builtin_segment_names() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        let manifest = valid_manifest("shadow").replace(r#"["shadow"]"#, r#"["git"]"#);
        write_plugin(&root, "shadow", &manifest);

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        assert!(
            !discovery
                .plugins
                .iter()
                .any(|plugin| plugin.manifest.id.as_str() == "shadow"),
            "a plugin claiming a built-in name must not load"
        );
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| diagnostic
                .message
                .contains("'git', the name of a built-in segment")),
            "expected a built-in name diagnostic: {:?}",
            discovery.diagnostics
        );
    }

    #[test]
    fn discover_plugins_loads_script_segments_or_reports_them() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        for id in ["good", "bad"] {
            write_plugin(&root, id, &valid_manifest(id));
        }
        fs::write(
            root.join("good/segments/good.toml"),
            "command = \"run.sh\"\ninputs = [\"pwd\"]\n",
        )
        .expect("good manifest");
        fs::write(
            root.join("bad/segments/bad.toml"),
            "command = \"run.sh\"\nenv = [\"a-b\"]\n",
        )
        .expect("bad manifest");

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        let good = discovery
            .plugins
            .iter()
            .find(|plugin| plugin.manifest.id.as_str() == "good")
            .expect("good script plugin discovered");
        let segment = good
            .script_segments
            .get(&SegmentName::new("good").unwrap())
            .expect("segment manifest loaded");
        assert_eq!(segment.cache_scope(), super::super::CacheScope::Folder);
        assert!(
            !discovery
                .plugins
                .iter()
                .any(|plugin| plugin.manifest.id.as_str() == "bad")
        );
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("bad.toml") && diagnostic.message.contains("a-b")
            }),
            "{:?}",
            discovery.diagnostics
        );
    }

    /// `plugin.toml`, `segments/` and `segments/<name>.toml` choose what runs,
    /// so each one that others can write drops the plugin, as a shared script
    /// would.
    #[cfg(unix)]
    #[test]
    fn discover_plugins_rejects_shared_script_manifests() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        write_plugin(&root, "demo", &valid_manifest("demo"));
        let dir = root.join("demo");
        fs::write(dir.join("segments/demo.toml"), "command = \"run.sh\"\n").expect("manifest");
        let set_mode = |relative: &str, mode: u32| {
            fs::set_permissions(dir.join(relative), fs::Permissions::from_mode(mode))
                .expect("chmod");
        };
        for (relative, mode) in [("", 0o755), ("segments", 0o755)] {
            set_mode(relative, mode);
        }
        for relative in ["plugin.toml", "segments/demo.toml"] {
            set_mode(relative, 0o644);
        }
        let roots = [(PluginSource::User, root)];
        let loads = || {
            discover_plugins_in_roots(&roots)
                .plugins
                .iter()
                .any(|plugin| plugin.manifest.id.as_str() == "demo")
        };
        assert!(loads(), "a private plugin loads");

        for (relative, shared, private) in [
            ("plugin.toml", 0o664, 0o644),
            ("segments", 0o775, 0o755),
            ("segments/demo.toml", 0o666, 0o644),
        ] {
            set_mode(relative, shared);
            let discovery = discover_plugins_in_roots(&roots);
            assert!(!loads(), "{relative} shared: the plugin must not load");
            assert!(
                discovery
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.message.contains("group- or world-writable")),
                "{relative}: {:?}",
                discovery.diagnostics
            );
            set_mode(relative, private);
        }
        assert!(loads(), "restoring the modes loads it again");
    }

    /// Ids of the discovered plugins other than the first-party metadata.
    fn loaded_ids(discovery: &PluginDiscovery) -> Vec<&str> {
        discovery
            .plugins
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .filter(|id| *id != FIRST_PARTY_ID)
            .collect()
    }

    /// Whether a diagnostic for the plugin directory named `dir_name` holds `text`.
    fn has_diagnostic(discovery: &PluginDiscovery, dir_name: &str, text: &str) -> bool {
        discovery.diagnostics.iter().any(|diagnostic| {
            diagnostic.plugin_dir.ends_with(dir_name) && diagnostic.message.contains(text)
        })
    }

    /// Plugins under one root share every directory above it, so one there
    /// that others could replace drops each plugin with a diagnostic of its
    /// own, and making it private again loads them all.
    #[cfg(unix)]
    #[test]
    fn discover_plugins_rejects_every_plugin_under_a_replaceable_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().expect("tempdir");
        let shared = temp.path().join("shared");
        let root = shared.join("plugins");
        for id in ["first", "second"] {
            write_plugin(&root, id, &valid_manifest(id));
        }
        let roots = [(PluginSource::User, root)];
        let set_mode = |mode: u32| {
            fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).expect("chmod");
        };

        set_mode(0o755);
        let private = discover_plugins_in_roots(&roots);
        assert_eq!(
            loaded_ids(&private),
            ["first", "second"],
            "{:?}",
            private.diagnostics
        );

        set_mode(0o777);
        let exposed = discover_plugins_in_roots(&roots);
        assert!(loaded_ids(&exposed).is_empty(), "{:?}", exposed.plugins);
        for id in ["first", "second"] {
            assert!(
                has_diagnostic(&exposed, id, "without the sticky bit"),
                "{id}: {:?}",
                exposed.diagnostics
            );
        }

        set_mode(0o755);
        let restored = discover_plugins_in_roots(&roots);
        assert_eq!(
            loaded_ids(&restored),
            ["first", "second"],
            "{:?}",
            restored.diagnostics
        );
    }

    /// A plugin is judged by its own files: beside a private neighbour under
    /// the same root, the one whose script others can write is still dropped,
    /// and only that one.
    #[cfg(unix)]
    #[test]
    fn discover_plugins_rejects_only_the_plugin_whose_script_is_shared() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        for id in ["private", "shared"] {
            write_plugin(&root, id, &valid_manifest(id));
        }
        fs::set_permissions(
            root.join("shared").join("run.sh"),
            fs::Permissions::from_mode(0o666),
        )
        .expect("chmod");

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        assert_eq!(
            loaded_ids(&discovery),
            ["private"],
            "{:?}",
            discovery.diagnostics
        );
        assert!(
            has_diagnostic(&discovery, "shared", "group- or world-writable"),
            "{:?}",
            discovery.diagnostics
        );
    }

    /// A directory may sit above one plugin root and be another plugin's
    /// root. Above a root a sticky world-writable directory is acceptable;
    /// as a root it is not, even after it was accepted from above.
    #[cfg(unix)]
    #[test]
    fn discover_plugins_rejects_a_writable_root_already_accepted_as_an_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().expect("tempdir");
        let outer_root = temp.path().join("plugins");
        write_plugin(&outer_root, "outer", &valid_manifest("outer"));
        let inner_root = outer_root.join("outer").join("nested");
        write_plugin(&inner_root, "inner", &valid_manifest("inner"));
        fs::set_permissions(outer_root.join("outer"), fs::Permissions::from_mode(0o1777))
            .expect("chmod");

        // The nested root is scanned first, so `outer` is first seen from above.
        let discovery = discover_plugins_in_roots(&[
            (PluginSource::Bundled, inner_root),
            (PluginSource::User, outer_root),
        ]);

        assert_eq!(
            loaded_ids(&discovery),
            ["inner"],
            "{:?}",
            discovery.diagnostics
        );
        assert!(
            has_diagnostic(&discovery, "outer", "group- or world-writable"),
            "{:?}",
            discovery.diagnostics
        );
    }

    #[test]
    fn discover_plugins_drops_later_plugin_with_colliding_segment_token() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        let manifest = |id: &str, segment: &str| {
            valid_manifest(id).replace(
                &format!("provided_segments = [\"{id}\"]"),
                &format!("provided_segments = [\"{segment}\"]"),
            )
        };
        write_plugin(&root, "first", &manifest("aaa-ctx", "k8s-ctx"));
        write_plugin(&root, "second", &manifest("zzz-ctx", "k8s_ctx"));

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        let ids: Vec<&str> = discovery
            .plugins
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        assert!(ids.contains(&"aaa-ctx"), "earlier plugin kept: {ids:?}");
        assert!(
            !ids.contains(&"zzz-ctx"),
            "colliding plugin dropped: {ids:?}"
        );
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| {
                diagnostic.plugin_dir.ends_with("second")
                    && diagnostic.message.contains("k8s-ctx")
                    && diagnostic.message.contains("k8s_ctx")
            }),
            "expected a collision diagnostic naming both segments: {:?}",
            discovery.diagnostics
        );
    }

    fn provides(id: &str, segment: &str) -> String {
        valid_manifest(id).replace(
            &format!("provided_segments = [\"{id}\"]"),
            &format!("provided_segments = [\"{segment}\"]"),
        )
    }

    #[test]
    fn discover_plugins_user_plugin_owns_a_segment_name_over_bundled() {
        let temp = TempDir::new().expect("tempdir");
        let bundled = temp.path().join("bundled");
        let user = temp.path().join("user");
        write_plugin(&bundled, "zzz", &provides("zzz", "demo"));
        write_plugin(&user, "zzz2", &provides("zzz2", "demo"));

        let discovery = discover_plugins_in_roots(&[
            (PluginSource::Bundled, bundled),
            (PluginSource::User, user),
        ]);

        let ids: Vec<&str> = discovery
            .plugins
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        assert_eq!(ids, [FIRST_PARTY_ID, "zzz2"]);
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| {
                diagnostic.source == PluginSource::Bundled
                    && diagnostic.message.contains("demo")
                    && diagnostic.message.contains("zzz2")
            }),
            "{:?}",
            discovery.diagnostics
        );
    }

    #[test]
    fn discover_plugins_drops_a_same_source_plugin_providing_a_taken_segment_name() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("user");
        write_plugin(&root, "aaa", &provides("aaa", "demo"));
        write_plugin(&root, "zzz", &provides("zzz", "demo"));

        let discovery = discover_plugins_in_roots(&[(PluginSource::User, root)]);

        let ids: Vec<&str> = discovery
            .plugins
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        assert!(ids.contains(&"aaa") && !ids.contains(&"zzz"), "{ids:?}");
        assert!(
            discovery.diagnostics.iter().any(|diagnostic| {
                diagnostic.plugin_dir.ends_with("zzz")
                    && diagnostic.message.contains("demo")
                    && diagnostic.message.contains("aaa")
            }),
            "{:?}",
            discovery.diagnostics
        );
    }

    #[test]
    fn an_ignored_plugin_does_not_take_a_segment_from_a_bundled_one() {
        let temp = TempDir::new().expect("tempdir");
        let user = temp.path().join("user");
        let bundled = temp.path().join("bundled");
        write_plugin(&user, "aaa", &provides("aaa", "my-seg"));
        write_plugin(
            &user,
            "zz",
            &valid_manifest("zz").replace("[\"zz\"]", "[\"hostname\", \"my_seg\"]"),
        );
        write_plugin(&bundled, "hostname", &valid_manifest("hostname"));

        let discovery = discover_plugins_in_roots(&[
            (PluginSource::Bundled, bundled),
            (PluginSource::User, user),
        ]);

        assert_eq!(loaded_ids(&discovery), ["aaa", "hostname"]);
        assert_eq!(
            discovery.diagnostics.len(),
            1,
            "{:?}",
            discovery.diagnostics
        );
        assert!(has_diagnostic(&discovery, "zz", "my_seg"));
    }

    #[test]
    fn a_user_plugin_wins_a_token_collision_over_a_bundled_one() {
        let temp = TempDir::new().expect("tempdir");
        let user = temp.path().join("user");
        let bundled = temp.path().join("bundled");
        write_plugin(&bundled, "aaa", &provides("aaa", "x-y"));
        write_plugin(&user, "zzz", &provides("zzz", "x_y"));

        let discovery = discover_plugins_in_roots(&[
            (PluginSource::Bundled, bundled),
            (PluginSource::User, user),
        ]);

        assert_eq!(loaded_ids(&discovery), ["zzz"]);
        assert!(has_diagnostic(&discovery, "aaa", "x_y"));
    }

    #[test]
    fn discover_plugins_orders_results_by_id() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        for id in ["zeta", "alpha", "mike"] {
            write_plugin(&root, id, &valid_manifest(id));
        }
        let roots = vec![(PluginSource::User, root)];
        let discovery = discover_plugins_in_roots(&roots);

        let ids: Vec<&str> = discovery
            .plugins
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(
            ids, sorted,
            "plugins must be ordered by id for stable display"
        );
    }

    #[test]
    fn discover_plugins_skips_missing_roots() {
        let discovery = discover_plugins_in_roots(&[]);
        assert_eq!(discovery.plugins.len(), 1);
        let first = discovery.plugins.first().expect("first-party plugin");
        assert_eq!(first.source, PluginSource::FirstParty);
    }

    #[test]
    fn discover_plugins_collects_invalid_manifest_diagnostics() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().join("gpy").join("plugins");
        let plugin_dir = root.join("bad");
        fs::create_dir_all(&plugin_dir).expect("create plugin dir");
        fs::write(plugin_dir.join("plugin.toml"), "id =").expect("write invalid manifest");

        let roots = vec![(PluginSource::User, root)];
        let discovery = discover_plugins_in_roots(&roots);
        assert_eq!(discovery.plugins.len(), 1);
        let first = discovery
            .plugins
            .first()
            .expect("first-party metadata plugin should be present");
        assert_eq!(first.source, PluginSource::FirstParty);
        assert_eq!(discovery.diagnostics.len(), 1);
    }

    #[test]
    fn discover_plugins_user_precedence_over_bundled() {
        let user_temp = TempDir::new().expect("tempdir");
        let bundled_temp = TempDir::new().expect("tempdir");

        let user_plugins = user_temp.path().join("gpy").join("plugins");
        write_plugin(&user_plugins, "demo", &valid_manifest("demo"));
        write_plugin(bundled_temp.path(), "demo", &valid_manifest("demo"));

        let roots = vec![
            (PluginSource::Bundled, bundled_temp.path().to_path_buf()),
            (
                PluginSource::User,
                user_temp.path().join("gpy").join("plugins"),
            ),
        ];
        let discovery = discover_plugins_in_roots(&roots);
        let demo = discovery
            .plugins
            .iter()
            .find(|plugin| plugin.manifest.id.as_str() == "demo")
            .expect("demo plugin discovered");
        assert_eq!(demo.source, PluginSource::User);
    }

    #[test]
    fn discover_plugins_includes_first_party_builtins_metadata() {
        let discovery = discover_plugins_in_roots(&[]);
        let first_party = discovery
            .plugins
            .iter()
            .find(|plugin| plugin.manifest.id.as_str() == FIRST_PARTY_ID)
            .expect("first-party metadata plugin should be present");

        let provided: Vec<String> = first_party
            .manifest
            .provided_segments
            .iter()
            .map(ToString::to_string)
            .collect();
        for segment in [
            "clock",
            "duration",
            "language",
            "directory",
            "git",
            "status",
        ] {
            assert!(
                provided.contains(&segment.to_owned()),
                "first-party metadata should include '{segment}'"
            );
        }
    }

    #[test]
    fn first_party_manifest_provides_exactly_the_builtin_segments() {
        let provided: Vec<String> = FIRST_PARTY
            .manifest
            .provided_segments
            .iter()
            .map(ToString::to_string)
            .collect();
        let builtin: Vec<String> = crate::plugin::BUILTIN_ORDER
            .iter()
            .map(|segment| segment.as_str().to_owned())
            .collect();
        assert_eq!(provided, builtin);
    }
}
