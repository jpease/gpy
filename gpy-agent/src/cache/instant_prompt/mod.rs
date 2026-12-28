//! Instant prompt caching: shells read pre-rendered prompts the daemon keeps fresh.
//!
//! Files live in `~/.cache/gpy/instant-prompts/{key}.{variant}.{token}.{ext}`
//! ([`CacheFileName`]): `{key}` from [`path_to_cache_key`], chunked into
//! directories when long, `{variant}` the segment and its position, `{token}`
//! the [`prev_bg_token`] (the ANSI bakes in the `fg:prev_bg` chevron), `{ext}`
//! the [`PromptDialect::cache_ext`]. The `git_bg` variant holds the colour the git
//! pill leaves for the next chevron, in the dialect's shell spelling, and
//! `lang_bg` the colour the last language pill leaves. Language files are
//! rendered per reader ([`lang`]).

mod epoch;
pub(crate) mod files;
mod key;
mod lang;
mod name;
mod sweep;
#[cfg(any(test, feature = "test-support"))]
mod test_dir;

use crate::cache::bounded::{
    INSTANT_PROMPT_KEY_CAPACITY, INSTANT_PROMPT_LAST_WRITTEN_CAPACITY, evict_to_capacity,
};
use crate::ci::board::CiBoard;
use crate::config::Config;
use crate::debug_log;
use crate::formatter::{Formatter, PromptDialect, PromptFormatter, RenderContext, SegmentPosition};
use crate::git::RepositoryStatus;
use crate::ipc::Response;
use crate::shell::Shell;
use crate::sync_ext::{MutexExt, RwLockExt};
use crate::template::{Color, Palette, parse_color};
use crate::theme::export::resolve_shell_color;
use crate::theme::{GitState, ThemeConfig};
use crate::{Error, Result};
pub use epoch::{CachedDetection, CachedStatus};
use epoch::{GitRendering, RenderEpoch, WriteGate};
use files::{create_private_dir, get_instant_cache_dir, write_atomic};
use key::{NAME_MAX_BYTES, cache_file_parts, find_project_root, path_to_cache_key};
pub use lang::{LANG_MARKER_EMPTY, LanguageReaders};
pub use name::LangScope;
use name::{
    CacheFileName, CacheKind, NO_PREV_BG_TOKEN, SEGMENT_POSITIONS, parse_cache_file_name,
    prev_bg_token,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;
use sweep::{clear_unrefreshable_files, prune_stale_entries, remove_git_files};

/// Maximum distinct `prev_bg` render contexts tracked per repository.
const MAX_PREV_BG_CONTEXTS_PER_KEY: usize = 16;

/// Insertion-ordered `prev_bg` contexts of one key (`None` = context-free),
/// with the key's use-recency tick.
struct Contexts {
    list: Vec<Option<String>>,
    /// The virtualenvs the key's language readers forwarded (`None` = a
    /// shell forwarding none), least recently seen first; see [`lang`].
    venvs: Vec<Option<String>>,
    tick: u64,
}

/// Contexts per key plus the tick counter that orders keys for eviction.
struct SeenContexts {
    entries: HashMap<String, Contexts>,
    tick: u64,
}

/// Content last written to one cache file, with its write-recency tick and
/// the render epoch it was last written or confirmed unchanged in.
struct Written {
    content: String,
    tick: u64,
    generation: u64,
}

/// Write records plus the tick counter that orders them for eviction, and
/// the render epoch checked git writes must belong to.
struct LastWritten {
    entries: HashMap<String, Written>,
    tick: u64,
    /// Here so that checking a write against it and making the write are one step.
    epoch: RenderEpoch,
}

impl LastWritten {
    /// Advance and return the write-recency tick.
    const fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }
}

/// Manager for instant-prompt cache files.
pub struct InstantPromptCache {
    cache_dir: PathBuf,
    /// Content and write-recency tick per [`CacheFileName`] (unchunked key).
    /// Invariant: `content` equals the file's content.
    last_written: Mutex<LastWritten>,
    /// Most records `last_written` keeps before the least recently written go.
    last_written_capacity: usize,
    /// `prev_bg` contexts seen per key; background writers refresh all of them.
    seen_contexts: RwLock<SeenContexts>,
    /// Keys whose filename cannot fit `NAME_MAX` even chunked; logged once each.
    unwritable_keys: Mutex<HashSet<String>>,
    /// Repos whose git caches [`Self::remove_git`] dropped, by cache key, with
    /// the root each key names. Git writes for these keys are skipped until
    /// [`Self::release_git_suppression`] or
    /// [`Self::release_git_suppression_for`] lets them through again, so a
    /// write already in flight when the repo was excluded cannot republish it.
    /// Locked only while `last_written` is held.
    suppressed_git: Mutex<HashMap<String, PathBuf>>,
    /// CI results, drawn into the git entries; see [`Self::ci`].
    ci: Arc<CiBoard>,
    /// Temp directory backing `cache_dir` for [`Self::new_for_test`]; removed on drop.
    #[cfg(any(test, feature = "test-support"))]
    _temp_dir: Option<test_dir::TestDir>,
    /// Run once after the writes of the next language publish attempt,
    /// before its end check, so a test can interleave another writer there.
    #[cfg(test)]
    after_language_writes: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl InstantPromptCache {
    fn with_dir(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            last_written: Mutex::new(LastWritten {
                entries: HashMap::new(),
                tick: 0,
                epoch: RenderEpoch::default(),
            }),
            seen_contexts: RwLock::new(SeenContexts {
                entries: HashMap::new(),
                tick: 0,
            }),
            unwritable_keys: Mutex::new(HashSet::new()),
            suppressed_git: Mutex::new(HashMap::new()),
            ci: Arc::default(),
            last_written_capacity: INSTANT_PROMPT_LAST_WRITTEN_CAPACITY,
            #[cfg(any(test, feature = "test-support"))]
            _temp_dir: None,
            #[cfg(test)]
            after_language_writes: Mutex::new(None),
        }
    }

    /// Bound the write records at `capacity`, so eviction tests need not write
    /// [`INSTANT_PROMPT_LAST_WRITTEN_CAPACITY`] files.
    #[cfg(test)]
    const fn with_last_written_capacity(mut self, capacity: usize) -> Self {
        self.last_written_capacity = capacity;
        self
    }

    /// Create a new instant-prompt cache manager.
    /// # Errors
    /// Returns an error naming the cache directory if it cannot be created.
    pub fn new() -> Result<Self> {
        let cache_dir = get_instant_cache_dir()?;
        create_private_dir(&cache_dir).map_err(|e| Error::Agent {
            message: format!(
                "cannot create instant-prompt cache directory {}",
                cache_dir.display()
            ),
            source: Some(Box::new(e)),
        })?;
        let cache = Self::with_dir(cache_dir);
        // Best-effort, never blocks startup.
        cache.sweep_stale_entries();
        Ok(cache)
    }

    /// Remove entries unused for 14 days and orphaned temp files; run at
    /// startup and periodically by the agent, so a long-lived agent does not
    /// keep every visited directory's files until it restarts. Best-effort.
    /// A swept file a write record still names is rewritten by the next
    /// write, as any vanished file is.
    pub fn sweep_stale_entries(&self) {
        let (entries, orphans) = prune_stale_entries(&self.cache_dir, SystemTime::now());
        if entries > 0 || orphans > 0 {
            crate::debug_log!(
                "cache",
                "Pruned {entries} stale entries and {orphans} orphans from instant-prompt cache"
            );
        }
    }

    /// A cache in a fresh temp directory removed when the cache drops (`new`
    /// needs `HOME`/XDG). A detached job that outlives its test process keeps
    /// the directory until the next test process sweeps it; see `test_dir`.
    /// # Panics
    /// Panics if the directory cannot be created.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test-only helper; an unusable temp dir is fatal"
    )]
    #[must_use]
    pub fn new_for_test() -> Self {
        let guard = test_dir::TestDir::reserve();
        let cache = Self::new_in_dir(guard.path().to_path_buf())
            .expect("instant cache in a temp directory");
        Self {
            _temp_dir: Some(guard),
            ..cache
        }
    }

    /// A cache rooted at `cache_dir`, created owner-only if missing.
    /// # Errors
    /// Returns an error if the cache directory cannot be created.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new_in_dir(cache_dir: PathBuf) -> Result<Self> {
        create_private_dir(&cache_dir)?;
        Ok(Self::with_dir(cache_dir))
    }

    /// Write every git variant, dialect and known `prev_bg` context rendered
    /// with exactly these inputs; returns `true` when any content changed.
    /// Unchecked against the render epoch and the status cache, for tests:
    /// the agent writes through [`Self::publish_git`], and a reload's
    /// re-render through [`Self::rerender_git`].
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    #[cfg(test)]
    pub(crate) fn write_git(
        &self,
        path: &Path,
        status: &RepositoryStatus,
        config: &Config,
        theme: &ThemeConfig,
        prev_bg: Option<&str>,
        palette: &Palette,
    ) -> Result<bool> {
        let rendering = GitRendering {
            generation: None,
            newest: None,
            as_of: None,
            ci: self.ci.shown(path),
            config,
            theme,
            palette,
        };
        self.write_git_as(path, status, &rendering, prev_bg)
    }

    /// Record the background the git pill of `rendered` is drawn with, per
    /// dialect, for the segment after it; `true` when any file changed. Each
    /// file passes `gate`. A failed write is logged: shells fall back to the
    /// clean colour.
    fn write_git_bg(
        &self,
        key: &str,
        rendered: &RepositoryStatus,
        rendering: &GitRendering<'_>,
        gate: &WriteGate<'_>,
    ) -> bool {
        let bg = rendering
            .theme
            .segments
            .git
            .get_bg_color(GitState::from_status(rendered));
        let mut changed = false;
        for dialect in PromptDialect::ALL {
            let shell = match dialect {
                PromptDialect::Ansi => Shell::Fish,
                PromptDialect::BashPrompt => Shell::Bash,
                PromptDialect::ZshPrompt => Shell::Zsh,
            };
            let name = CacheFileName {
                key,
                kind: CacheKind::GitBg,
                position: SEGMENT_POSITIONS[0],
                token: NO_PREV_BG_TOKEN,
                dialect,
            };
            let color = resolve_shell_color(shell, rendering.palette, bg);
            match self.write_cache_file(&name, &color, Some(gate)) {
                Ok(wrote) => changed |= wrote,
                Err(e) => debug_log!("cache", "Could not write git background cache: {e}"),
            }
        }
        changed
    }

    /// Refresh the mtime of the cached git files of the repository at `path`
    /// (the `prev_bg` context requested, or every known context for `None`;
    /// every position and dialect, plus the git background files) instead of
    /// rendering them, and bump their records' recency. Returns `true` only
    /// when every file existed and the repository is not suppressed; the
    /// caller then falls back to a write. Content is untouched, so no shell
    /// needs waking.
    #[must_use]
    pub fn touch_git(&self, path: &Path, prev_bg: Option<&str>) -> bool {
        self.visit_git(path, prev_bg, Some(SystemTime::now()))
    }

    /// [`Self::touch_git`] without refreshing any mtime: for a request
    /// answered from a status nothing has confirmed since its scan. An entry
    /// it finds stale stays stale, so shells keep asking until a scan runs.
    #[must_use]
    pub(crate) fn holds_git(&self, path: &Path, prev_bg: Option<&str>) -> bool {
        self.visit_git(path, prev_bg, None)
    }

    /// The files of [`Self::touch_git`], each given `mtime` if there is one.
    /// A `prev_bg` the key's record does not hold has no files to vouch for:
    /// files left from before the record forgot it missed every publish
    /// since, so the caller's write renders them again and records it.
    fn visit_git(&self, path: &Path, prev_bg: Option<&str>, mtime: Option<SystemTime>) -> bool {
        let key = path_to_cache_key(&find_project_root(path));
        let Some(contexts) = self.contexts_holding(&key, prev_bg) else {
            return false;
        };

        // Held for the whole call, as in `write_cache_file` and `remove_git`.
        let mut cache = self.last_written.lock_or_recover();
        if self.suppressed_git.lock_or_recover().contains_key(&key) {
            return false;
        }
        for dialect in PromptDialect::ALL {
            let bg_name = CacheFileName {
                key: &key,
                kind: CacheKind::GitBg,
                position: SEGMENT_POSITIONS[0],
                token: NO_PREV_BG_TOKEN,
                dialect,
            };
            if !self.visit_cache_file(&mut cache, &bg_name, mtime) {
                return false;
            }
        }
        for context in contexts
            .iter()
            .filter(|context| prev_bg.is_none() || context.as_deref() == prev_bg)
        {
            let token = prev_bg_token(context.as_deref());
            for position in SEGMENT_POSITIONS {
                for dialect in PromptDialect::ALL {
                    let name = CacheFileName {
                        key: &key,
                        kind: CacheKind::Git,
                        position,
                        token: &token,
                        dialect,
                    };
                    if !self.visit_cache_file(&mut cache, &name, mtime) {
                        return false;
                    }
                }
            }
        }
        drop(cache);
        true
    }

    /// Set `name`'s mtime to `mtime`, if any, and bump its record's tick;
    /// `false` when the file cannot be opened or stamped (a missing file is
    /// the usual cause).
    fn visit_cache_file(
        &self,
        cache: &mut LastWritten,
        name: &CacheFileName<'_>,
        mtime: Option<SystemTime>,
    ) -> bool {
        let tail = name.tail();
        let (dir, file_name) = cache_file_parts(&self.cache_dir, name.key, &tail);
        let file = dir.join(file_name);
        let visited = mtime.map_or_else(
            || file.is_file(),
            |at| std::fs::set_times(&file, std::fs::FileTimes::new().set_modified(at)).is_ok(),
        );
        if visited {
            let tick = cache.next_tick();
            if let Some(written) = cache.entries.get_mut(&format!("{}.{tail}", name.key)) {
                written.tick = tick;
            }
        }
        visited
    }

    /// Write every language variant, dialect and known `prev_bg` context;
    /// returns `true` when any content changed. `languages` are resolved
    /// display entries, so writing never probes a version. Unchecked against
    /// the render epoch, for tests: the agent writes through
    /// [`Self::publish_language`].
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    #[cfg(test)]
    pub fn write_language_variants(
        &self,
        path: &Path,
        languages: &[crate::ipc::LanguageInfo],
        config: &Config,
        theme: &ThemeConfig,
        prev_bg: Option<&str>,
        palette: &Palette,
    ) -> Result<bool> {
        let response = Response::Language {
            languages: languages.to_vec(),
        };
        let key = path_to_cache_key(&find_project_root(path));
        let scope = LangScope::default();
        let bg_changed =
            self.write_lang_bg(&key, &scope, languages, (config, theme, palette), None);
        let variants_changed = self.write_variants(
            &key,
            CacheKind::Lang,
            &scope,
            prev_bg,
            None,
            |position, prev_bg_color| {
                let ctx = render_context(config, theme, palette, position, prev_bg_color);
                render_all_dialects(&response, &ctx)
            },
        )?;
        Ok(bg_changed || variants_changed)
    }

    /// Write `kind`'s cache for the project keyed `key` in every position, as
    /// `render` renders it for the readers in `scope` (git has one scope, the
    /// default), for each known `prev_bg` context: background
    /// writers pass `None` but must refresh them all. Each file, and the
    /// language presence marker, passes `gate` as in
    /// [`Self::write_cache_file`]. Returns `true` when any content changed.
    /// # Errors
    /// Returns the first render or write error when no file was written;
    /// errors beside a successful write are logged.
    fn write_variants(
        &self,
        key: &str,
        kind: CacheKind,
        scope: &LangScope,
        prev_bg: Option<&str>,
        gate: Option<&WriteGate<'_>>,
        render: impl Fn(SegmentPosition, Option<Color>) -> Result<DialectPrompts>,
    ) -> Result<bool> {
        let mut wrote_any = false;
        let mut on_disk = false;
        // By the prompts rendered, written or not: a selection that draws no
        // pill (no language, or none with a version) renders to no text.
        let mut drew_text = false;
        let mut first_err = None;
        for context in self.known_contexts(key, prev_bg) {
            let token = scope.token(&prev_bg_token(context.as_deref()));
            let color = context.as_deref().and_then(|s| match parse_color(s) {
                Ok(c) => Some(c),
                Err(e) => {
                    crate::debug_log!(
                        "cache",
                        "Failed to parse prev_bg color '{s}' for instant prompt: {e}"
                    );
                    None
                }
            });
            for position in SEGMENT_POSITIONS {
                let prompts = match render(position, color.clone()) {
                    Ok(prompts) => prompts,
                    Err(e) => {
                        first_err.get_or_insert(e);
                        continue;
                    }
                };
                for (dialect, prompt) in prompts {
                    drew_text |= !prompt.is_empty();
                    let name = CacheFileName {
                        key,
                        kind,
                        position,
                        token: &token,
                        dialect,
                    };
                    match self.write_cache_file(&name, &prompt, gate) {
                        Ok(wrote) => {
                            wrote_any |= wrote;
                            on_disk = true;
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                }
            }
        }
        if on_disk && kind == CacheKind::Lang {
            self.write_lang_markers(key, scope, drew_text, gate);
        }
        match first_err {
            Some(e) if !wrote_any => Err(e),
            Some(e) => {
                debug_log!("cache", "Some cache variants were not written: {e}");
                Ok(true)
            }
            None => Ok(wrote_any),
        }
    }

    /// Record `prev_bg` for `key` and return all known contexts. Past the caps
    /// the oldest context of the key, and the least recently used key, go first.
    fn known_contexts(&self, key: &str, prev_bg: Option<&str>) -> Vec<Option<String>> {
        let requested = prev_bg.map(str::to_owned);
        self.with_contexts(key, |contexts| {
            if !contexts.list.contains(&requested) {
                if contexts.list.len() >= MAX_PREV_BG_CONTEXTS_PER_KEY {
                    contexts.list.remove(0_usize);
                }
                contexts.list.push(requested);
            }
            contexts.list.clone()
        })
    }

    /// `key`'s known contexts, as its most recent use, when `prev_bg` is one
    /// of them; nothing is recorded.
    fn contexts_holding(&self, key: &str, prev_bg: Option<&str>) -> Option<Vec<Option<String>>> {
        let mut guard = self.seen_contexts.write_or_recover();
        let seen = &mut *guard;
        let contexts = seen.entries.get_mut(key)?;
        if !contexts
            .list
            .iter()
            .any(|known| known.as_deref() == prev_bg)
        {
            return None;
        }
        seen.tick = seen.tick.wrapping_add(1);
        contexts.tick = seen.tick;
        let known = contexts.list.clone();
        drop(guard);
        Some(known)
    }

    /// Run `update` on `key`'s record, created if missing, as its most recent
    /// use. Past the cap the least recently used key goes first.
    fn with_contexts<T>(&self, key: &str, update: impl FnOnce(&mut Contexts) -> T) -> T {
        let mut guard = self.seen_contexts.write_or_recover();
        let seen = &mut *guard;

        seen.tick = seen.tick.wrapping_add(1);
        let tick = seen.tick;
        let contexts = seen.entries.entry(key.to_owned()).or_insert(Contexts {
            list: Vec::new(),
            venvs: Vec::new(),
            tick,
        });
        contexts.tick = tick;
        let result = update(contexts);

        // Bound the number of repositories tracked; `key` holds the newest tick.
        evict_to_capacity(&mut seen.entries, INSTANT_PROMPT_KEY_CAPACITY, |entry| {
            entry.tick
        });
        drop(guard);
        result
    }

    /// Remove language and context-specific cache files, which a restarted agent
    /// (contexts are in-memory) would never refresh. Best-effort.
    pub fn clear_unrefreshable_files(&self) {
        clear_unrefreshable_files(&self.cache_dir);

        self.last_written
            .lock_or_recover()
            .entries
            .retain(|name, _written| {
                !parse_cache_file_name(name).is_some_and(|parsed| parsed.is_unrefreshable())
            });
    }

    /// Delete every git cache file of the repository at `path` (each variant,
    /// `prev_bg` token and dialect, including contexts no longer tracked) so
    /// shells stop serving its git segment, and suppress its git writes.
    /// Returns `true` when this call did so; a repository already suppressed
    /// has nothing left to delete, so the call is a cheap no-op. Best-effort.
    pub fn remove_git(&self, path: &Path) -> bool {
        let root = find_project_root(path);
        let key = path_to_cache_key(&root);

        // Held across the deletion so the record keeps matching the disk.
        let mut last_written = self.last_written.lock_or_recover();
        let mut suppressed = self.suppressed_git.lock_or_recover();
        if suppressed.contains_key(&key) {
            return false;
        }
        last_written.entries.retain(|name, _written| {
            !parse_cache_file_name(name)
                .is_some_and(|parsed| parsed.kind.is_git() && parsed.key == key)
        });
        remove_git_files(&self.cache_dir, &key);
        suppressed.insert(key, root);
        drop(suppressed);
        drop(last_written);
        true
    }

    /// Let git writes for the repository at `path` through again if
    /// [`Self::remove_git`] suppressed it, for a writer that found its root
    /// enabled: an exclusion can lapse without a reload (a retargeted
    /// `git.skip_paths` symlink), and nothing else would release it.
    pub fn release_git_suppression_for(&self, path: &Path) {
        let _last_written = self.last_written.lock_or_recover();
        let mut suppressed = self.suppressed_git.lock_or_recover();
        if !suppressed.is_empty() {
            suppressed.remove(&path_to_cache_key(&find_project_root(path)));
        }
    }

    /// Let git writes through again for every repo [`Self::remove_git`]
    /// suppressed that `enabled` now accepts (given the repo root).
    pub fn release_git_suppression(&self, enabled: impl Fn(&Path) -> bool) {
        let _last_written = self.last_written.lock_or_recover();
        self.suppressed_git
            .lock_or_recover()
            .retain(|_key, root| !enabled(root));
    }

    /// Atomically write a cache file unless already current; returns `true` if
    /// written. A write `gate` refuses is skipped: one rendered in another
    /// render epoch than the current one, or from a git status the status
    /// cache no longer holds ([`WriteGate`]). The record notes the epoch the
    /// content was written or confirmed in. The file's mtime is when what it
    /// shows was last known to be current ([`WriteGate::as_of`]), else now.
    /// # Errors
    /// Returns an error if the cache file cannot be written.
    fn write_cache_file(
        &self,
        name: &CacheFileName<'_>,
        content: &str,
        gate: Option<&WriteGate<'_>>,
    ) -> Result<bool> {
        let tail = name.tail();
        let map_key = format!("{}.{tail}", name.key);
        let (dir, file_name) = cache_file_parts(&self.cache_dir, name.key, &tail);
        if file_name.len() > NAME_MAX_BYTES {
            self.note_unwritable_key(name.key);
            return Ok(false);
        }
        let cache_file = dir.join(&file_name);

        // Held across check, touch, write and record so the record equals disk.
        let mut cache = self.last_written.lock_or_recover();
        if name.kind.is_git() && self.suppressed_git.lock_or_recover().contains_key(name.key) {
            return Ok(false);
        }
        let generation = cache.epoch.generation;
        if gate.is_some_and(|checks| !checks.admits(generation)) {
            return Ok(false);
        }
        let as_of = gate.and_then(WriteGate::as_of);
        if cache
            .entries
            .get(&map_key)
            .is_some_and(|written| written.content == content)
        {
            // Unchanged: set the mtime for the shells' TTL; a vanished file is rewritten.
            match std::fs::set_times(
                &cache_file,
                std::fs::FileTimes::new().set_modified(as_of.unwrap_or_else(SystemTime::now)),
            ) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(()) | Err(_) => {
                    let tick = cache.next_tick();
                    if let Some(written) = cache.entries.get_mut(&map_key) {
                        written.tick = tick;
                        written.generation = generation;
                    }
                    return Ok(false);
                }
            }
        }

        // Directory may have been removed externally; recreate and retry once
        // under the same guard. Not done up front to avoid a `stat` per write.
        match write_atomic(&dir, &file_name, content) {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                create_private_dir(&self.cache_dir)?;
                std::fs::create_dir_all(&dir)?;
                write_atomic(&dir, &file_name, content)?;
            }
            result => result?,
        }
        if let Some(at) = as_of {
            // Best-effort: at worst the entry looks current for one TTL.
            let _ = std::fs::set_times(&cache_file, std::fs::FileTimes::new().set_modified(at));
        }

        let tick = cache.next_tick();
        cache.entries.insert(
            map_key,
            Written {
                content: content.to_owned(),
                tick,
                generation,
            },
        );
        // Keep the dedup table bounded; the least recently written go first.
        evict_to_capacity(&mut cache.entries, self.last_written_capacity, |written| {
            written.tick
        });
        drop(cache);

        Ok(true)
    }

    /// Log once per root that `key`'s files exceed `NAME_MAX` and are skipped.
    fn note_unwritable_key(&self, key: &str) {
        let mut seen = self.unwritable_keys.lock_or_recover();
        if seen.len() < INSTANT_PROMPT_KEY_CAPACITY && seen.insert(key.to_owned()) {
            debug_log!(
                "cache",
                "Skipping instant cache for {key}: its filename exceeds {NAME_MAX_BYTES} bytes"
            );
        }
    }

    /// Cache file path a shell in `dialect` should read for a directory's
    /// `variant` (e.g. `git_last`).
    /// # Errors
    /// Returns an error if the cache directory cannot be determined.
    pub fn cache_file_for_dir(
        dir: &Path,
        variant: &str,
        prev_bg: Option<&str>,
        dialect: PromptDialect,
    ) -> Result<PathBuf> {
        Self::scoped_file_for_dir(dir, variant, prev_bg, &LangScope::default(), dialect)
    }

    /// The flat cache key of `path` (no chunking), as `gpy prompt`'s refresh
    /// throttle names its buckets.
    #[must_use]
    pub fn cache_key(path: &Path) -> String {
        path_to_cache_key(path)
    }

    /// The filename token for `prev_bg` (`none` when empty), as `gpy prompt`
    /// names the entry it reads.
    #[must_use]
    pub fn prev_bg_token(prev_bg: &str) -> String {
        prev_bg_token((!prev_bg.is_empty()).then_some(prev_bg))
    }
}

/// A rendered cache entry for each [`PromptDialect`].
type DialectPrompts = Vec<(PromptDialect, String)>;

/// The context for one entry at `position`, after a segment with background
/// `prev_bg`.
fn render_context<'a>(
    config: &'a Config,
    theme: &'a ThemeConfig,
    palette: &Palette,
    position: SegmentPosition,
    prev_bg: Option<Color>,
) -> RenderContext<'a> {
    RenderContext::new(config, theme, position)
        .with_palette(palette.clone())
        .with_prev_colors(None, prev_bg)
}

/// Render `response` in `ctx` once per [`PromptDialect`].
/// # Errors
/// Returns an error if prompt rendering fails.
fn render_all_dialects(response: &Response, ctx: &RenderContext<'_>) -> Result<DialectPrompts> {
    PromptDialect::ALL
        .iter()
        .map(|&dialect| {
            Ok((
                dialect,
                PromptFormatter::new(dialect).render(response, ctx)?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod epoch_tests;
#[cfg(test)]
mod git_bg_tests;
#[cfg(all(test, unix))]
mod git_root_vectors_tests;
#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod lang_bg_tests;
#[cfg(test)]
mod lang_tests;
#[cfg(test)]
mod naming_vectors_tests;
#[cfg(test)]
mod presence_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod touch_tests;
