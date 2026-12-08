//! Locale fallback for the git child process, applied on macOS only.
//!
//! When none of `LANG`, `LC_ALL` and `LANGUAGE` is set to a non-empty value,
//! git runs with `LANG=C`. Measured on macOS, a git built with GNU gettext,
//! such as Homebrew's, starts about 1.5 ms slower without a locale in the
//! environment; Apple's git is unaffected. The output this crate parses does
//! not depend on locale.
//!
//! The fallback is `LANG` rather than `LC_ALL` because `LANG` ranks lowest of
//! the locale variables, so `LC_MESSAGES` and the other category variables
//! still take effect. Those category variables alone do not suppress the
//! fallback: git was measured just as slow with only `LC_MESSAGES` set. A
//! non-empty `LANGUAGE` does suppress it, because that message-language list
//! is ignored in the C locale and the user's choice would be lost. An empty
//! value counts as unset.
//!
//! A user can see two effects when the fallback applies: git's error text,
//! which GPY shows in warnings, is English rather than the macOS system
//! language, and programs git itself starts (a `filter` driver, for example)
//! inherit `LANG=C`.

use std::ffi::OsString;

/// The variable and value to add to git's environment, or `None` when `var`
/// reports a non-empty `LANG`, `LC_ALL` or `LANGUAGE`.
///
/// `var` reads one environment variable; taking it as an argument keeps the
/// decision independent of the process environment.
pub(super) fn fallback(
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<(&'static str, &'static str)> {
    let names_locale = |name| var(name).is_some_and(|value| !value.is_empty());
    if ["LANG", "LC_ALL", "LANGUAGE"].into_iter().any(names_locale) {
        None
    } else {
        Some(("LANG", "C"))
    }
}

#[cfg(test)]
mod tests {
    use super::fallback;
    use std::ffi::OsString;

    /// Variables in the environment, as `(name, value)`.
    type Vars<'a> = &'a [(&'a str, &'a str)];
    /// A label, an environment, and the fallback expected for it.
    type Case<'a> = (&'a str, Vars<'a>, Option<(&'a str, &'a str)>);

    /// The fallback chosen for an environment holding exactly `vars`.
    fn fallback_for(vars: &[(&str, &str)]) -> Option<(&'static str, &'static str)> {
        fallback(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    #[test]
    fn fallback_is_lang_c_only_when_lang_lc_all_and_language_name_no_locale() {
        let lang_c = Some(("LANG", "C"));
        let cases: [Case<'_>; 11] = [
            ("nothing set", &[], lang_c),
            ("LANG set", &[("LANG", "de_DE.UTF-8")], None),
            ("LC_ALL set", &[("LC_ALL", "en_US.UTF-8")], None),
            (
                "both set",
                &[("LANG", "de_DE.UTF-8"), ("LC_ALL", "C")],
                None,
            ),
            ("LANG empty, LC_ALL unset", &[("LANG", "")], lang_c),
            ("both empty", &[("LANG", ""), ("LC_ALL", "")], lang_c),
            (
                "LANG empty, LC_ALL set",
                &[("LANG", ""), ("LC_ALL", "C")],
                None,
            ),
            (
                "only LC_MESSAGES set",
                &[("LC_MESSAGES", "fr_FR.UTF-8")],
                lang_c,
            ),
            ("only LANGUAGE set", &[("LANGUAGE", "fr:de")], None),
            ("LANGUAGE empty", &[("LANGUAGE", "")], lang_c),
            (
                "LANGUAGE and LC_MESSAGES set",
                &[("LANGUAGE", "fr"), ("LC_MESSAGES", "fr_FR.UTF-8")],
                None,
            ),
        ];
        for (label, vars, expected) in cases {
            assert_eq!(fallback_for(vars), expected, "{label}");
        }
    }
}
