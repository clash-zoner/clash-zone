use std::{collections::BTreeMap, time::Duration};

use serde::Deserialize;

use super::basic::empty_as_none;

/// A proxy or a proxy group, as in `GET /proxies` and `GET /proxies/{name}`.
///
/// Group-only fields (`now`, `all`, `fixed`, `test_url`, `hidden`, `icon`) are empty for plain
/// proxies.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Proxy {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ProxyKind,
    #[serde(default)]
    pub alive: bool,
    #[serde(default)]
    pub udp: bool,
    #[serde(default)]
    pub history: Vec<DelayRecord>,
    /// Delay history per test URL, for tests run with a URL other than the group's own.
    #[serde(default)]
    pub extra: BTreeMap<String, UrlHistory>,
    #[serde(default, rename = "provider-name", deserialize_with = "empty_as_none")]
    pub provider_name: Option<String>,
    #[serde(default, deserialize_with = "empty_as_none")]
    pub now: Option<String>,
    #[serde(default)]
    pub all: Vec<String>,
    #[serde(default, deserialize_with = "empty_as_none")]
    pub fixed: Option<String>,
    #[serde(default, rename = "testUrl", deserialize_with = "empty_as_none")]
    pub test_url: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, deserialize_with = "empty_as_none")]
    pub icon: Option<String>,
}

/// The `type` of a [`Proxy`]. Types this client does not know yet map to `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum ProxyKind {
    Direct,
    Reject,
    RejectDrop,
    Compatible,
    Pass,
    PassRule,
    Dns,
    Shadowsocks,
    ShadowsocksR,
    Snell,
    Socks5,
    Http,
    Vmess,
    Vless,
    Trojan,
    Hysteria,
    Hysteria2,
    WireGuard,
    Tuic,
    Ssh,
    Mieru,
    AnyTLS,
    Selector,
    #[serde(rename = "URLTest")]
    UrlTest,
    Fallback,
    LoadBalance,
    Relay,
    #[serde(other)]
    Other,
}

impl ProxyKind {
    /// Whether this is a policy group whose members are listed in [`Proxy::all`].
    pub const fn is_group(self) -> bool {
        match self {
            Self::Selector | Self::UrlTest | Self::Fallback | Self::LoadBalance | Self::Relay => {
                true
            }
            Self::Direct
            | Self::Reject
            | Self::RejectDrop
            | Self::Compatible
            | Self::Pass
            | Self::PassRule
            | Self::Dns
            | Self::Shadowsocks
            | Self::ShadowsocksR
            | Self::Snell
            | Self::Socks5
            | Self::Http
            | Self::Vmess
            | Self::Vless
            | Self::Trojan
            | Self::Hysteria
            | Self::Hysteria2
            | Self::WireGuard
            | Self::Tuic
            | Self::Ssh
            | Self::Mieru
            | Self::AnyTLS
            | Self::Other => false,
        }
    }
}

/// One delay measurement; `delay` is 0 when the test failed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DelayRecord {
    pub time: String,
    pub delay: u16,
}

/// Delay history for one test URL inside [`Proxy::extra`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UrlHistory {
    #[serde(default)]
    pub alive: bool,
    #[serde(default)]
    pub history: Vec<DelayRecord>,
}

/// Result of a single-proxy delay test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Delay {
    pub delay: u16,
}

/// Parameters of a delay test: the URL to fetch through the proxy and how long to wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelayTest {
    pub url: String,
    pub timeout: Duration,
    /// Expected HTTP status, such as `204` or `200-299`; any status counts when unset.
    pub expected: Option<String>,
}

impl DelayTest {
    pub fn new(url: impl Into<String>, timeout: Duration) -> Self {
        Self {
            url: url.into(),
            timeout,
            expected: None,
        }
    }

    pub fn expecting(self, status: impl Into<String>) -> Self {
        Self {
            expected: Some(status.into()),
            ..self
        }
    }

    /// The `url`, `timeout` (milliseconds) and optional `expected` query of the delay endpoints.
    pub(crate) fn query(&self) -> Vec<(&'static str, String)> {
        [
            ("url", self.url.clone()),
            ("timeout", self.timeout.as_millis().to_string()),
        ]
        .into_iter()
        .chain(
            self.expected
                .iter()
                .map(|status| ("expected", status.clone())),
        )
        .collect()
    }
}
