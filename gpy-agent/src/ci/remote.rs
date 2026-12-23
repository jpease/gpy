//! Reading a host and repository out of a git remote URL.
//!
//! The URL comes from the repository, so it is untrusted: each part becomes a
//! type whose constructor accepts only the characters a forge allows, and
//! nothing that starts with `-`.

use crate::config::ci_hosts::HostName;

/// Longest repository path accepted, in bytes.
const MAX_PATH_BYTES: usize = 1024;

/// A repository's path on its host, such as `owner/name` or
/// `group/subgroup/name`: two or more segments, no `.git` suffix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoPath(String);

impl RepoPath {
    fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim_matches('/');
        let path = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        let valid = path.len() <= MAX_PATH_BYTES
            && path.contains('/')
            && path.split('/').all(|segment| {
                !matches!(segment, "" | "." | "..")
                    && !segment.starts_with('-')
                    && segment
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            });
        valid.then(|| Self(path.to_owned()))
    }

    /// The whole path.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The path as `GitHub`'s owner and name; `None` when it is nested deeper.
    pub(crate) fn owner_and_name(&self) -> Option<(&str, &str)> {
        self.0
            .split_once('/')
            .filter(|(_, name)| !name.contains('/'))
    }
}

/// Where a remote URL points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Remote {
    /// The forge's host, with a port only for a non-default HTTP(S) one.
    pub(crate) host: HostName,
    /// The repository on that host.
    pub(crate) path: RepoPath,
}

impl Remote {
    /// Parse an HTTP(S), SSH, git or scp-like (`user@host:path`) URL. `None`
    /// for a local path and for any value a forge would not have issued.
    pub(crate) fn parse(url: &str) -> Option<Self> {
        let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
            let (authority, path) = rest.split_once('/')?;
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_user, host)| host);
            (Self::web_host(scheme, host)?, path)
        } else {
            // scp-like: the colon comes before any slash.
            let (authority, path) = url.split_once(':')?;
            let host = authority
                .split_once('@')
                .map_or(authority, |(_user, host)| host);
            (HostName::parse(host)?, path)
        };
        Some(Self {
            host,
            path: RepoPath::parse(path)?,
        })
    }

    /// The forge's web host for `host[:port]` of a `scheme` URL. An SSH or git
    /// port says nothing about the web server, so only an HTTP(S) one is kept.
    fn web_host(scheme: &str, authority: &str) -> Option<HostName> {
        let (name, port) = authority
            .split_once(':')
            .map_or((authority, None), |(name, port)| (name, Some(port)));
        match (scheme, port) {
            ("https", None | Some("443"))
            | ("http", None | Some("80"))
            | ("ssh" | "git" | "git+ssh" | "ssh+git", _) => HostName::parse(name),
            ("https" | "http", Some(_)) => HostName::parse(authority),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Remote;

    fn parts(url: &str) -> Option<(String, String)> {
        Remote::parse(url).map(|remote| {
            (
                remote.host.as_str().to_owned(),
                remote.path.as_str().to_owned(),
            )
        })
    }

    #[test]
    fn every_url_form_names_the_same_repository() {
        let expected = Some(("github.com".to_owned(), "owner/name".to_owned()));
        for url in [
            "https://github.com/owner/name.git",
            "https://github.com/owner/name",
            "https://github.com/owner/name/",
            "https://user:secret@GitHub.com/owner/name.git",
            "https://github.com:443/owner/name.git",
            "ssh://git@github.com/owner/name.git",
            "ssh://git@github.com:22/owner/name.git",
            "git://github.com/owner/name.git",
            "git@github.com:owner/name.git",
            "github.com:owner/name",
            "git@github.com:/owner/name.git",
        ] {
            assert_eq!(parts(url), expected, "{url}");
        }
    }

    #[test]
    fn nested_groups_and_http_ports_are_kept() {
        assert_eq!(
            parts("https://git.example.com:8443/group/sub/name.git"),
            Some((
                "git.example.com:8443".to_owned(),
                "group/sub/name".to_owned()
            ))
        );
        let nested = Remote::parse("git@git.example.com:group/sub/name.git").expect("remote");
        assert_eq!(nested.path.owner_and_name(), None);
    }

    #[test]
    fn hostile_and_local_urls_are_refused() {
        for url in [
            "",
            "/srv/git/name.git",
            "../name.git",
            "file:///srv/git/owner/name.git",
            "ext::sh -c touch% /tmp/x",
            "https://github.com/name",
            "https://github.com/-owner/name",
            "https://github.com/owner/--hostname=evil.example",
            "https://github.com/owner/../name",
            "https://github.com/owner/na me",
            "https://github.com/owner/name?x=1",
            "https://github.com/owner/$(id)",
            "https://github.com/owner/na\nme",
            "https://github.com/owner%2Fname/x",
            "https://-oProxyCommand=x/owner/name",
            "ssh://-oProxyCommand=x/owner/name",
            "-oProxyCommand=x:owner/name",
            "git@@evil.example/x:owner/name",
            "https:///owner/name",
        ] {
            assert_eq!(parts(url), None, "{url:?}");
        }
    }
}
