//! Rules that differ between the operating systems the app runs on. Each takes the platform as a
//! value, so every platform's rule can be tested on any of them.

use crate::settings::CoreSource;

/// An operating system whose rules differ for the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Macos,
}

impl Platform {
    /// The platform this build runs on.
    pub const fn current() -> Self {
        match cfg!(target_os = "macos") {
            true => Self::Macos,
            false => Self::Linux,
        }
    }
}

/// Whether the app can turn TUN on for a core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunSupport {
    Available,
    /// Only for an attached core. On macOS a TUN device needs root, and in v1 the app has no
    /// privileged helper for its own core, so TUN needs a core that already runs as root, such
    /// as a system service the app attaches to.
    AttachOnly,
}

impl TunSupport {
    /// What TUN can do for a core from `source` on `platform`.
    pub fn of(source: &CoreSource, platform: Platform) -> Self {
        match (platform, source) {
            (Platform::Macos, CoreSource::Managed { .. }) => Self::AttachOnly,
            (Platform::Macos, CoreSource::Attach { .. })
            | (Platform::Linux, CoreSource::Managed { .. } | CoreSource::Attach { .. }) => {
                Self::Available
            }
        }
    }
}
