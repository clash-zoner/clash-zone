//! Downloading mihomo from GitHub's MetaCubeX/mihomo releases, when the user asks for it.
//!
//! A download goes in steps the caller drives, so that it can report each and ask the user in
//! between:
//!
//! 1. [`latest`] reads the latest release's tag from its `version.txt`.
//! 2. [`release`] finds this machine's asset in that release, and the SHA-256 digest GitHub's API
//!    lists for it. When the API cannot be reached, as from a network only a mirror gets out of,
//!    the download goes on without one, and the caller asks the user before installing it
//!    ([`Checksum::Unknown`]).
//! 3. [`download`] streams the asset into `<home>/bin` under a staging name and within a size
//!    limit, checks its digest and unpacks it, without running it.
//! 4. [`Staged::check`] runs the core in it for the first time: its `-v` has to report the
//!    release's version, and `mihomo -t` has to take the runtime config the app runs. A core
//!    whose checksum could not be checked is run only once the user said to trust it.
//! 5. [`Checked::install`] swaps it in for the core at `<home>/bin/mihomo` with one rename,
//!    keeping that one as `mihomo.previous`, which [`Installed::roll_back`] puts back when the new
//!    core does not start (`Session::run_downloaded_core`).
//!
//! GitHub's downloads, `version.txt` and the asset, can go to a mirror ([`DownloadMirror`]); its
//! API has none. Every request goes through the user's proxy ([`DownloadProxy`]) when they set
//! one, else directly and then through the running core's mixed port, as subscriptions do
//! ([`Source`]). A download dropped at any step leaves nothing behind, and [`sweep`] clears what
//! a crash left.

mod asset;
mod install;
mod source;
#[cfg(test)]
mod tests;
mod version;

use std::{io, path::PathBuf};

use reqwest::Response;
use serde::Deserialize;
use url::Url;

pub use install::{Checked, Checksum, Installed, Staged};
pub use source::{DownloadMirror, DownloadMirrorError, DownloadProxy, DownloadProxyError, Source};
pub use version::Version;

use self::asset::Target;
use crate::{AppPaths, runtime::ValidationError, supervisor};

/// The most `version.txt` or the API's listing of a release may take.
const LISTING_LIMIT: usize = 4 * 1024 * 1024;

/// Why a core download did not happen, or its core was not installed.
#[derive(Debug, thiserror::Error)]
pub enum CoreDownloadError {
    #[error("the download mirror does not make a URL of {0}")]
    InvalidMirror(String),
    #[error("a download address is not valid: {0}")]
    Url(#[from] url::ParseError),
    #[error("{host} could not be reached ({failures})")]
    Unreachable { host: String, failures: String },
    #[error("the download stopped: {0}")]
    Interrupted(reqwest::Error),
    #[error("the latest release's version.txt names no version")]
    NoVersion,
    #[error("the release has no mihomo for this system")]
    NoBuild,
    #[error("the download is larger than the {} MiB a core may be", .0 / 1024 / 1024)]
    TooLarge(u64),
    #[error("the download does not match the checksum GitHub lists for it")]
    DigestMismatch,
    #[error("the download is not a gzip archive: {0}")]
    NotGzip(io::Error),
    #[error("could not run {}: {source}", binary.display())]
    Run { binary: PathBuf, source: io::Error },
    #[error("{} does not report a mihomo version", .0.display())]
    NoReport(PathBuf),
    #[error("the downloaded core reports {reported}, not {expected}")]
    OtherVersion {
        expected: Version,
        reported: Version,
    },
    #[error("the downloaded core does not accept the current config: {0}")]
    Rejected(ValidationError),
    #[error("the downloaded core could not be stored: {0}")]
    Io(#[from] io::Error),
}

/// How far a download has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// The bytes received, of `total` where the server or GitHub's API said.
    Receiving { received: u64, total: Option<u64> },
    /// All of it came, whether its size was known or not: it is being checked against its digest
    /// and unpacked.
    Checking,
}

/// The asset of a release that runs on this machine, and what GitHub's API lists for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    url: Url,
    /// The SHA-256 of the `.gz`; `None` when the API could not be reached or lists none.
    digest: Option<[u8; 32]>,
    size: Option<u64>,
}

/// The cores this machine has, by the version each reports; `None` for one that is missing or
/// reports none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cores {
    /// The core found without a path in the settings: the system's, or the one the app was
    /// packaged with.
    pub installed: Option<Version>,
    /// The app's own download, at `download_path`.
    pub downloaded: Option<Version>,
    /// Where the app keeps the core it downloads ([`AppPaths::downloaded_core`]), there or not:
    /// the settings name it as `core.source`'s binary while it runs.
    pub download_path: PathBuf,
    /// Whether the system wraps its core with the rights TUN needs, as the NixOS module's TUN mode
    /// does: a downloaded core has no such rights, and cannot open the TUN device.
    pub tun_wrapper: bool,
}

/// The tag of the latest release, from its `version.txt`.
#[tracing::instrument(level = "debug", skip_all, err)]
pub async fn latest(source: &Source) -> Result<Version, CoreDownloadError> {
    let url = source.github("MetaCubeX/mihomo/releases/latest/download/version.txt")?;
    let text = source.fetch(&url, body).await?;
    Version::from_tag(&String::from_utf8_lossy(&text)).ok_or(CoreDownloadError::NoVersion)
}

/// This machine's asset in the release of `version`, with the digest and size GitHub's API lists
/// for it. An API that cannot be reached leaves them out; one that lists no such asset fails.
#[tracing::instrument(level = "debug", skip_all, fields(%version), err)]
pub async fn release(source: &Source, version: Version) -> Result<Release, CoreDownloadError> {
    let asset = Target::current()
        .ok_or(CoreDownloadError::NoBuild)?
        .asset(&version);
    let tag = version.tag();
    let url = source.github(&format!("MetaCubeX/mihomo/releases/download/{tag}/{asset}"))?;
    // A listing that does not come whole, or at all, is no digest: the download goes on unverified.
    let listing = source
        .fetch(
            &source.api(&format!("repos/MetaCubeX/mihomo/releases/tags/{tag}"))?,
            body,
        )
        .await;
    let listing = match listing {
        Ok(listing) => serde_json::from_slice::<Listing>(&listing)
            .inspect_err(|error| tracing::warn!(%error, "GitHub's listing of the release is not as expected"))
            .ok(),
        Err(error) => {
            tracing::warn!(%error, "no digest to check the download against");
            None
        }
    };
    let listed = match listing {
        Some(listing) => Some(
            listing
                .assets
                .into_iter()
                .find(|listed| listed.name == asset)
                .ok_or(CoreDownloadError::NoBuild)?,
        ),
        None => None,
    };
    Ok(Release {
        version,
        url,
        digest: listed
            .as_ref()
            .and_then(|listed| listed.digest.as_deref())
            .and_then(sha256),
        size: listed.map(|listed| listed.size),
    })
}

/// Download `release` into `<home>/bin` and unpack it, ready to be checked; see the module's steps.
#[tracing::instrument(level = "debug", skip_all, fields(version = %release.version), err)]
pub async fn download(
    source: &Source,
    paths: &AppPaths,
    release: &Release,
    progress: impl Fn(Progress),
) -> Result<Staged, CoreDownloadError> {
    install::stage(source, paths, release, progress).await
}

/// The cores this machine has.
pub async fn cores(paths: &AppPaths) -> Cores {
    let installed = match supervisor::locate_binary(None) {
        Some(binary) => version::of(&binary).await.ok(),
        None => None,
    };
    let download_path = paths.downloaded_core();
    let downloaded = match download_path.is_file() {
        true => version::of(&download_path).await.ok(),
        false => None,
    };
    Cores {
        installed,
        downloaded,
        download_path,
        tun_wrapper: std::path::Path::new(supervisor::TUN_WRAPPER).is_file(),
    }
}

/// Remove what downloads that never finished left in `<home>/bin`, as a crash or a kill can.
pub fn sweep(paths: &AppPaths) {
    install::sweep(paths)
}

/// GitHub's API's listing of a release, as much of it as a download needs.
#[derive(Debug, Deserialize)]
struct Listing {
    assets: Vec<Listed>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    name: String,
    size: u64,
    /// `sha256:` and the hex of the asset's SHA-256; older releases have none.
    #[serde(default)]
    digest: Option<String>,
}

/// The 32 bytes a `sha256:<hex>` digest names.
fn sha256(digest: &str) -> Option<[u8; 32]> {
    let hex = digest.strip_prefix("sha256:")?;
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    bytes.try_into().ok()
}

/// The body of `response`, of at most [`LISTING_LIMIT`] bytes.
async fn body(mut response: Response) -> Result<Vec<u8>, CoreDownloadError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| CoreDownloadError::Interrupted(error.without_url()))?
    {
        match body.len() + chunk.len() > LISTING_LIMIT {
            true => return Err(CoreDownloadError::TooLarge(LISTING_LIMIT as u64)),
            false => body.extend_from_slice(&chunk),
        }
    }
    Ok(body)
}
