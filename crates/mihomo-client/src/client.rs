use std::{sync::Arc, time::Duration};

use reqwest::{Method, Response};
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

use crate::{Endpoint, Error, Result};

/// Handle to one mihomo controller. Cloning is cheap and shares the connection pool.
#[derive(Debug, Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    endpoint: Endpoint,
    http: reqwest::Client,
    base: Url,
    /// How long a realtime stream may take to connect and upgrade.
    handshake: Duration,
    /// The TLS config of an `https` controller's realtime streams.
    tls: Option<Arc<rustls::ClientConfig>>,
}

/// How long a request may take before the client gives up.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Wait {
    /// Reads and small updates.
    Quick,
    /// Calls that make mihomo download or reload something.
    Slow,
    /// A delay test: its own timeout plus a margin for mihomo to answer.
    Probe(Duration),
}

impl Wait {
    fn limit(self) -> Duration {
        match self {
            Self::Quick => Duration::from_secs(5),
            Self::Slow => Duration::from_secs(30),
            Self::Probe(timeout) => timeout + Duration::from_secs(2),
        }
    }
}

/// The body of a request.
pub(crate) enum Payload {
    Empty,
    Json(serde_json::Value),
}

/// mihomo's error body: `{"message": "..."}`.
#[derive(Deserialize)]
struct ApiMessage {
    message: String,
}

impl Client {
    /// Build a client for `endpoint`. Nothing is sent until the first call.
    ///
    /// A realtime stream gets as long to connect and upgrade as a read gets to answer
    /// ([`Wait::Quick`]): both are one short exchange with a local or nearby controller.
    pub fn new(endpoint: Endpoint) -> Result<Self> {
        Self::with_handshake_limit(endpoint, Wait::Quick.limit())
    }

    /// Like [`Client::new`], with `handshake` as the time a realtime stream may take to connect,
    /// negotiate TLS and upgrade before it reports [`Error::HandshakeTimeout`] and retries.
    pub(crate) fn with_handshake_limit(endpoint: Endpoint, handshake: Duration) -> Result<Self> {
        let builder = reqwest::Client::builder().no_proxy();
        let (http, base, tls) = match &endpoint {
            Endpoint::Unix(path) => (
                builder.unix_socket(path.clone()).build()?,
                Url::parse("http://localhost/")?,
                None,
            ),
            Endpoint::Http { base, .. } => match base.scheme() {
                "http" => (builder.build()?, base.clone(), None),
                // The trust reqwest gives the REST calls, for the streams too: the platform's
                // verifier, which takes the certificates the system trusts, with the crypto
                // provider the process installed or else aws-lc-rs, as reqwest picks it.
                "https" => {
                    let provider = rustls::crypto::CryptoProvider::get_default()
                        .cloned()
                        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
                    let verifier = rustls_platform_verifier::Verifier::new(Arc::clone(&provider))?;
                    let tls = rustls::ClientConfig::builder_with_provider(provider)
                        .with_safe_default_protocol_versions()?
                        .dangerous()
                        .with_custom_certificate_verifier(Arc::new(verifier))
                        .with_no_client_auth();
                    (builder.build()?, base.clone(), Some(Arc::new(tls)))
                }
                other => return Err(Error::Scheme(other.to_owned())),
            },
        };
        Ok(Self {
            inner: Arc::new(Inner {
                endpoint,
                http,
                base,
                handshake,
                tls,
            }),
        })
    }

    /// How a realtime stream negotiates TLS: with the trust the REST calls have, for an `https`
    /// controller.
    pub(crate) fn tls(&self) -> Option<tokio_tungstenite::Connector> {
        self.inner
            .tls
            .as_ref()
            .map(|config| tokio_tungstenite::Connector::Rustls(Arc::clone(config)))
    }

    pub(crate) fn handshake_limit(&self) -> Duration {
        self.inner.handshake
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.inner.endpoint
    }

    /// The controller URL for `segments`, each percent-encoded as one path segment.
    pub(crate) fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.inner.base.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }

    /// The `Authorization` value for HTTP endpoints that have a secret.
    pub(crate) fn bearer(&self) -> Option<String> {
        match &self.inner.endpoint {
            Endpoint::Http {
                secret: Some(secret),
                ..
            } => Some(format!("Bearer {}", secret.expose())),
            Endpoint::Http { secret: None, .. } | Endpoint::Unix(_) => None,
        }
    }

    #[tracing::instrument(
        level = "debug",
        skip(self, query, payload),
        fields(path = %segments.join("/")),
        err(level = "debug")
    )]
    pub(crate) async fn call(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, String)],
        payload: Payload,
        wait: Wait,
    ) -> Result<Response> {
        let request = self
            .inner
            .http
            .request(method, self.url(segments))
            .query(query)
            .timeout(wait.limit());
        let request = match self.bearer() {
            Some(bearer) => request.header(reqwest::header::AUTHORIZATION, bearer),
            None => request,
        };
        let request = match payload {
            Payload::Empty => request,
            Payload::Json(body) => request.json(&body),
        };
        let response = request.send().await?;
        let status = response.status();
        match status.is_success() {
            true => Ok(response),
            false => {
                let body = response.bytes().await?;
                let message = serde_json::from_slice::<ApiMessage>(&body)
                    .map(|reply| reply.message)
                    .unwrap_or_else(|_| String::from_utf8_lossy(&body).into_owned());
                Err(Error::Api {
                    status: status.as_u16(),
                    message,
                })
            }
        }
    }

    /// `GET` and decode a JSON body.
    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        wait: Wait,
    ) -> Result<T> {
        let body = self
            .call(Method::GET, segments, query, Payload::Empty, wait)
            .await?
            .bytes()
            .await?;
        Ok(serde_json::from_slice(&body)?)
    }

    /// Send a request whose success response has no body worth reading.
    pub(crate) async fn act(
        &self,
        method: Method,
        segments: &[&str],
        payload: Payload,
        wait: Wait,
    ) -> Result<()> {
        self.call(method, segments, &[], payload, wait)
            .await
            .map(drop)
    }
}
