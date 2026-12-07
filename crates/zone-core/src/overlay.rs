//! Per-profile overrides: the user's own edits layered over a subscription.
//!
//! A subscription is refreshed from the provider, so edits made directly in its YAML would be lost
//! on the next update. An overlay is a small file next to it that survives updates, stored at
//! `overlays/<profile-id>.yaml`:
//!
//! ```yaml
//! prepend:   { rules: [...], proxies: [...], proxy-groups: [...] }
//! append:    { rules: [...], proxies: [...], proxy-groups: [...] }
//! override:  { <any top-level key>: <value> }   # deep merge
//! remove:    [ <top-level key>, ... ]
//! ```
//!
//! [`compose`] applies it to a parsed profile. A missing or empty file is an empty overlay, and
//! unknown keys are rejected so that a typo such as `prepand:` is reported instead of silently
//! ignored.

mod compose;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;

use std::{
    io,
    path::{Component, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};

use crate::{atomic::write_atomic, paths::AppPaths};

pub use compose::compose;

/// A profile's overlay: what to add, change and drop, applied in the order
/// `remove`, `override`, then `prepend` / `append`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overlay {
    #[serde(skip_serializing_if = "Insertions::is_empty")]
    pub prepend: Insertions,
    #[serde(skip_serializing_if = "Insertions::is_empty")]
    pub append: Insertions,
    /// Top-level keys to set. Mappings merge recursively; any other value replaces.
    #[serde(rename = "override", skip_serializing_if = "Mapping::is_empty")]
    pub overrides: Mapping,
    /// Top-level keys to delete from the profile.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
}

/// Entries an overlay adds to the front or the back of the profile's lists.
///
/// `proxies` and `proxy-groups` entries are identified by `name`: an entry that shares a name with
/// one already in the list replaces it, because mihomo rejects duplicate names. A rule, or an
/// entry without a name, is kept only at its first place in the list, since a later exact copy
/// could never match; see [`compose`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Insertions {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proxies: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proxy_groups: Vec<Value>,
}

impl Insertions {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Why an overlay could not be read, written or applied.
#[derive(Debug, thiserror::Error)]
pub enum OverlayError {
    #[error("overlay file I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("overlay is not valid: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
    #[error("{0:?} cannot be used as an overlay file name")]
    InvalidId(String),
    /// The profile (or an `override`) gave `key` a value that entries cannot be added to.
    #[error("{key} is not a sequence")]
    NotASequence { key: &'static str },
}

impl Overlay {
    /// Read the overlay of profile `id`, or an empty one when it has none.
    pub fn load(paths: &AppPaths, id: &str) -> Result<Self, OverlayError> {
        match std::fs::read_to_string(Self::file(paths, id)?) {
            // A file with no content, or only comments, parses as `null`.
            Ok(text) => Ok(serde_yaml_ng::from_str::<Option<Self>>(&text)?.unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, paths: &AppPaths, id: &str) -> Result<(), OverlayError> {
        Ok(write_atomic(
            &Self::file(paths, id)?,
            serde_yaml_ng::to_string(self)?.as_bytes(),
        )?)
    }

    /// `overlays/<id>.yaml`, for an `id` that is a single plain path component so that it cannot
    /// point outside the overlays directory.
    fn file(paths: &AppPaths, id: &str) -> Result<PathBuf, OverlayError> {
        match std::path::Path::new(id)
            .components()
            .collect::<Vec<_>>()
            .as_slice()
        {
            [Component::Normal(name)] if name.to_str() == Some(id) => {
                Ok(paths.overlays_dir().join(format!("{id}.yaml")))
            }
            _ => Err(OverlayError::InvalidId(id.to_owned())),
        }
    }
}
