use std::time::Duration;

use reqwest::{
    Client, Proxy,
    header::{ACCEPT_LANGUAGE, HeaderMap, HeaderValue},
    redirect::Policy,
};
use url::Url;

use super::UnlockError;

/// A desktop browser's identity: the services serve their normal web pages only to browsers.
const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";
/// Most of a page is markup; the markers the checks look for come early.
const MAX_BODY_BYTES: usize = 512 * 1024;
/// Header that carries the intended host when [`Probe`] is aimed at a fixed origin.
pub(super) const PROBE_HOST: &str = "x-probe-host";

/// Sends the checks' requests, through the proxy.
pub struct Probe {
    client: Client,
    /// Replaces the scheme, host and port of every request. Tests use it to point the checks at a
    /// local fake server; it is always `None` in the app.
    fixed_origin: Option<Url>,
}

impl Probe {
    /// A probe that goes through the core's mixed port on `127.0.0.1`.
    ///
    /// Requests follow up to five redirects, so a check sees the page a browser would end up on.
    pub fn through_mixed_port(mixed_port: u16) -> Result<Self, UnlockError> {
        Ok(Self {
            client: Client::builder()
                .proxy(
                    Proxy::all(format!("http://127.0.0.1:{mixed_port}"))
                        .map_err(UnlockError::Client)?,
                )
                .user_agent(BROWSER_USER_AGENT)
                .default_headers(HeaderMap::from_iter([(
                    ACCEPT_LANGUAGE,
                    HeaderValue::from_static("en-US,en;q=0.9"),
                )]))
                .redirect(Policy::limited(5))
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(UnlockError::Client)?,
            fixed_origin: None,
        })
    }

    /// A probe that sends every request to `origin` instead, with the intended host in
    /// [`PROBE_HOST`], and no proxy.
    #[cfg(test)]
    pub(super) fn against(origin: &str) -> Self {
        Self {
            client: Client::builder()
                .no_proxy()
                .redirect(Policy::limited(5))
                .build()
                .unwrap(),
            fixed_origin: Some(Url::parse(origin).unwrap()),
        }
    }

    /// GET `url` and keep what the checks look at.
    #[tracing::instrument(skip(self), err)]
    pub(super) async fn get(&self, url: &str) -> Result<Facts, UnlockError> {
        let url = Url::parse(url)?;
        let request = match &self.fixed_origin {
            None => self.client.get(url),
            Some(origin) => {
                let mut target = origin.clone();
                target.set_path(url.path());
                target.set_query(url.query());
                self.client
                    .get(target)
                    .header(PROBE_HOST, url.host_str().unwrap_or_default())
            }
        };
        let mut response = request.send().await?;
        let (status, url) = (response.status().as_u16(), response.url().clone());
        let mut body = Vec::new();
        while body.len() < MAX_BODY_BYTES {
            match response.chunk().await? {
                Some(chunk) => body.extend_from_slice(&chunk),
                None => break,
            }
        }
        Ok(Facts {
            status,
            url,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }
}

/// What a check learns from one response: the status, the URL the redirects ended on, and the
/// start of the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Facts {
    pub status: u16,
    pub url: Url,
    pub body: String,
}

impl Facts {
    /// The two uppercase letters that follow the first of `prefixes` found in the body, such as
    /// `HK` in `"countryCode":"HK"`.
    pub(super) fn region_after(&self, prefixes: &[&str]) -> Option<String> {
        prefixes.iter().find_map(|prefix| {
            let (_, rest) = self.body.split_once(prefix)?;
            let code = rest.get(..2)?;
            code.bytes()
                .all(|byte| byte.is_ascii_uppercase())
                .then(|| code.to_owned())
        })
    }

    /// Canned facts for classification tests.
    #[cfg(test)]
    pub(super) fn canned(status: u16, url: &str, body: &str) -> Self {
        Self {
            status,
            url: Url::parse(url).unwrap(),
            body: body.to_owned(),
        }
    }
}

/// The country named by a path segment such as `jp` or `hk-en`: its first two letters, uppercase.
pub(super) fn country_prefix(segment: &str) -> Option<String> {
    let (country, rest) = segment.split_at_checked(2)?;
    let well_formed = country.bytes().all(|byte| byte.is_ascii_lowercase())
        && (rest.is_empty() || rest.starts_with('-'));
    well_formed.then(|| country.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_region_markers() {
        let facts = Facts::canned(
            200,
            "https://example.com/",
            r#"{"GL":"jp","countryCode":"HK","other":"US"}"#,
        );
        assert_eq!(
            [
                facts.region_after(&["\"countryCode\":\""]),
                facts.region_after(&["\"GL\":\"", "\"countryCode\":\""]),
                facts.region_after(&["\"other\":\""]),
                facts.region_after(&["\"missing\":\""]),
            ],
            [
                Some("HK".to_owned()),
                Some("HK".to_owned()),
                Some("US".to_owned()),
                None
            ]
        );
    }

    #[test]
    fn reads_country_from_locale_segments() {
        assert_eq!(
            ["jp", "hk-en", "int", "en-gb", "J", "", "JP", "日本"].map(country_prefix),
            [
                Some("JP".to_owned()),
                Some("HK".to_owned()),
                None,
                Some("EN".to_owned()),
                None,
                None,
                None,
                None
            ]
        );
    }
}
