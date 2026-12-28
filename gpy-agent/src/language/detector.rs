//! Linguist-grade language detection, path-first: a file is read only when
//! its path is ambiguous (up to 50 KB) or unmatched (a shebang-sized prefix).

use crate::Result;
use crate::language::filters::Exclusions;
use crate::language::linguist::{self, Heuristics, Language};
use crate::language::project_root::MARKER_SCAN_LIMIT;
use std::path::Path;

/// Fallback read cap; matches `hyperpolyglot`'s `MAX_CONTENT_SIZE_BYTES`,
/// which the heuristic test corpus is calibrated against.
const READ_LIMIT: usize = 51_200;

/// Bytes read from a file no path rule names: only a shebang can name it,
/// and only its first [`linguist::MAX_SHEBANG_LENGTH`] bytes are looked at.
const SHEBANG_READ_LIMIT: usize = linguist::MAX_SHEBANG_LENGTH;

/// Suffixes stripped before matching (e.g. `foo.rs.bak` is Rust).
const STRIPPED_SUFFIX_EXTENSIONS: [&str; 2] = [".bak", ".example"];

/// Language detector over the Linguist-derived matcher tables.
#[derive(Default)]
pub struct Detector;

impl Detector {
    /// Detect languages in a directory, aggregated by normalized name.
    #[must_use]
    pub fn detect_directory(path: &Path) -> Vec<DetectedLanguage> {
        Self::detect_directory_impl(path, true)
    }

    /// [`Self::detect_directory`] without the per-file size lookup, for benchmarks.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn detect_directory_without_metadata(path: &Path) -> Vec<DetectedLanguage> {
        Self::detect_directory_impl(path, false)
    }

    fn detect_directory_impl(path: &Path, include_file_sizes: bool) -> Vec<DetectedLanguage> {
        let detections = walk_directory(path, include_file_sizes, usize::MAX).unwrap_or_default();
        languages_from_aggregates(aggregate_detections(detections))
    }

    /// Detect languages using the configured [`DetectionMode`].
    #[must_use]
    pub fn detect_directory_for_mode(
        path: &Path,
        mode: crate::config::types::DetectionMode,
    ) -> Vec<DetectedLanguage> {
        match mode {
            crate::config::types::DetectionMode::Content => Self::detect_directory(path),
            crate::config::types::DetectionMode::Markers => Self::detect_directory_markers(path),
            crate::config::types::DetectionMode::Hybrid => Self::detect_directory_hybrid(path),
        }
    }

    /// Content-scan detection gated to languages whose project marker *file*
    /// is present. Extensions are not used: a stray `.py` script already has
    /// one, so only a real marker distinguishes "a project of X".
    #[must_use]
    pub(crate) fn detect_directory_hybrid(path: &Path) -> Vec<DetectedLanguage> {
        Self::retain_marker_file_languages(path, Self::detect_directory(path))
    }

    /// `content` narrowed to the languages whose marker file is in `path`.
    fn retain_marker_file_languages(
        path: &Path,
        content: Vec<DetectedLanguage>,
    ) -> Vec<DetectedLanguage> {
        if content.is_empty() {
            return content;
        }
        let marker_file_languages = Self::directory_marker_file_languages(path);
        content
            .into_iter()
            .filter(|lang| marker_file_languages.contains(lang.name.as_str()))
            .collect()
    }

    /// Languages whose marker file is among `path`'s immediate entries.
    fn directory_marker_file_languages(path: &Path) -> std::collections::HashSet<&'static str> {
        marker_evidence(path, false).keys().copied().collect()
    }

    /// Detect languages for an externally supplied path, falling back from
    /// `Content`/`Hybrid` to `Markers` outside git or above
    /// [`CONTENT_SCAN_FILE_BUDGET`] files, since an unbounded scan of `$HOME`
    /// can take minutes. External paths MUST use this; known repo roots may
    /// call [`Self::detect_directory_for_mode`].
    #[must_use]
    pub fn detect_directory_bounded(
        path: &Path,
        mode: crate::config::types::DetectionMode,
    ) -> Vec<DetectedLanguage> {
        Self::detect_directory_bounded_within(path, mode, CONTENT_SCAN_FILE_BUDGET)
    }

    /// [`Self::detect_directory_bounded`] with an explicit file budget.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn detect_directory_bounded_with_budget(
        path: &Path,
        mode: crate::config::types::DetectionMode,
        budget: usize,
    ) -> Vec<DetectedLanguage> {
        Self::detect_directory_bounded_within(path, mode, budget)
    }

    /// [`Self::detect_directory_bounded`] with a content scan capped at `budget` files.
    /// The scan itself counts the files it visits, so the tree is read once.
    fn detect_directory_bounded_within(
        path_ref: &Path,
        mode: crate::config::types::DetectionMode,
        budget: usize,
    ) -> Vec<DetectedLanguage> {
        use crate::config::types::DetectionMode;

        let hybrid = matches!(mode, DetectionMode::Hybrid);
        let content_scan = (hybrid || matches!(mode, DetectionMode::Content))
            && crate::git::find_worktree_root(path_ref).is_some();
        if content_scan && let Some(detections) = walk_directory(path_ref, true, budget) {
            let content = languages_from_aggregates(aggregate_detections(detections));
            return if hybrid {
                Self::retain_marker_file_languages(path_ref, content)
            } else {
                content
            };
        }
        Self::detect_directory_markers(path_ref)
    }

    /// Detect languages by marker files/extensions among immediate entries,
    /// ordered by evidence count then name. Unreadable directories yield none.
    #[must_use]
    pub(crate) fn detect_directory_markers(path: &Path) -> Vec<DetectedLanguage> {
        let evidence = marker_evidence(path, true);

        let mut languages: Vec<DetectedLanguage> = evidence
            .into_iter()
            .map(|(name, count)| DetectedLanguage {
                name: name.to_owned(),
                // Marker presence is binary; confidence is not prevalence-based.
                confidence: 1.0_f32,
                file_count: count,
                total_bytes: 0_u64,
            })
            .collect();
        languages.sort_by(|a, b| {
            b.file_count
                .cmp(&a.file_count)
                .then_with(|| a.name.cmp(&b.name))
        });
        languages
    }

    /// Detect the language of a single file.
    ///
    /// # Errors
    /// If an ambiguous path's fallback content read fails.
    pub fn detect_file(path: &Path) -> Result<Option<DetectedLanguage>> {
        let directory = path.parent().unwrap_or(path);
        let detected =
            detect_language(path, directory, &Heuristics::for_scan()).map_err(|error| {
                crate::Error::language(format!(
                    "language detection failed for {}: {error}",
                    path.display()
                ))
            })?;
        let Some(language) = detected else {
            return Ok(None);
        };

        let file_size = std::fs::metadata(path).map_or_default(|metadata| metadata.len());
        Ok(Some(DetectedLanguage {
            name: normalize_language_name(language.name()).to_owned(),
            confidence: 1.0, // Single-file detection has no prevalence to weigh.
            file_count: 1,
            total_bytes: file_size,
        }))
    }
}

/// Count marker-file (and optionally extension) hits per language in `path`;
/// empty if unreadable.
///
/// Only the first [`MARKER_SCAN_LIMIT`] entries are listed. A marker file the
/// listing did not reach is looked up by its exact name, as project-root
/// resolution does; extensions past the limit stay uncounted. A marker file
/// counts whatever its type, an extension only on a regular file, so a
/// directory named `next.js` is no Node source.
#[must_use]
fn marker_evidence(
    path: &Path,
    include_extensions: bool,
) -> std::collections::HashMap<&'static str, usize> {
    use crate::language::metadata::{LANGUAGES, WEAK_MARKER_FILES};
    use std::collections::HashMap;

    let Ok(mut entries) = std::fs::read_dir(path) else {
        return HashMap::new();
    };

    let mut evidence: HashMap<&'static str, usize> = HashMap::new();
    let mut weak_hits: Vec<&'static str> = Vec::new();
    // Canonical spellings of the marker files listed, so the lookup below does
    // not count one again under a case-insensitive filesystem's other name.
    let mut listed: Vec<(&'static str, &'static str)> = Vec::new();
    for entry in entries.by_ref().take(MARKER_SCAN_LIMIT).flatten() {
        let raw_name = entry.file_name();
        let name = raw_name.to_string_lossy();
        for (file, language) in WEAK_MARKER_FILES {
            if file.eq_ignore_ascii_case(name.as_ref()) {
                weak_hits.push(language);
                listed.push((language, file));
            }
        }
        let extension = Path::new(name.as_ref())
            .extension()
            .and_then(|ext| ext.to_str());
        for language in LANGUAGES {
            let marker_file = language
                .marker_files
                .iter()
                .find(|marker| marker.eq_ignore_ascii_case(name.as_ref()));
            if let Some(marker) = marker_file {
                listed.push((language.canonical, marker));
            }
            let extension_match = || {
                include_extensions
                    && extension.is_some_and(|ext| {
                        language
                            .marker_extensions
                            .iter()
                            .any(|marker| marker.eq_ignore_ascii_case(ext))
                    })
                    && entry_is_regular_file(&entry)
            };
            if marker_file.is_some() || extension_match() {
                let count = evidence.entry(language.canonical).or_insert(0_usize);
                *count = count.saturating_add(1_usize);
            }
        }
    }
    if entries.next().is_some() {
        let unlisted = |language: &'static str, marker: &'static str| {
            !listed.contains(&(language, marker)) && path.join(marker).symlink_metadata().is_ok()
        };
        for language in LANGUAGES {
            let found = language
                .marker_files
                .iter()
                .filter(|marker| unlisted(language.canonical, marker))
                .count();
            if found > 0_usize {
                let count = evidence.entry(language.canonical).or_insert(0_usize);
                *count = count.saturating_add(found);
            }
        }
        weak_hits.extend(
            WEAK_MARKER_FILES
                .iter()
                .filter(|(file, language)| unlisted(language, file))
                .map(|(_, language)| *language),
        );
    }
    // A weak marker counts only when no other language has evidence here.
    for language in weak_hits {
        if evidence.keys().all(|other| *other == language) {
            let count = evidence.entry(language).or_insert(0_usize);
            *count = count.saturating_add(1_usize);
        }
    }
    evidence
}

/// [`is_regular_file`] for a plain directory listing; false on any error.
#[allow(
    clippy::filetype_is_file,
    reason = "only regular files (direct or via a symlink) are source files; directories, FIFOs, sockets and devices are excluded on purpose"
)]
fn entry_is_regular_file(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|file_type| {
        file_type.is_file()
            || (file_type.is_symlink() && entry.path().metadata().is_ok_and(|meta| meta.is_file()))
    })
}

/// Raw language detection result
#[derive(Debug, Clone)]
pub struct DetectedLanguage {
    /// Language name (normalized, e.g. "node" for JavaScript/TypeScript)
    pub name: String,
    /// Detection confidence (0.0 to 1.0)
    pub confidence: f32,
    /// Number of files that matched this language
    pub file_count: usize,
    /// Total size in bytes of all matched files
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct LanguageMetrics {
    file_count: usize,
    total_bytes: u64,
}

impl LanguageMetrics {
    #[must_use]
    const fn combine(self, other: Self) -> Self {
        Self {
            file_count: self.file_count.saturating_add(other.file_count),
            total_bytes: self.total_bytes.saturating_add(other.total_bytes),
        }
    }
}

/// Most threads the detection walk uses on macOS. Measured on 16 cores, a
/// walk there is fastest at four threads and costs six times the CPU at
/// sixteen, nearly all of it kernel time; on Linux it keeps getting faster
/// with more threads for little extra CPU, so only macOS is capped.
const MACOS_WALK_THREADS: usize = 4;

/// Number of worker threads the detection walk runs on.
fn walk_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1_usize, std::num::NonZeroUsize::get);
    if cfg!(target_os = "macos") {
        cores.min(MACOS_WALK_THREADS)
    } else {
        cores
    }
}

/// Walks `path` in parallel, yielding `(language, bytes)` per detected file,
/// or `None` once it has visited more than `budget` regular files.
/// Mirrors `hyperpolyglot`'s walk: `ignore` defaults plus linguist exclusions.
fn walk_directory(
    path: &Path,
    include_file_sizes: bool,
    budget: usize,
) -> Option<Vec<(Language, u64)>> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let (sender, receiver) = std::sync::mpsc::channel::<(Language, u64)>();
    let visited = AtomicUsize::new(0);
    let over_budget = AtomicBool::new(false);
    let root = path.to_path_buf();
    let exclusions = Exclusions::for_scan();
    let heuristics = Heuristics::for_scan();
    ignore::WalkBuilder::new(path)
        .threads(walk_threads())
        .filter_entry(move |entry| !exclusions.exclude(&root, entry))
        .build_parallel()
        .run(|| {
            let thread_sender = sender.clone();
            let visited_files = &visited;
            let budget_spent = &over_budget;
            let scan_heuristics = &heuristics;
            Box::new(move |result| {
                let Ok(entry) = result else {
                    return ignore::WalkState::Continue;
                };
                if !is_regular_file(&entry) {
                    return ignore::WalkState::Continue;
                }
                if visited_files.fetch_add(1, Ordering::Relaxed) >= budget {
                    budget_spent.store(true, Ordering::Relaxed);
                    return ignore::WalkState::Quit;
                }
                if let Ok(Some(language)) = detect_language(entry.path(), path, scan_heuristics) {
                    let bytes = if include_file_sizes {
                        entry.metadata().map_or(0_u64, |metadata| metadata.len())
                    } else {
                        0_u64
                    };
                    if thread_sender.send((language, bytes)).is_err() {
                        return ignore::WalkState::Quit;
                    }
                }
                ignore::WalkState::Continue
            })
        });
    drop(sender);
    if over_budget.load(Ordering::Relaxed) {
        return None;
    }
    Some(receiver.into_iter().collect())
}

/// Resolves a file's language: strip [`STRIPPED_SUFFIX_EXTENSIONS`], then
/// filename/glob/extension match; a unique candidate wins without reading.
/// An ambiguous path reads up to [`READ_LIMIT`] bytes for [`Language::pick`];
/// an unmatched one reads only [`SHEBANG_READ_LIMIT`] bytes, since a shebang
/// is all that can name it.
///
/// The unique-candidate step means a unique-extension file ignores its
/// shebang (`run.js` with a python shebang is `JavaScript`), whereas `pick`
/// lets the shebang win over an extension shared by several languages.
/// Honouring the shebang everywhere would mean reading every file, which the
/// path-first design avoids.
///
/// Path globs match from `root`, the directory being scanned, as Linguist
/// matches them from the repository root.
///
/// # Errors
/// If the fallback read fails.
fn detect_language(
    path: &Path,
    root: &Path,
    heuristics: &Heuristics,
) -> std::io::Result<Option<Language>> {
    let stripped = strip_suffix_extensions(path);
    let probe = stripped.as_deref().unwrap_or(path);

    let candidates = Language::from_path(probe.strip_prefix(root).unwrap_or(probe));
    if let [only_candidate] = *candidates {
        return Ok(Some(only_candidate));
    }

    let read_limit = if candidates.is_empty() {
        SHEBANG_READ_LIMIT
    } else {
        READ_LIMIT
    };
    let contents = crate::fs_util::read_regular_file_capped(path, read_limit)?;
    Ok(Language::pick(&candidates, &contents, heuristics))
}

/// Strips trailing [`STRIPPED_SUFFIX_EXTENSIONS`]; `None` if none present.
fn strip_suffix_extensions(path: &Path) -> Option<std::path::PathBuf> {
    let name = path.file_name().and_then(std::ffi::OsStr::to_str)?;
    let mut stripped = name;
    while let Some(shorter) = STRIPPED_SUFFIX_EXTENSIONS
        .iter()
        .find_map(|suffix| stripped.strip_suffix(suffix))
    {
        stripped = shorter;
    }
    if stripped.len() == name.len() {
        return None;
    }
    Some(path.with_file_name(stripped))
}

/// Whether a walk entry is a regular file, following symlinks. Directory
/// symlinks are skipped (hyperpolyglot parity), and FIFOs, sockets and devices
/// never reach a content read. Only symlinks cost a `stat`.
#[allow(
    clippy::filetype_is_file,
    reason = "only regular files (direct or via a symlink) are content-read; FIFOs, sockets and devices are excluded on purpose"
)]
fn is_regular_file(entry: &ignore::DirEntry) -> bool {
    entry.file_type().is_some_and(|file_type| {
        file_type.is_file()
            || (file_type.is_symlink() && entry.path().metadata().is_ok_and(|meta| meta.is_file()))
    })
}

/// Folds per-file detections into per-canonical-name metrics.
fn aggregate_detections(
    detections: Vec<(Language, u64)>,
) -> std::collections::HashMap<String, LanguageMetrics> {
    detections.into_iter().fold(
        std::collections::HashMap::new(),
        |mut aggregated, (language, bytes)| {
            let metrics = LanguageMetrics {
                file_count: 1_usize,
                total_bytes: bytes,
            };
            aggregated
                .entry(normalize_language_name(language.name()).to_owned())
                .and_modify(|existing| *existing = existing.combine(metrics))
                .or_insert(metrics);
            aggregated
        },
    )
}

fn languages_from_aggregates(
    aggregated: std::collections::HashMap<String, LanguageMetrics>,
) -> Vec<DetectedLanguage> {
    let totals = aggregate_totals(aggregated.values());
    let mut languages: Vec<DetectedLanguage> = aggregated
        .into_iter()
        .map(|(name, metrics)| DetectedLanguage {
            name,
            confidence: confidence_for(metrics, totals),
            file_count: metrics.file_count,
            total_bytes: metrics.total_bytes,
        })
        .collect();

    sort_by_confidence(&mut languages);
    languages
}

fn aggregate_totals<'a>(metrics: impl IntoIterator<Item = &'a LanguageMetrics>) -> LanguageMetrics {
    metrics
        .into_iter()
        .fold(LanguageMetrics::default(), |total, metric| {
            total.combine(*metric)
        })
}

/// Weight of the byte share in a language's confidence. A project's language
/// is mostly where its code volume is, so bytes dominate.
const BYTES_WEIGHT: f64 = 0.7;

/// Weight of the file-count share in a language's confidence. It keeps a
/// language with many small files from disappearing behind one large file.
/// The two weights sum to 1, so confidence stays in `0..=1`.
const FILES_WEIGHT: f64 = 0.3;

#[expect(clippy::cast_precision_loss, reason = "display-only ranking")]
#[expect(clippy::cast_possible_truncation, reason = "ratio is in [0.0, 1.0]")]
#[allow(
    clippy::as_conversions,
    reason = "u64/usize to f64 and f64 to f32 have no From impl; the precision loss is covered by the expects above"
)]
fn confidence_for(metrics: LanguageMetrics, totals: LanguageMetrics) -> f32 {
    if totals.file_count == 0_usize || totals.total_bytes == 0_u64 {
        return 0.0_f32;
    }

    let bytes_ratio = metrics.total_bytes as f64 / totals.total_bytes as f64;
    let files_ratio = metrics.file_count as f64 / totals.file_count as f64;
    bytes_ratio.mul_add(BYTES_WEIGHT, files_ratio * FILES_WEIGHT) as f32
}

fn sort_by_confidence(languages: &mut [DetectedLanguage]) {
    languages.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Most regular files a content scan visits before
/// [`Detector::detect_directory_bounded`] gives it up and falls back from
/// `Content` to `Markers`. Past this many the walk is over a tree that is not
/// one project (`$HOME`, a monorepo root) and costs more than the language
/// answer is worth. Files that git ignores or the linguist exclusions drop
/// are never visited, so they do not count. 20 000 covers large single projects.
///
/// The verdict is not remembered: every detection of an over-budget tree
/// walks up to the budget again before it falls back (measured on 0.15.0 at
/// about 120 ms of wall time and 0.45 s of CPU). The agent pays that off the
/// prompt path, at most once per refresh interval; the one-shot fallback pays
/// it on every prompt.
const CONTENT_SCAN_FILE_BUDGET: usize = 20_000;

/// Convert a detector's language name to our standardized name; unknown names
/// pass through.
#[must_use]
pub fn normalize_language_name(detected_name: &str) -> &str {
    crate::language::metadata::get_canonical_name(detected_name).unwrap_or(detected_name)
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn equal_confidence_languages_sort_by_name_regardless_of_input_order() {
        let make = |name: &str| DetectedLanguage {
            name: name.to_owned(),
            confidence: 0.5_f32,
            file_count: 3_usize,
            total_bytes: 300_u64,
        };

        for _ in 0_usize..10_usize {
            let mut languages = vec![make("Zebra"), make("Alpha")];
            sort_by_confidence(&mut languages);
            assert_eq!(
                languages
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect::<Vec<_>>(),
                vec!["Alpha", "Zebra"],
                "equal-confidence languages must tie-break by name"
            );

            let mut already_ordered = vec![make("Alpha"), make("Zebra")];
            sort_by_confidence(&mut already_ordered);
            assert_eq!(
                already_ordered
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect::<Vec<_>>(),
                vec!["Alpha", "Zebra"],
                "equal-confidence languages must tie-break by name"
            );
        }
    }

    #[test]
    fn marker_evidence_counts_marker_files_and_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
        std::fs::write(tmp.path().join("script.py"), "").unwrap();
        std::fs::write(tmp.path().join("README.md"), "").unwrap();

        let with_extensions = marker_evidence(tmp.path(), true);
        assert_eq!(with_extensions.get("rust").copied(), Some(1));
        assert_eq!(
            with_extensions.get("python").copied(),
            Some(1),
            "extension-only match should count when include_extensions is true"
        );
        assert_eq!(with_extensions.get("node"), None);

        let without_extensions = marker_evidence(tmp.path(), false);
        assert_eq!(without_extensions.get("rust").copied(), Some(1));
        assert_eq!(
            without_extensions.get("python"),
            None,
            "extension-only match must be excluded when include_extensions is false"
        );
    }

    #[test]
    fn a_directory_named_like_a_source_file_is_not_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
        std::fs::create_dir_all(tmp.path().join("next.js")).unwrap();
        std::fs::create_dir_all(tmp.path().join("express.js")).unwrap();
        let evidence = marker_evidence(tmp.path(), true);
        assert_eq!(evidence.get("rust").copied(), Some(1));
        assert_eq!(evidence.get("node"), None);

        let weak = tempfile::tempdir().unwrap();
        std::fs::write(weak.path().join("Makefile"), "").unwrap();
        std::fs::create_dir_all(weak.path().join("node.js")).unwrap();
        let names: Vec<String> = Detector::detect_directory_markers(weak.path())
            .into_iter()
            .map(|language| language.name)
            .collect();
        assert_eq!(names, ["c"]);
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_counts_by_extension_only_when_it_leads_to_a_file() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("target"), "").unwrap();
        std::fs::create_dir_all(tmp.path().join("dir")).unwrap();
        symlink(tmp.path().join("target"), tmp.path().join("tool.py")).unwrap();
        symlink(tmp.path().join("dir"), tmp.path().join("lib.js")).unwrap();
        symlink(tmp.path().join("missing"), tmp.path().join("gone.go")).unwrap();

        let evidence = marker_evidence(tmp.path(), true);
        assert_eq!(evidence.get("python").copied(), Some(1));
        assert_eq!(evidence.get("node"), None);
        assert_eq!(evidence.get("go"), None);
    }

    #[test]
    fn marker_files_are_found_past_the_scan_limit_and_counted_once() {
        let markers = [
            ("package.json", "node"),
            ("go.mod", "go"),
            ("pom.xml", "java"),
            ("Gemfile", "ruby"),
            ("Cargo.toml", "rust"),
            ("mix.exs", "elixir"),
            ("composer.json", "php"),
            ("rebar.config", "erlang"),
            ("Package.swift", "swift"),
            ("pyproject.toml", "python"),
            ("CMakeLists.txt", "cpp"),
        ];
        let tmp = tempfile::tempdir().unwrap();
        for index in 0..2 * MARKER_SCAN_LIMIT {
            std::fs::write(tmp.path().join(format!("f{index}")), "").unwrap();
        }
        assert!(marker_evidence(tmp.path(), true).is_empty());

        for (file, _) in markers {
            std::fs::write(tmp.path().join(file), "").unwrap();
        }
        let expected: std::collections::HashMap<&str, usize> = markers
            .into_iter()
            .map(|(_, language)| (language, 1))
            .collect();
        assert_eq!(marker_evidence(tmp.path(), true), expected);
        assert_eq!(marker_evidence(tmp.path(), false), expected);
    }

    #[test]
    fn marker_evidence_unreadable_directory_is_empty() {
        let missing = Path::new("/does/not/exist/at/all");
        assert!(marker_evidence(missing, true).is_empty());
    }

    fn detected_names(files: &[&str]) -> Vec<String> {
        let tmp = tempfile::tempdir().unwrap();
        for file in files {
            let path = tmp.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        Detector::detect_directory_markers(tmp.path())
            .into_iter()
            .map(|language| language.name)
            .collect()
    }

    /// `Dockerfile.*` names Docker at the top of the scanned directory, as
    /// Linguist's glob does from a repository root, and not below it.
    #[test]
    fn path_globs_match_from_the_scanned_directory() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("deploy")).unwrap();
        for file in ["Dockerfile.dev", "deploy/Dockerfile.prod"] {
            std::fs::write(tmp.path().join(file), "FROM scratch\n").unwrap();
        }
        let detected = Detector::detect_directory(tmp.path());
        let counts: Vec<(&str, usize)> = detected
            .iter()
            .map(|language| (language.name.as_str(), language.file_count))
            .collect();
        assert_eq!(counts, [("Docker", 1)]);
    }

    #[test]
    fn go_repo_with_makefile_detects_only_go() {
        assert_eq!(
            detected_names(&["go.mod", "Makefile", "cmd/x/main.go"]),
            vec!["go"]
        );
    }

    #[test]
    fn makefile_only_c_project_detects_c() {
        assert_eq!(detected_names(&["Makefile", "src/x.c"]), vec!["c"]);
    }

    #[test]
    fn c_sources_with_makefile_detect_c() {
        assert_eq!(detected_names(&["Makefile", "x.c"]), vec!["c"]);
    }

    #[test]
    fn makefile_with_go_source_detects_go() {
        assert_eq!(detected_names(&["Makefile", "main.go"]), vec!["go"]);
        assert_eq!(detected_names(&["Makefile", "index.js"]), vec!["node"]);
    }

    #[test]
    fn default_config_ranks_by_markers_not_file_count() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
        let scripts = tmp.path().join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        for index in 0_i32..50_i32 {
            std::fs::write(scripts.join(format!("tool{index}.py")), "print()\n").unwrap();
        }

        let mode = crate::config::Config::default().language.detection_mode;
        let names: Vec<String> = Detector::detect_directory_bounded(tmp.path(), mode)
            .into_iter()
            .map(|language| language.name)
            .collect();

        assert_eq!(names, vec!["rust"]);
    }

    /// A directory git would call a repository, holding `sources`.
    fn git_project(root: &Path, sources: &[&str]) {
        std::fs::create_dir_all(root.join(".git")).unwrap();
        for source in sources {
            let path = root.join(source);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "fn main() {}\n").unwrap();
        }
    }

    /// Whether bounded content detection of `root` ran the content scan
    /// rather than falling back to markers, which report no byte totals.
    fn content_scanned(root: &Path, budget: usize) -> bool {
        let detected = Detector::detect_directory_bounded_within(
            root,
            crate::config::types::DetectionMode::Content,
            budget,
        );
        assert!(!detected.is_empty(), "fixture must detect a language");
        detected.iter().all(|language| language.total_bytes > 0)
    }

    #[test]
    fn content_scan_runs_at_the_budget_and_falls_back_one_file_past_it() {
        let tmp = tempfile::tempdir().unwrap();
        git_project(tmp.path(), &["a.rs", "b.rs", "src/c.rs", "d.py"]);

        assert!(content_scanned(tmp.path(), 5), "under the budget");
        assert!(content_scanned(tmp.path(), 4), "exactly at the budget");
        assert!(!content_scanned(tmp.path(), 3), "one file past the budget");
    }

    #[test]
    fn excluded_files_do_not_spend_the_content_scan_budget() {
        let tmp = tempfile::tempdir().unwrap();
        git_project(
            tmp.path(),
            &[
                "main.rs",
                "lib.rs",
                "node_modules/a/index.js",
                "node_modules/b/index.js",
                "vendor/dep.py",
                "docs/guide.md",
            ],
        );

        assert!(content_scanned(tmp.path(), 2));
    }

    #[test]
    fn project_below_a_directory_named_vendor_is_scanned_minus_its_own_vendor() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("vendor").join("docs").join("project");
        git_project(&root, &["main.rs", "vendor/dep.py"]);

        let names: Vec<String> = Detector::detect_directory(&root)
            .into_iter()
            .map(|language| language.name)
            .collect();

        assert_eq!(names, vec!["rust"]);
    }
}
