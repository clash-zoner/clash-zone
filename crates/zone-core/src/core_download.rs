//! Downloading mihomo from GitHub's MetaCubeX/mihomo releases, when the user asks for it.
//!
//! The user can send GitHub's downloads to a mirror ([`DownloadMirror`]) and every request
//! through a proxy of their own ([`DownloadProxy`]); both are `core.download` in the settings.

mod source;

pub use source::{DownloadMirror, DownloadProxy};

/// Why a core download did not happen, or its core was not installed.
#[derive(Debug, thiserror::Error)]
pub enum CoreDownloadError {
    #[error("the download mirror is not a URL to put before GitHub's or one with {{path}}")]
    InvalidMirror,
    #[error(
        "the download proxy is not an http://, https://, socks5:// or socks5h:// URL with a host"
    )]
    InvalidProxy,
}
