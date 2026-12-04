//! Media-unlock checks: whether streaming and AI services are reachable, and unlocked, through
//! the proxy.
//!
//! Every check sends a few ordinary requests through a listener of the local core, the one its
//! [`Route`] names: the mixed port, where the core routes them like any other traffic, or the
//! unlock listener, which sends them to the node selected in the hidden unlock group (see
//! `runtime::unlock`); selecting that node is the caller's job. A check never
//! fails: whatever stops it from reaching a verdict is reported as [`Status::Unavailable`] with a
//! reason. Each service lives in its own module as a unit type implementing [`UnlockCheck`], plus
//! a pure `classify` function over the facts the requests returned, which the module's tests feed
//! canned responses. The detection rules come from how each service's public endpoints behave
//! (status codes, redirects, region markers in the page), so they can drift when a service changes;
//! `Unavailable` is the answer whenever a response no longer looks like any known shape.

mod bilibili;
mod cache;
mod chatgpt;
mod disney;
mod gemini;
mod netflix;
mod prime;
mod probe;
mod runner;
mod spotify;
mod tiktok;
mod youtube;

use std::io;

use serde::{Deserialize, Serialize};

use crate::{error_chain::error_chain, settings::CoreSettings};

pub use cache::UnlockCache;
pub use probe::Probe;
pub use runner::UnlockRunner;

/// A service the app can check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service {
    Netflix,
    DisneyPlus,
    YoutubePremium,
    Spotify,
    #[serde(rename = "chatgpt")]
    ChatGpt,
    Gemini,
    PrimeVideo,
    #[serde(rename = "tiktok")]
    TikTok,
    /// Bilibili's Hong Kong-only catalogue.
    BilibiliHk,
    /// Bilibili's Taiwan-only catalogue.
    BilibiliTw,
}

impl Service {
    /// Every service, in the order results are listed.
    pub const ALL: [Self; 10] = [
        Self::Netflix,
        Self::DisneyPlus,
        Self::YoutubePremium,
        Self::Spotify,
        Self::ChatGpt,
        Self::Gemini,
        Self::PrimeVideo,
        Self::TikTok,
        Self::BilibiliHk,
        Self::BilibiliTw,
    ];
}

/// Which way a check's requests leave the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    /// Through the mixed port, routed by the core's mode and rules like the user's traffic.
    #[default]
    CoreRouting,
    /// Through the unlock listener, to the node selected in the hidden unlock group whatever the
    /// rules say.
    ChosenNode,
}

impl Route {
    /// The port of the listener this route uses, from the core's settings.
    pub fn port(self, core: &CoreSettings) -> u16 {
        match self {
            Self::CoreRouting => core.mixed_port,
            Self::ChosenNode => core.unlock_port,
        }
    }
}

/// The verdict of one check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// The service works; `region` is the country it saw, as an uppercase ISO 3166 code, when the
    /// service reveals it.
    Unlocked { region: Option<String> },
    /// The service works but with a reduced catalogue, such as Netflix originals only.
    Partial { region: Option<String> },
    /// The service refuses this exit.
    Blocked,
    /// No verdict: the request failed, timed out, or the response matched no known shape.
    Unavailable(String),
}

/// A [`Status`] with the service it belongs to and when it was determined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub service: Service,
    pub status: Status,
    /// Seconds since the Unix epoch.
    pub checked_at: u64,
}

/// Why a probe, or the result cache, could not be used.
#[derive(Debug, thiserror::Error)]
pub enum UnlockError {
    #[error("proxy client could not be built: {0}")]
    Client(#[source] reqwest::Error),
    #[error("request URL is not valid: {0}")]
    Url(#[from] url::ParseError),
    /// A request got no usable response; the text is the whole cause chain.
    #[error("{0}")]
    Request(String),
    #[error("unlock cache I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("unlock cache is not valid: {0}")]
    Cache(#[from] serde_json::Error),
}

impl From<reqwest::Error> for UnlockError {
    fn from(error: reqwest::Error) -> Self {
        Self::Request(error_chain(&error))
    }
}

/// One service's check.
///
/// An implementation sends the requests it needs through the [`Probe`], reduces each response to
/// [`probe::Facts`], and returns the verdict of a pure `classify` function over them. It reports
/// every failure as [`Status::Unavailable`] instead of returning an error, so that one service
/// failing never hides the others' results. The runner bounds the whole call with a timeout, so an
/// implementation does not need its own.
pub(crate) trait UnlockCheck {
    /// Check the service through `probe`.
    fn check(&self, probe: &Probe) -> impl std::future::Future<Output = Status> + Send;
}
