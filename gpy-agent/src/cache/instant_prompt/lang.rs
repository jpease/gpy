//! Language entries per reader. Detection is shared by a project, but the
//! Python version drawn depends on the virtualenv the reading shell forwards,
//! so the entries, the presence marker included, are rendered once per
//! [`LangScope`]. The cache remembers which virtualenvs a project's readers
//! forwarded, so that work with no request behind it (a watcher refresh, a
//! reload, a re-detection) renders for each of them.

use super::epoch::WriteGate;
use super::files::get_instant_cache_dir;
use super::key::{cache_file_parts, find_project_root, path_to_cache_key};
use super::name::{
    CacheFileName, CacheKind, LangScope, NO_PREV_BG_TOKEN, PRESENCE_TOKEN, SEGMENT_POSITIONS,
    prev_bg_token,
};
use super::{Contexts, InstantPromptCache};
use crate::Result;
use crate::config::Config;
use crate::debug_log;
use crate::formatter::PromptDialect;
use crate::formatter::language_resolver::drawn_languages;
use crate::ipc::LanguageInfo;
use crate::shell::Shell;
use crate::sync_ext::RwLockExt;
use crate::template::Palette;
use crate::theme::ThemeConfig;
use crate::theme::export::resolve_shell_color;
use std::path::{Path, PathBuf};

/// Most virtualenvs remembered per project, the shell forwarding none
/// included. The least recently seen goes first: its files are no longer
/// refreshed in the background, so its shell finds them stale after the
/// shell-side TTL and asks again, which records it again.
pub(super) const MAX_VENVS_PER_KEY: usize = 8;

/// Body of a presence marker whose entries draw nothing: the prompt then
/// leaves the segment out before it places the others, so their caps fit.
/// Any other body, the empty one an older agent wrote included, means there
/// is something to draw.
pub const LANG_MARKER_EMPTY: &str = "empty";

/// The readers a language write renders for.
#[derive(Debug, Clone, Copy)]
pub enum LanguageReaders<'a> {
    /// The shell behind a request, by the virtualenv it forwarded.
    Request(Option<&'a str>),
    /// Every reader recorded for the project, for work no request is behind.
    Recorded,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the per-reader language methods live in their own submodule of the instant cache"
)]
impl InstantPromptCache {
    /// Record that a shell forwarding `venv` reads the language entries of
    /// the project at `path`, so background writes render for it too.
    pub fn note_language_reader(&self, path: &Path, venv: Option<&str>) {
        let key = path_to_cache_key(&find_project_root(path));
        self.note_reader(&key, venv);
    }

    fn note_reader(&self, key: &str, venv: Option<&str>) {
        let reader = venv.filter(|path| !path.is_empty()).map(str::to_owned);
        self.with_contexts(key, |contexts: &mut Contexts| {
            contexts.venvs.retain(|known| *known != reader);
            if contexts.venvs.len() >= MAX_VENVS_PER_KEY {
                contexts.venvs.remove(0_usize);
            }
            contexts.venvs.push(reader);
        });
    }

    /// The virtualenvs to render `key`'s language entries for, recording a
    /// request's. A project no reader was recorded for is rendered for a
    /// shell forwarding none.
    pub(super) fn language_readers(
        &self,
        key: &str,
        readers: LanguageReaders<'_>,
    ) -> Vec<Option<String>> {
        match readers {
            LanguageReaders::Request(venv) => {
                self.note_reader(key, venv);
                vec![venv.filter(|path| !path.is_empty()).map(str::to_owned)]
            }
            LanguageReaders::Recorded => self.recorded_readers(key),
        }
    }

    /// The virtualenvs background writes render `key`'s entries for.
    pub(super) fn recorded_readers(&self, key: &str) -> Vec<Option<String>> {
        self.seen_contexts
            .read_or_recover()
            .entries
            .get(key)
            .map(|contexts| contexts.venvs.clone())
            .filter(|venvs| !venvs.is_empty())
            .unwrap_or_else(|| vec![None])
    }

    /// Keep the language presence marker beside `key`'s entries for `scope`
    /// in every dialect, through `gate` like the entries: empty when
    /// `drew_text` (some entry just rendered has text), else
    /// [`LANG_MARKER_EMPTY`]. Its change never rings a shell by itself: it
    /// changes only with the entries, whose change does. Written like any
    /// entry, so an unchanged marker still gets the entries' mtime, which is
    /// what the prompt reads the answer's age from. A failed write is logged: the
    /// prompt then omits the segment until the next write.
    pub(super) fn write_lang_markers(
        &self,
        key: &str,
        scope: &LangScope,
        drew_text: bool,
        gate: Option<&WriteGate<'_>>,
    ) {
        let token = scope.token(PRESENCE_TOKEN);
        let body = if drew_text { "" } else { LANG_MARKER_EMPTY };
        for dialect in PromptDialect::ALL {
            if let Err(e) = self.write_cache_file(&lang_marker(key, &token, dialect), body, gate) {
                debug_log!(
                    "cache",
                    "Could not write instant cache presence marker: {e}"
                );
            }
        }
    }

    /// Record the background of the last pill `languages` draw for `scope`,
    /// per dialect, for the segment after the language one: the colour of
    /// the last of the [`drawn_languages`], empty when there are none.
    /// `true` when any file changed. Each
    /// file passes `gate`. A failed write is logged: shells fall back to
    /// the segment's own colour.
    pub(super) fn write_lang_bg(
        &self,
        key: &str,
        scope: &LangScope,
        languages: &[LanguageInfo],
        inputs: (&Config, &ThemeConfig, &Palette),
        gate: Option<&WriteGate<'_>>,
    ) -> bool {
        let (config, theme, palette) = inputs;
        let last = drawn_languages(config, theme, palette, languages)
            .0
            .last()
            .map(|language| language.color.as_str());
        let token = scope.token(NO_PREV_BG_TOKEN);
        let mut changed = false;
        for dialect in PromptDialect::ALL {
            let shell = match dialect {
                PromptDialect::Ansi => Shell::Fish,
                PromptDialect::BashPrompt => Shell::Bash,
                PromptDialect::ZshPrompt => Shell::Zsh,
            };
            let name = CacheFileName {
                key,
                kind: CacheKind::LangBg,
                position: SEGMENT_POSITIONS[0],
                token: &token,
                dialect,
            };
            let color = last.map_or_else(String::new, |bg| resolve_shell_color(shell, palette, bg));
            match self.write_cache_file(&name, &color, gate) {
                Ok(wrote) => changed |= wrote,
                Err(e) => debug_log!("cache", "Could not write language background cache: {e}"),
            }
        }
        changed
    }

    /// [`Self::cache_file_for_dir`] for a language `variant` (`lang_last`)
    /// as rendered for the readers in `scope`.
    /// # Errors
    /// Returns an error if the cache directory cannot be determined.
    pub fn scoped_file_for_dir(
        dir: &Path,
        variant: &str,
        prev_bg: Option<&str>,
        scope: &LangScope,
        dialect: PromptDialect,
    ) -> Result<PathBuf> {
        let cache_dir = get_instant_cache_dir()?;
        let key = path_to_cache_key(dir);
        let token = scope.token(&prev_bg_token(prev_bg));
        let ext = dialect.cache_ext();
        let (parent, file_name) =
            cache_file_parts(&cache_dir, &key, &format!("{variant}.{token}.{ext}"));
        Ok(parent.join(file_name))
    }

    /// The language presence marker of the project at `dir` for the readers
    /// in `scope`, in `dialect`: what the prompt's omit check reads.
    /// # Errors
    /// Returns an error if the cache directory cannot be determined.
    pub fn lang_marker_for_dir(
        dir: &Path,
        scope: &LangScope,
        dialect: PromptDialect,
    ) -> Result<PathBuf> {
        let cache_dir = get_instant_cache_dir()?;
        let key = path_to_cache_key(dir);
        let token = scope.token(PRESENCE_TOKEN);
        let (parent, file_name) =
            cache_file_parts(&cache_dir, &key, &lang_marker(&key, &token, dialect).tail());
        Ok(parent.join(file_name))
    }
}

/// The language presence marker for `key` in `dialect`, with `token` a
/// scope's [`PRESENCE_TOKEN`].
pub(super) const fn lang_marker<'a>(
    key: &'a str,
    token: &'a str,
    dialect: PromptDialect,
) -> CacheFileName<'a> {
    CacheFileName {
        key,
        kind: CacheKind::Lang,
        position: SEGMENT_POSITIONS[0],
        token,
        dialect,
    }
}
