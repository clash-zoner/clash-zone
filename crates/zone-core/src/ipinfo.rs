//! Exit IP and location through the proxy.
//!
//! [`IpInfoClient::lookup`] asks public geolocation providers in order and returns the first
//! usable answer. A provider that times out, answers with an error status, reports an error in its
//! JSON, or sends something unparseable is skipped; the error says what each one did only if all
//! of them failed. The providers are plain data, so tests (and a settings page) can point the
//! client elsewhere.

mod parse;

use std::time::Duration;

use reqwest::{
    Client, Proxy,
    header::{ACCEPT, USER_AGENT},
};
use serde::{Deserialize, Serialize};

use crate::error_chain::error_chain;

const CLASH_ZONE_USER_AGENT: &str = concat!("clash-zone/", env!("CARGO_PKG_VERSION"));

/// Where the exit is, as far as the answering provider knows. `ip` is always present; providers
/// differ in what else they tell, and a missing or empty field is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpInfo {
    pub ip: String,
    /// The country's name, such as `Japan`.
    pub country: Option<String>,
    /// The two-letter ISO 3166 code, such as `JP`.
    pub country_code: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    /// The autonomous system number, without the `AS` prefix.
    pub asn: Option<u32>,
    /// The organization that runs the network.
    pub org: Option<String>,
}

/// The public services [`IpInfoClient`] knows how to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    IpSb,
    IpapiCo,
    IpWhoIs,
    IpInfoIo,
}

impl ProviderKind {
    fn name(self) -> &'static str {
        match self {
            Self::IpSb => "ip.sb",
            Self::IpapiCo => "ipapi.co",
            Self::IpWhoIs => "ipwho.is",
            Self::IpInfoIo => "ipinfo.io",
        }
    }

    fn standard_url(self) -> &'static str {
        match self {
            Self::IpSb => "https://api.ip.sb/geoip",
            Self::IpapiCo => "https://ipapi.co/json",
            Self::IpWhoIs => "https://ipwho.is/",
            Self::IpInfoIo => "https://ipinfo.io/json",
        }
    }
}

/// A provider and the URL to ask it; `kind` picks how its reply is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub kind: ProviderKind,
    pub url: String,
}

impl Provider {
    /// The public providers, in the order they are tried.
    pub fn standard_chain() -> Vec<Self> {
        [
            ProviderKind::IpSb,
            ProviderKind::IpapiCo,
            ProviderKind::IpWhoIs,
            ProviderKind::IpInfoIo,
        ]
        .map(|kind| Self {
            kind,
            url: kind.standard_url().to_owned(),
        })
        .to_vec()
    }
}

/// How one provider failed during a lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderFailure {
    pub provider: ProviderKind,
    pub reason: String,
}

impl std::fmt::Display for ProviderFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.provider.name(), self.reason)
    }
}

/// Why an exit lookup failed.
#[derive(Debug, thiserror::Error)]
pub enum IpInfoError {
    #[error("proxy client could not be built: {0}")]
    Client(#[source] reqwest::Error),
    #[error("{}", error_chain(.0))]
    Request(#[from] reqwest::Error),
    #[error("HTTP {0}")]
    Status(reqwest::StatusCode),
    #[error("the reply is not the expected JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the provider reported an error: {0}")]
    Rejected(String),
    #[error("the reply has no IP address")]
    MissingIp,
    #[error("no provider answered: {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    AllFailed(Vec<ProviderFailure>),
}

/// Looks up the exit IP through a chain of providers.
pub struct IpInfoClient {
    http: Client,
    providers: Vec<Provider>,
    attempt_timeout: Duration,
}

impl IpInfoClient {
    /// A client that asks `providers` in order through `http`, giving each 8 seconds.
    pub fn new(http: Client, providers: Vec<Provider>) -> Self {
        Self {
            http,
            providers,
            attempt_timeout: Duration::from_secs(8),
        }
    }

    /// The standard providers, reached through the core's mixed port on `127.0.0.1`.
    pub fn through_mixed_port(mixed_port: u16) -> Result<Self, IpInfoError> {
        let http = Client::builder()
            .proxy(
                Proxy::all(format!("http://127.0.0.1:{mixed_port}"))
                    .map_err(IpInfoError::Client)?,
            )
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(IpInfoError::Client)?;
        Ok(Self::new(http, Provider::standard_chain()))
    }

    /// Give each provider `attempt_timeout` to answer before moving on to the next.
    pub fn with_attempt_timeout(self, attempt_timeout: Duration) -> Self {
        Self {
            attempt_timeout,
            ..self
        }
    }

    /// The exit's IP and location from the first provider that gives a usable answer.
    #[tracing::instrument(skip(self), err)]
    pub async fn lookup(&self) -> Result<IpInfo, IpInfoError> {
        let mut failures = Vec::new();
        for provider in &self.providers {
            let attempt = async {
                let response = self
                    .http
                    .get(&provider.url)
                    .header(USER_AGENT, CLASH_ZONE_USER_AGENT)
                    .header(ACCEPT, "application/json")
                    .send()
                    .await?;
                let status = response.status();
                let body = response.text().await?;
                match (status.is_success(), provider.kind) {
                    (false, _) => Err(IpInfoError::Status(status)),
                    (true, ProviderKind::IpSb) => parse::ip_sb(&body),
                    (true, ProviderKind::IpapiCo) => parse::ipapi_co(&body),
                    (true, ProviderKind::IpWhoIs) => parse::ipwho_is(&body),
                    (true, ProviderKind::IpInfoIo) => parse::ipinfo_io(&body),
                }
            };
            let reason = match tokio::time::timeout(self.attempt_timeout, attempt).await {
                Ok(Ok(info)) => return Ok(info),
                Ok(Err(error)) => error.to_string(),
                Err(_) => "timed out".to_owned(),
            };
            tracing::debug!(provider = provider.kind.name(), %reason, "provider failed");
            failures.push(ProviderFailure {
                provider: provider.kind,
                reason,
            });
        }
        Err(IpInfoError::AllFailed(failures))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_http::{FakeResponse, FakeServer};

    const JAPAN: &str = r#"{"ip":"203.0.113.7","country":"Japan","country_code":"JP","city":"Tokyo","asn":13335,"asn_organization":"Cloudflare, Inc."}"#;

    fn client(providers: Vec<Provider>) -> IpInfoClient {
        IpInfoClient::new(Client::builder().no_proxy().build().unwrap(), providers)
            .with_attempt_timeout(Duration::from_millis(400))
    }

    #[tokio::test]
    async fn falls_back_past_failing_providers() {
        let broken = FakeServer::start(|_| FakeResponse::new(500, "oops")).await;
        let limited = FakeServer::start(|_| {
            FakeResponse::new(200, r#"{"error":true,"reason":"RateLimited"}"#)
        })
        .await;
        let slow =
            FakeServer::start(|_| FakeResponse::new(200, "{}").delayed(Duration::from_secs(30)))
                .await;
        let working = FakeServer::start(|_| FakeResponse::new(200, JAPAN)).await;
        let unused = FakeServer::start(|_| FakeResponse::new(200, "{}")).await;
        let chain = vec![
            Provider {
                kind: ProviderKind::IpWhoIs,
                url: broken.url("/a"),
            },
            Provider {
                kind: ProviderKind::IpapiCo,
                url: limited.url("/b"),
            },
            Provider {
                kind: ProviderKind::IpInfoIo,
                url: slow.url("/c"),
            },
            Provider {
                kind: ProviderKind::IpSb,
                url: working.url("/geoip"),
            },
            Provider {
                kind: ProviderKind::IpWhoIs,
                url: unused.url("/d"),
            },
        ];
        let info = client(chain).lookup().await.unwrap();
        let traffic = |server: &FakeServer| {
            server
                .requests()
                .into_iter()
                .map(|request| {
                    (
                        request.method.clone(),
                        request.target.clone(),
                        request.header("user-agent").map(str::to_owned),
                    )
                })
                .collect::<Vec<_>>()
        };
        let user_agent = Some(CLASH_ZONE_USER_AGENT.to_owned());
        assert_eq!(
            (
                info,
                traffic(&broken),
                traffic(&limited),
                traffic(&slow),
                traffic(&working),
                traffic(&unused)
            ),
            (
                IpInfo {
                    ip: "203.0.113.7".into(),
                    country: Some("Japan".into()),
                    country_code: Some("JP".into()),
                    region: None,
                    city: Some("Tokyo".into()),
                    asn: Some(13335),
                    org: Some("Cloudflare, Inc.".into()),
                },
                vec![("GET".to_owned(), "/a".to_owned(), user_agent.clone())],
                vec![("GET".to_owned(), "/b".to_owned(), user_agent.clone())],
                vec![("GET".to_owned(), "/c".to_owned(), user_agent.clone())],
                vec![("GET".to_owned(), "/geoip".to_owned(), user_agent)],
                vec![],
            )
        );
    }

    #[tokio::test]
    async fn reports_every_failure_when_none_answers() {
        let broken = FakeServer::start(|_| FakeResponse::new(503, "")).await;
        let garbage = FakeServer::start(|_| FakeResponse::new(200, "<html>")).await;
        let slow =
            FakeServer::start(|_| FakeResponse::new(200, "{}").delayed(Duration::from_secs(30)))
                .await;
        let chain = vec![
            Provider {
                kind: ProviderKind::IpSb,
                url: broken.url("/"),
            },
            Provider {
                kind: ProviderKind::IpapiCo,
                url: garbage.url("/"),
            },
            Provider {
                kind: ProviderKind::IpInfoIo,
                url: slow.url("/"),
            },
        ];
        assert_eq!(
            client(chain).lookup().await.unwrap_err().to_string(),
            "no provider answered: ip.sb: HTTP 503 Service Unavailable; \
             ipapi.co: the reply is not the expected JSON: expected value at line 1 column 1; \
             ipinfo.io: timed out"
        );
    }

    #[tokio::test]
    async fn an_unreachable_proxy_fails_every_provider() {
        let free_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let error = IpInfoClient::through_mixed_port(free_port)
            .unwrap()
            .lookup()
            .await
            .unwrap_err();
        assert!(
            matches!(&error, IpInfoError::AllFailed(failures) if failures.len() == 4),
            "{error}"
        );
    }
}
