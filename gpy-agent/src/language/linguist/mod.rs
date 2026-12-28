//! Linguist-derived matchers: exact file names, path globs, extensions,
//! shebang interpreters and content heuristics over the generated
//! [`table`]. A port of `gengo-language` 0.15.1's lookup logic; refresh the
//! table with `scripts/gen-language-table.py`.

mod table;

use regex_automata::meta::Regex;
use std::borrow::Cow;
use std::path::Path;
use std::sync::LazyLock;

/// Shebang bytes considered (gengo's `MAX_SHEBANG_LENGTH`).
pub(super) const MAX_SHEBANG_LENGTH: usize = 50;

/// A language from the generated table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Language {
    name: &'static str,
    /// Tie-break among candidates no heuristic separates (0-100, default 50).
    priority: u8,
}

impl Language {
    const fn new(name: &'static str, priority: u8) -> Self {
        Self { name, priority }
    }

    /// Linguist's display name, e.g. `C++` or `JSON with Comments`.
    pub(crate) const fn name(self) -> &'static str {
        self.name
    }

    /// Languages a path alone names: exact file name, else path glob, else
    /// extension. `path` is relative to the directory being scanned, and its
    /// suffixes such as `.bak` must be stripped first.
    pub(crate) fn from_path(path: &Path) -> Cow<'static, [Self]> {
        let by_filename = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .map_or(&[][..], |name| lookup(&table::FILENAMES, name));
        if !by_filename.is_empty() {
            return Cow::Borrowed(by_filename);
        }
        let by_glob = Self::from_glob(path);
        if !by_glob.is_empty() {
            return Cow::Owned(by_glob);
        }
        Cow::Borrowed(
            path.extension()
                .and_then(std::ffi::OsStr::to_str)
                .map_or(&[][..], |extension| lookup(&table::EXTENSIONS, extension)),
        )
    }

    /// Languages whose glob matches the whole of `path`: `Dockerfile.*`
    /// matches at the top of the scanned directory, not below it.
    fn from_glob(path: &Path) -> Vec<Self> {
        let Some(text) = path.to_str() else {
            return Vec::new();
        };
        table::GLOBS
            .iter()
            .filter(|(_, patterns)| {
                patterns
                    .iter()
                    .any(|pattern| glob_matches(pattern, text.as_bytes()))
            })
            .map(|(language, _)| *language)
            .collect()
    }

    /// Picks one language from `path_candidates` (see [`Self::from_path`])
    /// and the file's leading `contents`: a shebang overrides the path, a
    /// single candidate wins, then content heuristics narrow the field, and
    /// the highest priority breaks any remaining tie (the last of equals).
    pub(crate) fn pick(
        path_candidates: &[Self],
        contents: &[u8],
        heuristics: &Heuristics,
    ) -> Option<Self> {
        let by_shebang = from_shebang(contents);
        let languages = if by_shebang.is_empty() {
            path_candidates
        } else {
            by_shebang
        };
        match languages {
            [] => return None,
            [only] => return Some(*only),
            _ => {}
        }

        // Lossy: `contents` is cut at a byte count, so it may end inside a
        // character, and a legacy-encoded byte must not hide the rest.
        let text = String::from_utf8_lossy(contents);
        let by_heuristics: Vec<Self> = languages
            .iter()
            .copied()
            .filter(|language| heuristics.matches(*language, &text))
            .collect();
        match by_heuristics.as_slice() {
            [] => highest_priority(languages),
            [only] => Some(*only),
            narrowed => highest_priority(narrowed),
        }
    }
}

/// The languages `key` maps to in a key-sorted table.
fn lookup(table: &'static [(&'static str, &'static [Language])], key: &str) -> &'static [Language] {
    table
        .binary_search_by(|(entry, _)| (*entry).cmp(key))
        .ok()
        .and_then(|index| table.get(index))
        .map_or(&[], |(_, languages)| languages)
}

fn highest_priority(languages: &[Language]) -> Option<Language> {
    languages
        .iter()
        .copied()
        .max_by_key(|language| language.priority)
}

/// Languages named by a `#!` first line: `/bin/X`, `/usr/bin/X` or
/// `/usr/local/bin/X`, optionally through `env`, with nothing after `X`.
fn from_shebang(contents: &[u8]) -> &'static [Language] {
    let line = contents
        .split(|&byte| byte == b'\n')
        .next()
        .unwrap_or_default();
    if !line.starts_with(b"#!") {
        return &[];
    }
    let head = String::from_utf8_lossy(line.get(..MAX_SHEBANG_LENGTH).unwrap_or(line));
    shebang_interpreter(head.trim_end())
        .map_or(&[], |interpreter| lookup(&table::INTERPRETERS, interpreter))
}

/// The interpreter of a trimmed shebang line; gengo's
/// `^#!(?:/usr(?:/local)?)?/bin/(?:env\s+)?([\w\d]+)\r?$`. Every table
/// interpreter is ASCII, so an ASCII word check gives the same lookups.
fn shebang_interpreter(line: &str) -> Option<&str> {
    let program = line.strip_prefix("#!")?;
    let command = program
        .strip_prefix("/usr/local")
        .or_else(|| program.strip_prefix("/usr"))
        .unwrap_or(program)
        .strip_prefix("/bin/")?;
    let is_word = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    let via_env = command
        .strip_prefix("env")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map(str::trim_start);
    match via_env {
        Some(interpreter) if is_word(interpreter) => Some(interpreter),
        _ => is_word(command).then_some(command),
    }
}

/// Whether `pattern` (one `*`, which never crosses a separator) matches all
/// of `path`, case-sensitively; `glob`'s `matches_path_with` as gengo used it.
fn glob_matches(pattern: &str, path: &[u8]) -> bool {
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return literal_eq(pattern.as_bytes(), path);
    };
    let Some(middle_end) = path.len().checked_sub(suffix.len()) else {
        return false;
    };
    match (
        path.get(..prefix.len()),
        path.get(prefix.len()..middle_end),
        path.get(middle_end..),
    ) {
        (Some(head), Some(middle), Some(tail)) => {
            literal_eq(prefix.as_bytes(), head)
                && literal_eq(suffix.as_bytes(), tail)
                && !middle.iter().any(|&byte| is_separator(byte))
        }
        _ => false,
    }
}

/// Byte equality in which any two path separators are equal (`/` and `\`
/// on Windows, as `glob` compares them).
fn literal_eq(pattern: &[u8], text: &[u8]) -> bool {
    pattern.len() == text.len()
        && pattern
            .iter()
            .zip(text)
            .all(|(&a, &b)| a == b || (is_separator(a) && is_separator(b)))
}

fn is_separator(byte: u8) -> bool {
    std::path::is_separator(char::from(byte))
}

/// The compiled content heuristics, for one scan.
///
/// A regex keeps its match caches, tens of KB each, for up to nine threads,
/// and every scan walks on new threads. A clone shares the compiled program
/// but not the caches, so they go when the scan ends.
pub(crate) struct Heuristics(Vec<(Language, Regex)>);

impl Heuristics {
    /// Heuristics with no match caches yet; compiled once per process.
    pub(crate) fn for_scan() -> Self {
        /// Only cloned, never matched with: its caches would stay.
        static COMPILED: LazyLock<Vec<(Language, Regex)>> = LazyLock::new(|| {
            table::HEURISTICS
                .iter()
                .filter_map(|(language, patterns)| {
                    Regex::new_many(patterns)
                        .ok()
                        .map(|regex| (*language, regex))
                })
                .collect()
        });
        Self(COMPILED.clone())
    }

    /// Whether any of `language`'s heuristics matches `text`; false for a
    /// language without heuristics.
    fn matches(&self, language: Language, text: &str) -> bool {
        self.0
            .iter()
            .find(|(candidate, _)| *candidate == language)
            .is_some_and(|(_, regex)| regex.is_match(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(languages: &[Language]) -> Vec<&'static str> {
        languages.iter().map(|language| language.name()).collect()
    }

    fn picked(candidates: &[Language], contents: &[u8]) -> Option<&'static str> {
        Language::pick(candidates, contents, &Heuristics::for_scan()).map(Language::name)
    }

    #[test]
    fn lookup_tables_are_sorted_and_unique_for_binary_search() {
        for table in [
            &table::FILENAMES[..],
            &table::EXTENSIONS,
            &table::INTERPRETERS,
        ] {
            assert!(
                table
                    .windows(2)
                    .all(|pair| matches!(pair, [a, b] if a.0 < b.0))
            );
        }
    }

    #[test]
    fn every_heuristic_compiles() {
        for (language, patterns) in &table::HEURISTICS {
            assert!(Regex::new_many(patterns).is_ok(), "{}", language.name());
        }
    }

    #[test]
    fn shebang_forms_name_the_interpreter() {
        for line in [
            "#!/bin/sh",
            "#!/bin/sh\n",
            "#!/bin/sh\r\n",
            "#!/usr/bin/env sh\r\n",
            "#!/usr/local/bin/sh  ",
            "#!/usr/bin/env \t sh",
        ] {
            assert_eq!(names(from_shebang(line.as_bytes())), ["Shell"], "{line:?}");
        }
        for line in [
            "#!/usr/localbin/sh",
            "#!/opt/bin/sh",
            "#!/usr/bin/env -S sh",
            "#!/usr/bin/env sh -e",
            "#!/usr/bin/envsh",
            "# !/bin/sh",
            "#!/bin/",
        ] {
            assert!(from_shebang(line.as_bytes()).is_empty(), "{line:?}");
        }
    }

    #[test]
    fn shebang_past_fifty_bytes_is_cut_off() {
        let padded = format!("#!/usr/bin/env{}sh", " ".repeat(40));
        assert_eq!(names(from_shebang(padded.as_bytes())), Vec::<&str>::new());
    }

    #[test]
    fn globs_match_a_whole_relative_path_without_crossing_separators() {
        assert_eq!(
            names(&Language::from_glob(Path::new("Dockerfile.dev"))),
            ["Docker"]
        );
        assert_eq!(
            names(&Language::from_glob(Path::new(".github/workflows/ci.yml"))),
            ["GitHub Workflow"]
        );
        assert_eq!(names(&Language::from_glob(Path::new(".env."))), [".Env"]);
        for path in [
            "repo/Dockerfile.dev",
            ".github/workflows/nested/ci.yml",
            "Dockerfile",
            "dockerfile.dev",
        ] {
            assert!(Language::from_glob(Path::new(path)).is_empty(), "{path}");
        }
    }

    /// The content scan must recognise every source extension that marker
    /// detection does. `csproj` and `sln` name project files, not sources.
    #[test]
    fn every_marker_extension_names_its_language() {
        use crate::language::detector::normalize_language_name;
        use crate::language::metadata::LANGUAGES;

        let missing: Vec<&str> = LANGUAGES
            .iter()
            .flat_map(|language| {
                language
                    .marker_extensions
                    .iter()
                    .filter(|extension| !["csproj", "sln"].contains(*extension))
                    .filter(|extension| {
                        !Language::from_path(Path::new(&format!("x.{extension}")))
                            .iter()
                            .any(|found| {
                                normalize_language_name(found.name()) == language.canonical
                            })
                    })
            })
            .copied()
            .collect();
        assert_eq!(missing, Vec::<&str>::new());
    }

    #[test]
    fn pick_prefers_shebang_then_heuristics_then_priority() {
        let header = Language::from_path(Path::new("x.h"));
        assert_eq!(names(&header), ["C", "C++", "Objective-C"]);
        let pick = |contents: &str| picked(&header, contents.as_bytes());
        assert_eq!(pick("#include <vector>\n"), Some("C++"));
        assert_eq!(pick("int x;\n"), Some("C"), "priority 75 breaks the tie");
        assert_eq!(pick("#!/usr/bin/env python3\n"), Some("Python"));
    }

    #[test]
    fn content_tells_objective_c_and_fsharp_from_languages_sharing_their_extensions() {
        for (file, contents, language) in [
            ("x.m", "@implementation A\n", "Objective-C"),
            ("x.m", "#import <Foundation/Foundation.h>\n", "Objective-C"),
            ("x.m", "f[x_] := x^2\n", "Wolfram"),
            ("x.fs", "module Program\nlet add x y = x + y\n", "F#"),
            ("x.fs", ": square dup * ;\n", "Forth"),
            ("x.h", "@interface A\n@end\n", "Objective-C"),
            ("x.h", "/**\n @class Foo\n */\nint x;\n", "C"),
        ] {
            let candidates = Language::from_path(Path::new(file));
            let name = picked(&candidates, contents.as_bytes());
            assert_eq!(name, Some(language), "{file}: {contents:?}");
        }
    }

    #[test]
    fn heuristics_read_content_that_is_not_utf8() {
        let header = Language::from_path(Path::new("x.h"));
        let pick = |contents: &[u8]| picked(&header, contents);
        assert_eq!(
            pick(b"// \xa9 2026\n#include <vector>\n"),
            Some("C++"),
            "a Latin-1 byte before the match"
        );
        let whole = "#include <vector>\n// é".as_bytes();
        let halved = whole.get(..whole.len().saturating_sub(1)).expect("prefix");
        assert!(std::str::from_utf8(halved).is_err());
        assert_eq!(pick(halved), Some("C++"), "character cut in half");
    }
}
