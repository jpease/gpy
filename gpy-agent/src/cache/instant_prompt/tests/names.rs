use super::super::*;

/// The `prev_bg` token is filesystem-safe, deterministic, and `none` by default.
#[test]
fn prev_bg_token_sanitizes_and_defaults_to_none() {
    assert_eq!(prev_bg_token(None), "none");
    assert_eq!(prev_bg_token(Some("")), "none");
    assert_eq!(prev_bg_token(Some("blue")), "blue");
    // Non-alphanumerics (hex `#`, separators) collapse to `_` so the token is
    // a safe single filename component and never contains a `.`.
    assert_eq!(prev_bg_token(Some("#5277C3")), "_5277C3");
    assert_eq!(prev_bg_token(Some("bright-green")), "bright_green");
    assert!(
        !prev_bg_token(Some("a.b")).contains('.'),
        "token must never contain a dot (clear_unrefreshable_files relies on this)"
    );
}

/// Variant names are the ones `gpy prompt`'s `variant_suffix` asks for.
#[test]
fn cache_file_name_tail_spells_the_shell_variants() {
    let tails: Vec<String> = [CacheKind::Git, CacheKind::Lang]
        .into_iter()
        .flat_map(|kind| {
            SEGMENT_POSITIONS.map(|position| {
                CacheFileName {
                    key: "k",
                    kind,
                    position,
                    token: "none",
                    dialect: PromptDialect::ZshPrompt,
                }
                .tail()
            })
        })
        .collect();
    assert_eq!(
        tails,
        [
            "git.none.zsh",
            "git_first.none.zsh",
            "git_last.none.zsh",
            "git_first_last.none.zsh",
            "lang.none.zsh",
            "lang_first.none.zsh",
            "lang_last.none.zsh",
            "lang_first_last.none.zsh",
        ]
    );
}

/// Every name the writer produces parses back, including keys with dots.
#[test]
fn parse_cache_file_name_inverts_the_writer() {
    for key in ["repo", "_shome_srepo.x", "k.git.none"] {
        for kind in [CacheKind::Git, CacheKind::Lang] {
            for position in SEGMENT_POSITIONS {
                for dialect in PromptDialect::ALL {
                    let name = CacheFileName {
                        key,
                        kind,
                        position,
                        token: "_112233",
                        dialect,
                    };
                    let file_name = format!("{key}.{}", name.tail());
                    assert_eq!(parse_cache_file_name(&file_name), Some(name), "{file_name}");
                }
            }
        }
    }
}

#[test]
fn parse_cache_file_name_rejects_other_names() {
    for file_name in [
        ".tmp-123-4",
        "git.none.ansi",
        "repo.git.none.txt",
        "repo.gitx.none.ansi",
        "repo.git_middle.none.ansi",
        "repo.git.ansi",
        "prompt.fish",
    ] {
        assert_eq!(parse_cache_file_name(file_name), None, "{file_name}");
    }
}
