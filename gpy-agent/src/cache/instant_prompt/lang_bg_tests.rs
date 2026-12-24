//! The language segment's background file: the colour of the last pill
//! drawn, one file per dialect, beside the language entries.

use super::git_bg_tests::cache_with_repo;
use super::*;
use crate::config::types::ColorSpec;
use crate::ipc::LanguageInfo;
use crate::theme::ThemeManager;
use std::collections::HashMap;

/// Languages in `colors`, in order, each with a version so each is drawn.
fn languages(colors: &[&str]) -> Vec<LanguageInfo> {
    colors
        .iter()
        .enumerate()
        .map(|(index, color)| LanguageInfo {
            name: format!("lang{index}"),
            version: Some("1.0.0".to_owned()),
            color: ColorSpec::new(color).expect("a colour"),
        })
        .collect()
}

/// The recorded background for `dialect`, `None` when the file is absent.
fn recorded_bg(cache: &InstantPromptCache, repo: &Path, dialect: PromptDialect) -> Option<String> {
    let key = path_to_cache_key(&find_project_root(repo));
    let tail = format!("lang_bg.none.{}", dialect.cache_ext());
    let (dir, file_name) = cache_file_parts(&cache.cache_dir, &key, &tail);
    std::fs::read_to_string(dir.join(file_name)).ok()
}

fn write(cache: &InstantPromptCache, repo: &Path, colors: &[&str], palette: &Palette) {
    let theme = ThemeManager::builtin("default")
        .expect("builtin default theme")
        .get();
    cache
        .write_language_variants(
            repo,
            &languages(colors),
            &Config::default(),
            &theme,
            None,
            palette,
        )
        .expect("write languages");
}

/// The next chevron starts from the last pill drawn: the second of two
/// languages, the third of four (no more are drawn), and nothing when no
/// language is.
#[test]
fn language_write_records_the_last_pill_background_per_dialect() {
    let (_dir, cache, repo) = cache_with_repo();
    for (colors, expected) in [
        (&["green", "blue"][..], "blue"),
        (&["green", "blue", "red", "yellow"][..], "red"),
        (&[][..], ""),
    ] {
        write(&cache, &repo, colors, &Palette::default());
        for dialect in PromptDialect::ALL {
            assert_eq!(
                recorded_bg(&cache, &repo, dialect).as_deref(),
                Some(expected),
                "{colors:?} in {dialect:?}"
            );
        }
    }
}

/// A language whose colour the palette lacks has no pill: the last one that
/// has gives the colour, and there is none when no pill is drawn.
#[test]
fn language_background_skips_a_language_that_is_not_drawn() {
    let (_dir, cache, repo) = cache_with_repo();
    for (colors, expected) in [
        (&["green", "orange"][..], "green"),
        (&["orange", "blue"][..], "blue"),
        (&["orange"][..], ""),
    ] {
        write(&cache, &repo, colors, &Palette::default());
        for dialect in PromptDialect::ALL {
            assert_eq!(
                recorded_bg(&cache, &repo, dialect).as_deref(),
                Some(expected),
                "{colors:?} in {dialect:?}"
            );
        }
    }
}

/// Each dialect gets the colour as its shell spells it: index 196 is hex
/// only for Fish.
#[test]
fn language_background_is_spelled_for_each_shell() {
    let (_dir, cache, repo) = cache_with_repo();
    let palette = Palette::new(HashMap::from([("red".to_owned(), Color::Ansi256(196))]));

    write(&cache, &repo, &["red"], &palette);

    let recorded = |dialect| recorded_bg(&cache, &repo, dialect);
    assert_eq!(recorded(PromptDialect::Ansi).as_deref(), Some("#ff0000"));
    assert_eq!(recorded(PromptDialect::BashPrompt).as_deref(), Some("196"));
    assert_eq!(recorded(PromptDialect::ZshPrompt).as_deref(), Some("196"));
}

/// The file follows the language files' lifetime: a restarted agent, which
/// would not refresh it, clears it.
#[test]
fn restart_clear_removes_the_language_background() {
    let (_dir, cache, repo) = cache_with_repo();
    write(&cache, &repo, &["green"], &Palette::default());

    cache.clear_unrefreshable_files();

    for dialect in PromptDialect::ALL {
        assert_eq!(recorded_bg(&cache, &repo, dialect), None, "{dialect:?}");
    }
}

/// `lang_bg` parses as the background file, not as a language entry with an
/// unknown position: it is listed before `lang`.
#[test]
fn lang_bg_names_match_the_shared_vectors() {
    let vectors = include_str!("../../../../tests/fixtures/instant_cache_naming_vectors.tsv");
    let mut rows = 0_u32;
    for line in vectors.lines() {
        let mut columns = line.split('\t');
        if columns.next() != Some("langbgfile") {
            continue;
        }
        let (Some(ext), Some(expected)) = (columns.next(), columns.next()) else {
            panic!("short langbgfile row: {line}");
        };
        let dialect = PromptDialect::ALL
            .into_iter()
            .find(|dialect| dialect.cache_ext() == ext)
            .expect("langbgfile extension names a dialect");
        let name = CacheFileName {
            key: "k",
            kind: CacheKind::LangBg,
            position: SEGMENT_POSITIONS[0],
            token: NO_PREV_BG_TOKEN,
            dialect,
        };
        assert_eq!(name.tail(), expected);
        assert_eq!(parse_cache_file_name(&format!("k.{expected}")), Some(name));
        rows = rows.saturating_add(1);
    }
    assert_eq!(rows, 3, "one langbgfile row per dialect");
}
