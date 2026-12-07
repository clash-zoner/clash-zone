//! Where a core download goes: GitHub or the mirror the user set, and the hops on the way, the
//! proxy the user set or else directly, then through the running core's mixed port.

use std::time::Duration;

use nutype::nutype;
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

/// A path on GitHub a mirror is tried on before it is taken.
const SAMPLE: &str = "MetaCubeX/mihomo/releases/latest/download/version.txt";

/// `core.download.mirror`: where GitHub's downloads go instead, trimmed.
///
/// With `{path}`, it is a URL whose `{path}` stands for the part after `https://github.com/`,
/// such as `https://mirror.example/{path}`. Without, it is put before the full GitHub URL, a
/// slash between them: `https://gh-proxy.org/` turns `https://github.com/MetaCubeX/…` into
/// `https://gh-proxy.org/https://github.com/MetaCubeX/…`. Only one that rewrites a GitHub URL
/// into an http or https URL with a host is made, or read from the settings.
#[nutype(
    sanitize(trim),
    validate(predicate = |mirror: &str| rewrite(mirror, GITHUB, SAMPLE).is_some()),
    derive(Debug, Clone, PartialEq, Eq, AsRef, Serialize, Deserialize)
)]
pub struct DownloadMirror(String);

impl DownloadMirror {
    /// `path` on GitHub, whose root is `github`, through this mirror.
    fn url(&self, github: &Url, path: &str) -> Result<Url, CoreDownloadError> {
        rewrite(self.as_ref(), github.as_str(), path)
            .ok_or_else(|| CoreDownloadError::InvalidMirror(path.to_owned()))
    }
}

/// `path` on GitHub, whose root is `github`, through `mirror`; `None` when that is not an http
/// or https URL with a host.
fn rewrite(mirror: &str, github: &str, path: &str) -> Option<Url> {
    let text = match mirror.contains(PATH) {
        true => mirror.replace(PATH, path),
        false => format!("{}/{github}{path}", mirror.trim_end_matches('/')),
    };
    Url::parse(&text)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

/// `core.download.proxy`: the proxy every core download goes through, trimmed. Only an
/// `http://`, `https://`, `socks5://` or `socks5h://` URL with a host, which the HTTP client
/// takes as a proxy, is made, or read from the settings.
#[nutype(
    sanitize(trim),
    validate(predicate = |proxy: &str| {
        Url::parse(proxy).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") && url.has_host()
        }) && reqwest::Proxy::all(proxy).is_ok()
    }),
    derive(Debug, Clone, PartialEq, Eq, AsRef, Serialize, Deserialize)
)]
pub struct DownloadProxy(String);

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
        let hops = match &settings.proxy {
            Some(proxy) => vec![Hop::Proxy(proxy.as_ref().to_owned())],
            None => match route {
                FetchRoute::Direct => vec![Hop::Direct],
                FetchRoute::ThenViaMixedPort(address) => {
                    vec![Hop::Direct, Hop::Proxy(address.http_url())]
                }
            },
        };
        Ok(Self {
            mirror: settings.mirror.clone(),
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

    /// What `read` makes of the answer to a GET of `url`, from the first hop whose answer it reads
    /// to the end, as subscriptions are fetched. A hop that fails to connect, times out, gets an
    /// error status or breaks off while `read` reads its body passes the request on to the next,
    /// where `read` starts over; any other error of `read`'s is the outcome. The error of a
    /// request no hop answered says how each failed.
    pub(super) async fn fetch<T, Read>(
        &self,
        url: &Url,
        mut read: impl FnMut(Response) -> Read,
    ) -> Result<T, CoreDownloadError>
    where
        Read: Future<Output = Result<T, CoreDownloadError>>,
    {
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
            let failure = match answer {
                Ok(response) => match read(response).await {
                    Ok(value) => return Ok(value),
                    Err(CoreDownloadError::Interrupted(broken)) => broken,
                    Err(other) => return Err(other),
                },
                Err(error) => error.without_url(),
            };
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
            let reason = error_chain(&failure);
            tracing::warn!(host = url.host_str(), way, "{reason}");
            failures.push(format!("{way}: {reason}"));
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
    use crate::settings::{CoreDownloadSettings, Settings};

    #[test]
    fn a_mirror_rewrites_github_urls_as_a_prefix_or_a_template() {
        let rewritten = |text: &str| {
            DownloadMirror::try_new(text).ok().map(|mirror| {
                mirror
                    .url(
                        &Url::parse(GITHUB).unwrap(),
                        "MetaCubeX/mihomo/releases/download/v1.19.34/version.txt",
                    )
                    .unwrap()
                    .to_string()
            })
        };
        let invalid = None;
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
                Some(
                    "https://gh-proxy.org/https://github.com/MetaCubeX/mihomo/releases/download/\
                    v1.19.34/version.txt"
                        .to_owned()
                ),
                Some(
                    "https://gh-proxy.org/https://github.com/MetaCubeX/mihomo/releases/download/\
                    v1.19.34/version.txt"
                        .to_owned()
                ),
                Some(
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
    fn the_settings_file_holds_a_mirror_and_a_proxy_trimmed_and_refuses_others() {
        let read = |table: &str| {
            toml::from_str::<Settings>(&format!("[core.download]\n{table}\n"))
                .map(|settings| settings.core.download)
                .is_ok_and(|download| {
                    download
                        == CoreDownloadSettings {
                            mirror: Some(DownloadMirror::try_new("https://gh-proxy.org/").unwrap()),
                            proxy: Some(DownloadProxy::try_new("socks5://127.0.0.1:1080").unwrap()),
                        }
                })
        };
        assert_eq!(
            [
                "mirror = \" https://gh-proxy.org/ \"\nproxy = \"socks5://127.0.0.1:1080 \"",
                "mirror = \"gh-proxy.org/\"\nproxy = \"socks5://127.0.0.1:1080\"",
                "mirror = \"https://gh-proxy.org/\"\nproxy = \"127.0.0.1:1080\"",
            ]
            .map(read),
            [true, false, false]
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
            .map(|text| DownloadProxy::try_new(text).is_ok()),
            [true, true, true, true, false, false, false]
        );
    }
}
