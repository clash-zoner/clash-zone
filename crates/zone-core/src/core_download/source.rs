//! Where a core download goes: GitHub or the mirror the user set, and the hops on the way, the
//! proxy the user set or else directly, then through the running core's mixed port.

use std::time::Duration;

use reqwest::Response;
use url::Url;

use super::CoreDownloadError;
use crate::{FetchRoute, error_chain::error_chain, http::Hop, settings::CoreDownloadSettings};

/// What a mirror template's `{path}` stands for: the part of a GitHub URL after its root.
const PATH: &str = "{path}";
/// GitHub's root, whose URLs a mirror rewrites.
const GITHUB: &str = "https://github.com/";
/// GitHub's API, which lists a release's digests and which no prefix mirror serves.
const API: &str = "https://api.github.com/";
/// Sent with every request: GitHub's API refuses requests without one.
const USER_AGENT: &str = "clash-zone";
/// How long a hop may take to connect, so that a GitHub that is blocked falls through to the next
/// hop this soon rather than after a whole download's timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a response may go without a byte.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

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
        mirror
            .url(
                &Url::parse(GITHUB)?,
                "MetaCubeX/mihomo/releases/latest/download/version.txt",
            )
            .map(|_| mirror)
    }

    /// `path` on GitHub, whose root is `github`, through this mirror.
    fn url(&self, github: &Url, path: &str) -> Result<Url, CoreDownloadError> {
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

/// The most a download may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Limits {
    /// The `.gz` as it comes in.
    pub download: u64,
    /// The core it unpacks to.
    pub core: u64,
}

impl Limits {
    /// A core is about 25 MiB packed and 40 MiB unpacked.
    const CORE: Self = Self {
        download: 64 * 1024 * 1024,
        core: 128 * 1024 * 1024,
    };
}

/// Where one core download goes and the way there, as the settings had them when it started.
#[derive(Debug, Clone)]
pub struct Source {
    mirror: Option<DownloadMirror>,
    /// Tried in order for each request, until one answers.
    hops: Vec<Hop>,
    github: Url,
    api: Url,
    pub(super) limits: Limits,
}

impl Source {
    /// The way `settings` set: GitHub or their mirror, through their proxy, or along `route`
    /// when they set none, which is directly and then through the running core's mixed port.
    pub fn new(
        settings: &CoreDownloadSettings,
        route: FetchRoute,
    ) -> Result<Self, CoreDownloadError> {
        let set = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let mirror = set(&settings.mirror)
            .as_deref()
            .map(DownloadMirror::parse)
            .transpose()?;
        let hops = match set(&settings.proxy)
            .as_deref()
            .map(DownloadProxy::parse)
            .transpose()?
        {
            Some(DownloadProxy(proxy)) => vec![Hop::Proxy(proxy.to_string())],
            None => match route {
                FetchRoute::Direct => vec![Hop::Direct],
                FetchRoute::ThenViaMixedPort(address) => {
                    vec![Hop::Direct, Hop::Proxy(address.http_url())]
                }
            },
        };
        Ok(Self {
            mirror,
            hops,
            github: Url::parse(GITHUB)?,
            api: Url::parse(API)?,
            limits: Limits::CORE,
        })
    }

    /// This source with GitHub and its API at `github` and `api`, and `limits`.
    #[cfg(test)]
    pub(super) fn at(self, github: &str, api: &str, limits: Limits) -> Self {
        Self {
            github: Url::parse(github).unwrap(),
            api: Url::parse(api).unwrap(),
            limits,
            ..self
        }
    }

    /// `path` on GitHub, such as `MetaCubeX/mihomo/releases/…`, through the mirror.
    pub(super) fn github(&self, path: &str) -> Result<Url, CoreDownloadError> {
        match &self.mirror {
            Some(mirror) => mirror.url(&self.github, path),
            None => Ok(self.github.join(path)?),
        }
    }

    /// `path` on GitHub's API, which no mirror stands in for.
    pub(super) fn api(&self, path: &str) -> Result<Url, CoreDownloadError> {
        Ok(self.api.join(path)?)
    }

    /// The answer to a GET of `url` from the first hop that gets a successful one. A hop that
    /// fails to connect, times out or gets an error status passes it on to the next; the error
    /// says how each failed.
    pub(super) async fn get(&self, url: &Url) -> Result<Response, CoreDownloadError> {
        let mut failures = Vec::new();
        for hop in &self.hops {
            let answer = async {
                let response = hop
                    .client()?
                    .user_agent(USER_AGENT)
                    .connect_timeout(CONNECT_TIMEOUT)
                    .read_timeout(READ_TIMEOUT)
                    .build()?
                    .get(url.clone())
                    .send()
                    .await?;
                response.error_for_status()
            }
            .await;
            match answer {
                Ok(response) => return Ok(response),
                Err(error) => {
                    let way = match hop {
                        Hop::Direct => "directly".to_owned(),
                        // Only the host and port: the URL may hold the proxy's password.
                        Hop::Proxy(proxy) => Url::parse(proxy).map_or_else(
                            |_| "through the proxy".to_owned(),
                            |proxy| {
                                format!(
                                    "through {}:{}",
                                    proxy.host_str().unwrap_or_default(),
                                    proxy.port_or_known_default().unwrap_or_default()
                                )
                            },
                        ),
                    };
                    let reason = error_chain(&error.without_url());
                    tracing::warn!(host = url.host_str(), way, "{reason}");
                    failures.push(format!("{way}: {reason}"));
                }
            }
        }
        Err(CoreDownloadError::Unreachable {
            host: url.host_str().unwrap_or_default().to_owned(),
            failures: failures.join("; "),
        })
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
