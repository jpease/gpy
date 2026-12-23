//! Which CI provider answers for a git host: the `git.ci_hosts` entries and
//! the hosts known without one.

use super::types::ParseEnumError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Longest DNS name.
const MAX_HOST_BYTES: usize = 253;

/// A CI provider, reached through its own command-line client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiProvider {
    /// `GitHub`, through `gh`.
    GitHub,
    /// `GitLab`, through `glab`.
    GitLab,
}

impl CiProvider {
    /// The provider's name in `git.ci_hosts`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }
}

/// A host name with an optional port, lowercase. Its constructor accepts only
/// letters, digits, `-` and `.`, starting with a letter or digit, so a value
/// from a repository's remote URL can never be read as an option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostName(String);

impl HostName {
    /// Parse `host` or `host:port`; `None` for anything else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (name, port) = text
            .split_once(':')
            .map_or((text, None), |(name, port)| (name, Some(port)));
        let labels_valid = name.len() <= MAX_HOST_BYTES
            && name.split('.').all(|label| {
                label.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
        let port_valid = port.is_none_or(|digits| {
            digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u16>().is_ok()
        });
        (labels_valid && port_valid).then(|| Self(text.to_ascii_lowercase()))
    }

    /// The host, with its port when it has one.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One `git.ci_hosts` entry, written `host=provider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CiHost {
    host: HostName,
    provider: CiProvider,
}

impl FromStr for CiHost {
    type Err = ParseEnumError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parsed = text.split_once('=').and_then(|(host, provider)| {
            let named = match provider.trim().to_ascii_lowercase().as_str() {
                "github" => CiProvider::GitHub,
                "gitlab" => CiProvider::GitLab,
                _ => return None,
            };
            Some(Self {
                host: HostName::parse(host.trim())?,
                provider: named,
            })
        });
        parsed.ok_or_else(|| {
            ParseEnumError::new(
                "git.ci_hosts entry",
                text,
                "'<host>=github' or '<host>=gitlab'",
            )
        })
    }
}

impl TryFrom<String> for CiHost {
    type Error = ParseEnumError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<CiHost> for String {
    fn from(entry: CiHost) -> Self {
        entry.to_string()
    }
}

impl fmt::Display for CiHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", self.host.as_str(), self.provider.as_str())
    }
}

/// The provider of `host`: its `git.ci_hosts` entry, else the public service
/// that host is. Any other host has none. A host name alone is never taken as
/// a hint (`gitlab.example.com`): the remote URL comes from the repository, and
/// a CLI may send a token from its environment to whatever host it is given.
#[must_use]
pub fn provider_of(host: &HostName, entries: &[CiHost]) -> Option<CiProvider> {
    entries
        .iter()
        .find(|entry| entry.host == *host)
        .map(|entry| entry.provider)
        .or(match host.as_str() {
            "github.com" => Some(CiProvider::GitHub),
            "gitlab.com" => Some(CiProvider::GitLab),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::{CiHost, CiProvider, HostName, provider_of};

    fn host(text: &str) -> HostName {
        HostName::parse(text).expect("a host name")
    }

    #[test]
    fn only_public_services_and_listed_hosts_have_a_provider() {
        let listed: CiHost = "Git.Example.com = GitLab".parse().expect("entry");
        let entries = [listed];
        assert_eq!(
            provider_of(&host("github.com"), &[]),
            Some(CiProvider::GitHub)
        );
        assert_eq!(
            provider_of(&host("GitLab.com"), &[]),
            Some(CiProvider::GitLab)
        );
        assert_eq!(
            provider_of(&host("git.example.com"), &entries),
            Some(CiProvider::GitLab)
        );
        for unknown in [
            "gitlab.example.com",
            "github.com.example.com",
            "github.com:8443",
        ] {
            assert_eq!(provider_of(&host(unknown), &entries), None, "{unknown}");
        }
    }

    #[test]
    fn a_host_that_could_be_an_option_or_a_url_part_is_refused() {
        for bad in [
            "",
            "-h",
            "--hostname",
            ".com",
            "a..b",
            "a.-b",
            "a b",
            "a/b",
            "a@b",
            "a:",
            "a:x",
            "a:70000",
            "a:1:2",
            "a\n",
            "é.com",
            "a_b",
        ] {
            assert_eq!(HostName::parse(bad), None, "{bad:?}");
        }
        assert_eq!(host("Example.com:8443").as_str(), "example.com:8443");
    }

    #[test]
    fn an_entry_reads_back_as_written_and_a_bad_one_names_the_format() {
        let entry: CiHost = "git.example.com:8443=github".parse().expect("entry");
        assert_eq!(entry.to_string(), "git.example.com:8443=github");
        for bad in [
            "git.example.com",
            "git.example.com=gitea",
            "-x=github",
            "=github",
        ] {
            let error = bad.parse::<CiHost>().expect_err("refused").to_string();
            assert!(error.contains("'<host>=github'"), "{error}");
        }
    }
}
