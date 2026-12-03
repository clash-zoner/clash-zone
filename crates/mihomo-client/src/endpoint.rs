use std::{fmt, path::PathBuf};

use url::Url;

/// Where a mihomo external controller listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// `-ext-ctl-unix` / `external-controller-unix`. mihomo creates the socket world-writable, so
    /// access control is the permission of the directory that holds it.
    Unix(PathBuf),
    /// `external-controller`: an `http://` or `https://` base URL, plus the controller `secret`
    /// when one is configured.
    Http { base: Url, secret: Option<Secret> },
}

/// A controller secret. `Debug` never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(secret: impl Into<String>) -> Self {
        Self(secret.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}
