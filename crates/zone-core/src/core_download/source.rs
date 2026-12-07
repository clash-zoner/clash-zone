//! Where a core download goes: GitHub or the mirror the user set, and the proxy on the way.

use url::Url;

use super::CoreDownloadError;

/// What a mirror template's `{path}` stands for: the part of a GitHub URL after its root.
const PATH: &str = "{path}";
/// GitHub's root, whose URLs a mirror rewrites.
pub(super) const GITHUB: &str = "https://github.com/";

/// `core.download.mirror`: where GitHub's downloads go instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadMirror {
    /// Put before the full GitHub URL, a slash between them: `https://gh-proxy.org/` turns
    /// `https://github.com/MetaCubeX/…` into `https://gh-proxy.org/https://github.com/MetaCubeX/…`.
    Prefix(String),
    /// A URL whose `{path}` stands for the part after `https://github.com/`, such as
    /// `https://mirror.example/{path}`.
    Template(String),
}

impl DownloadMirror {
    /// The mirror `text` names: a template when it has `{path}`, else a prefix. It is checked by
    /// rewriting a GitHub URL with it, which has to give an http or https URL with a host.
    pub fn parse(text: &str) -> Result<Self, CoreDownloadError> {
        let text = text.trim();
        let mirror = match text.contains(PATH) {
            true => Self::Template(text.to_owned()),
            false => Self::Prefix(text.to_owned()),
        };
        let github = Url::parse(GITHUB).map_err(|_| CoreDownloadError::InvalidMirror)?;
        mirror
            .url(
                &github,
                "MetaCubeX/mihomo/releases/latest/download/version.txt",
            )
            .map(|_| mirror)
    }

    /// `path` on GitHub, whose root is `github`, through this mirror.
    pub(super) fn url(&self, github: &Url, path: &str) -> Result<Url, CoreDownloadError> {
        let text = match self {
            Self::Prefix(prefix) => format!("{}/{github}{path}", prefix.trim_end_matches('/')),
            Self::Template(template) => template.replace(PATH, path),
        };
        Url::parse(&text)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            .ok_or(CoreDownloadError::InvalidMirror)
    }
}

/// `core.download.proxy`: the proxy every core download goes through, with its host and port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProxy(Url);

impl DownloadProxy {
    /// The proxy `text` names: an `http://`, `https://`, `socks5://` or `socks5h://` URL with a
    /// host, which the HTTP client takes as a proxy.
    pub fn parse(text: &str) -> Result<Self, CoreDownloadError> {
        Url::parse(text.trim())
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
                    && url.has_host()
                    && reqwest::Proxy::all(url.as_str()).is_ok()
            })
            .map(Self)
            .ok_or(CoreDownloadError::InvalidProxy)
    }
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::{DownloadMirror, DownloadProxy, GITHUB};

    #[test]
    fn a_mirror_rewrites_github_urls_as_a_prefix_or_a_template() {
        let rewritten = |text: &str| {
            DownloadMirror::parse(text)
                .and_then(|mirror| {
                    mirror.url(
                        &Url::parse(GITHUB).unwrap(),
                        "MetaCubeX/mihomo/releases/download/v1.19.34/version.txt",
                    )
                })
                .map(String::from)
                .map_err(|error| error.to_string())
        };
        let invalid = Err(
            "the download mirror is not a URL to put before GitHub's or one with {path}".to_owned(),
        );
        assert_eq!(
            [
                "https://gh-proxy.org/",
                " https://gh-proxy.org ",
                "https://mirror.example/github/{path}",
                "gh-proxy.org/",
                "ftp://mirror.example/",
                "",
                "{path}",
            ]
            .map(rewritten),
            [
                Ok(
                    "https://gh-proxy.org/https://github.com/MetaCubeX/mihomo/releases/download/\
                    v1.19.34/version.txt"
                        .to_owned()
                ),
                Ok(
                    "https://gh-proxy.org/https://github.com/MetaCubeX/mihomo/releases/download/\
                    v1.19.34/version.txt"
                        .to_owned()
                ),
                Ok(
                    "https://mirror.example/github/MetaCubeX/mihomo/releases/download/v1.19.34/\
                    version.txt"
                        .to_owned()
                ),
                invalid.clone(),
                invalid.clone(),
                invalid.clone(),
                invalid,
            ]
        );
    }

    #[test]
    fn a_proxy_is_an_http_or_socks_url_with_a_host() {
        assert_eq!(
            [
                "http://127.0.0.1:7890",
                "https://proxy.example:8443",
                " socks5://127.0.0.1:1080 ",
                "socks5h://[::1]:1080",
                "127.0.0.1:7890",
                "ftp://proxy.example:21",
                "http://",
            ]
            .map(|text| DownloadProxy::parse(text).is_ok()),
            [true, true, true, true, false, false, false]
        );
    }
}
