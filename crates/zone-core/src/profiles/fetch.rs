use std::time::Duration;

use reqwest::{Client, Proxy, header::HeaderMap};
use url::Url;

use crate::ProxyAddress;

use super::{ProfileError, SubscriptionUsage, headers, validate::validate};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

/// How to reach a subscription server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchRoute {
    /// Connect directly, ignoring any proxy configured in the environment.
    Direct,
    /// Connect directly; if that fails, retry through the core's mixed listener at this address.
    ThenViaMixedPort(ProxyAddress),
}

/// One attempt at reaching the server.
#[derive(Debug, Clone, Copy)]
enum Hop<'a> {
    Direct,
    ViaMixedPort(&'a ProxyAddress),
}

/// A downloaded, validated subscription and the metadata its response headers announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Subscription {
    pub content: String,
    pub name: Option<String>,
    pub usage: Option<SubscriptionUsage>,
    pub update_minutes: Option<u32>,
    pub web_page: Option<String>,
}

/// Parse a subscription address; only http and https URLs with a host are accepted.
pub(super) fn parse_url(raw: &str) -> Result<Url, ProfileError> {
    Url::parse(raw.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or(ProfileError::InvalidUrl)
}

/// Download `url`, send `user_agent`, and validate the body as a profile.
///
/// Under [`FetchRoute::ThenViaMixedPort`] only a transport or HTTP-status failure triggers the
/// retry; a body that fails validation does not. The URL usually embeds an access token, so it is
/// never logged and is stripped from every error.
pub(super) async fn fetch_subscription(
    url: &Url,
    user_agent: &str,
    route: FetchRoute,
) -> Result<Subscription, ProfileError> {
    let (response_headers, body) = match route {
        FetchRoute::Direct => download(url, user_agent, Hop::Direct).await?,
        FetchRoute::ThenViaMixedPort(proxy) => match download(url, user_agent, Hop::Direct).await {
            Ok(response) => response,
            Err(direct) => {
                tracing::warn!(
                    host = url.host_str().unwrap_or_default(),
                    %proxy,
                    "direct download failed ({direct}); retrying through the core's proxy"
                );
                download(url, user_agent, Hop::ViaMixedPort(&proxy))
                    .await
                    .map_err(|proxied| ProfileError::FallbackFailed {
                        proxy: proxy.clone(),
                        direct: direct.to_string(),
                        proxied: proxied.to_string(),
                    })?
            }
        },
    };
    let text = String::from_utf8(body).map_err(|_| ProfileError::NotText)?;
    let content = text.trim_start_matches('\u{feff}').to_owned();
    validate(&content)?;
    // Not `to_str`: it rejects the raw UTF-8 some providers put in `content-disposition`.
    let header = |name: &str| {
        response_headers
            .get(name)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
    };
    Ok(Subscription {
        usage: header("subscription-userinfo")
            .as_deref()
            .and_then(headers::userinfo),
        update_minutes: header("profile-update-interval")
            .as_deref()
            .and_then(headers::update_minutes),
        name: header("content-disposition")
            .as_deref()
            .and_then(headers::filename),
        web_page: header("profile-web-page-url")
            .as_deref()
            .and_then(headers::web_page),
        content,
    })
}

async fn download(
    url: &Url,
    user_agent: &str,
    hop: Hop<'_>,
) -> Result<(HeaderMap, Vec<u8>), ProfileError> {
    let request_error = |error: reqwest::Error| ProfileError::Request(error.without_url());
    let builder = Client::builder()
        .user_agent(user_agent)
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT);
    let builder = match hop {
        Hop::Direct => builder.no_proxy(),
        Hop::ViaMixedPort(proxy) => {
            builder.proxy(Proxy::all(proxy.http_url()).map_err(request_error)?)
        }
    };
    let mut response = builder
        .build()
        .map_err(request_error)?
        .get(url.clone())
        .send()
        .await
        .map_err(request_error)?;
    let status = response.status();
    match status.is_success() {
        true => {}
        false => return Err(ProfileError::Status(status)),
    }
    let response_headers = response.headers().clone();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        match body.len() + chunk.len() > MAX_BODY_BYTES {
            true => {
                return Err(ProfileError::TooLarge {
                    limit: MAX_BODY_BYTES,
                });
            }
            false => body.extend_from_slice(&chunk),
        }
    }
    Ok((response_headers, body))
}
