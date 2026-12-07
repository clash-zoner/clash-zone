//! Export and import of settings and profiles, to a file or a WebDAV server.
//!
//! A backup is one zip archive holding `manifest.json`, `settings.toml`, `profiles.toml`,
//! `profiles/*.yaml` and `overlays/*.yaml`. [`import`] validates the whole archive before it touches
//! the app's home, stages the files inside the home, and only then swaps them into place as one
//! journalled transaction, so a bad archive or a failed swap leaves the old data as it was, and a
//! swap cut off by a crash is finished by [`finish_interrupted_restore`] at the next start.
//!
//! Both directions are blocking file work: call them from `spawn_blocking`. The WebDAV client is
//! async and only moves archive bytes; [`export_bytes`] and [`import_bytes`] connect the two.

mod archive;
#[cfg(test)]
mod properties;
mod restore;
mod schedule;
mod verify;
mod webdav;

use std::io;

pub use archive::{Manifest, export, export_bytes, import, import_bytes};
pub(crate) use restore::finish_interrupted as finish_interrupted_restore;
pub use schedule::due;
pub use webdav::{RemoteBackup, WebDavClient};

use crate::{ProfileError, ProfileId, runtime::RuntimeError, settings::SettingsError};

/// Why a backup could not be made, restored, or moved to or from a WebDAV server.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("backup file I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("archive is not a valid zip file: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("current settings cannot be exported: {0}")]
    Settings(#[from] SettingsError),
    #[error("manifest is not valid: {0}")]
    Manifest(#[from] serde_json::Error),
    #[error("archive was made by a different app: `{0}`")]
    ForeignApp(String),
    #[error("archive format version {0} is not supported")]
    UnsupportedVersion(u32),
    #[error("archive has no `{0}`")]
    MissingEntry(&'static str),
    #[error("archive contains the unexpected entry `{0}`")]
    UnexpectedEntry(String),
    #[error("archive contains the symbolic link `{0}`")]
    Symlink(String),
    #[error("archive contains `{0}` more than once")]
    DuplicateEntry(String),
    #[error("archive is too large: `{0}` exceeds the size limit")]
    TooLarge(String),
    #[error("settings in the archive are not valid: {0}")]
    InvalidSettings(#[source] SettingsError),
    #[error("profiles index is not valid: {0}")]
    InvalidProfilesIndex(#[source] toml::de::Error),
    #[error("profiles in the archive are not valid: {0}")]
    InvalidProfiles(#[source] ProfileError),
    #[error("profile {id} in the archive cannot be read: {source}")]
    UnreadableProfile {
        id: ProfileId,
        #[source]
        source: ProfileError,
    },
    #[error("profile {id} in the archive would not start: {source}")]
    UnusableProfile {
        id: ProfileId,
        #[source]
        source: RuntimeError,
    },
    #[error("WebDAV URL is not valid: {0}")]
    Url(#[from] url::ParseError),
    #[error("`{0}` is not a usable backup name")]
    InvalidName(String),
    #[error("{0} is not a valid HTTP method")]
    Method(String),
    #[error("WebDAV request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("WebDAV {method} answered HTTP {status}")]
    Status {
        method: &'static str,
        status: reqwest::StatusCode,
    },
    #[error("WebDAV listing is not valid: {0}")]
    Listing(#[from] quick_xml::DeError),
}
