//! Downloading mihomo from GitHub's MetaCubeX/mihomo releases, when the user asks for it.
//!
//! The user can send GitHub's downloads to a mirror ([`DownloadMirror`]) and every request
//! through a proxy of their own ([`DownloadProxy`]); both are `core.download` in the settings.

#[expect(dead_code, reason = "the download that picks the asset comes next")]
mod asset;
mod source;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the download that checks versions comes next")
)]
mod version;

pub use source::{DownloadMirror, DownloadProxy};
pub use version::Version;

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
