//! The HTTP clients of the app's own downloads, subscriptions and the core: each attempt at a
//! server is one hop, made directly or through a proxy.

use reqwest::{Client, ClientBuilder, Proxy};

/// One way to a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hop {
    /// Connect directly, ignoring any proxy configured in the environment.
    Direct,
    /// Through the proxy at this URL, such as the core's mixed listener or one the user set.
    Proxy(String),
}

impl Hop {
    /// A client builder that takes this hop; the caller adds its timeouts and user agent.
    pub(crate) fn client(&self) -> Result<ClientBuilder, reqwest::Error> {
        let builder = Client::builder();
        match self {
            Self::Direct => Ok(builder.no_proxy()),
            Self::Proxy(url) => Ok(builder.proxy(Proxy::all(url)?)),
        }
    }
}
