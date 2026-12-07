//! The backend for the desktop the app is running on.

use serde::{Deserialize, Serialize};

use super::{
    GnomeProxy, GnomeSnapshot, KdeProxy, KdeSnapshot, MacosProxy, MacosSnapshot, ManualProxy,
    ProcessRunner, SnapshotSaved, SysProxyError, SystemProxy,
};

/// Whichever backend [`DesktopProxy::detect`] chose, running real processes.
///
/// [`SystemProxy`] futures are not object safe, so a runtime choice of backend is an enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopProxy {
    Gnome(GnomeProxy<ProcessRunner>),
    Kde(KdeProxy<ProcessRunner>),
    Macos(MacosProxy<ProcessRunner>),
}

/// A snapshot tagged with the backend that took it, so a restore file left by another desktop is
/// refused instead of being misapplied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "kebab-case")]
pub enum DesktopSnapshot {
    Gnome(GnomeSnapshot),
    Kde(KdeSnapshot),
    Macos(MacosSnapshot),
}

impl DesktopProxy {
    /// The backend for this machine: macOS, or the desktop named by `XDG_CURRENT_DESKTOP`.
    /// `None` on any other desktop, where the user has to set the proxy by hand.
    pub fn detect() -> Option<Self> {
        match cfg!(target_os = "macos") {
            true => Some(Self::Macos(MacosProxy::new(ProcessRunner::default()))),
            false => std::env::var("XDG_CURRENT_DESKTOP")
                .ok()
                .and_then(|value| Self::from_xdg_current_desktop(&value)),
        }
    }

    /// The backend for an `XDG_CURRENT_DESKTOP` value: a colon-separated list such as `GNOME`,
    /// `ubuntu:GNOME` or `KDE`, where the first desktop with a backend wins.
    pub fn from_xdg_current_desktop(value: &str) -> Option<Self> {
        value
            .split(':')
            .find_map(|name| match name.to_ascii_uppercase().as_str() {
                "GNOME" => Some(Self::Gnome(GnomeProxy::new(ProcessRunner::default()))),
                "KDE" => Some(Self::Kde(KdeProxy::new(ProcessRunner::default()))),
                _unsupported => None,
            })
    }
}

impl SystemProxy for DesktopProxy {
    type Snapshot = DesktopSnapshot;

    async fn snapshot(&self) -> Result<DesktopSnapshot, SysProxyError> {
        match self {
            Self::Gnome(backend) => backend.snapshot().await.map(DesktopSnapshot::Gnome),
            Self::Kde(backend) => backend.snapshot().await.map(DesktopSnapshot::Kde),
            Self::Macos(backend) => backend.snapshot().await.map(DesktopSnapshot::Macos),
        }
    }

    async fn widen(&self, saved: &DesktopSnapshot) -> Result<DesktopSnapshot, SysProxyError> {
        match (self, saved) {
            (Self::Gnome(backend), DesktopSnapshot::Gnome(saved)) => {
                backend.widen(saved).await.map(DesktopSnapshot::Gnome)
            }
            (Self::Kde(backend), DesktopSnapshot::Kde(saved)) => {
                backend.widen(saved).await.map(DesktopSnapshot::Kde)
            }
            (Self::Macos(backend), DesktopSnapshot::Macos(saved)) => {
                backend.widen(saved).await.map(DesktopSnapshot::Macos)
            }
            (Self::Gnome(_), DesktopSnapshot::Kde(_) | DesktopSnapshot::Macos(_))
            | (Self::Kde(_), DesktopSnapshot::Gnome(_) | DesktopSnapshot::Macos(_))
            | (Self::Macos(_), DesktopSnapshot::Gnome(_) | DesktopSnapshot::Kde(_)) => {
                Err(SysProxyError::SnapshotMismatch)
            }
        }
    }

    async fn apply(
        &self,
        proxy: &ManualProxy,
        saved: SnapshotSaved<'_, DesktopSnapshot>,
    ) -> Result<(), SysProxyError> {
        match (self, saved.snapshot()) {
            (Self::Gnome(backend), DesktopSnapshot::Gnome(snapshot)) => {
                backend.apply(proxy, saved.narrow(snapshot)).await
            }
            (Self::Kde(backend), DesktopSnapshot::Kde(snapshot)) => {
                backend.apply(proxy, saved.narrow(snapshot)).await
            }
            (Self::Macos(backend), DesktopSnapshot::Macos(snapshot)) => {
                backend.apply(proxy, saved.narrow(snapshot)).await
            }
            (Self::Gnome(_), DesktopSnapshot::Kde(_) | DesktopSnapshot::Macos(_))
            | (Self::Kde(_), DesktopSnapshot::Gnome(_) | DesktopSnapshot::Macos(_))
            | (Self::Macos(_), DesktopSnapshot::Gnome(_) | DesktopSnapshot::Kde(_)) => {
                Err(SysProxyError::SnapshotMismatch)
            }
        }
    }

    async fn restore(&self, snapshot: &DesktopSnapshot) -> Result<(), SysProxyError> {
        match (self, snapshot) {
            (Self::Gnome(backend), DesktopSnapshot::Gnome(snapshot)) => {
                backend.restore(snapshot).await
            }
            (Self::Kde(backend), DesktopSnapshot::Kde(snapshot)) => backend.restore(snapshot).await,
            (Self::Macos(backend), DesktopSnapshot::Macos(snapshot)) => {
                backend.restore(snapshot).await
            }
            (Self::Gnome(_), DesktopSnapshot::Kde(_) | DesktopSnapshot::Macos(_))
            | (Self::Kde(_), DesktopSnapshot::Gnome(_) | DesktopSnapshot::Macos(_))
            | (Self::Macos(_), DesktopSnapshot::Gnome(_) | DesktopSnapshot::Kde(_)) => {
                Err(SysProxyError::SnapshotMismatch)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gnome() -> DesktopProxy {
        DesktopProxy::Gnome(GnomeProxy::new(ProcessRunner::default()))
    }

    fn kde() -> DesktopProxy {
        DesktopProxy::Kde(KdeProxy::new(ProcessRunner::default()))
    }

    #[test]
    fn xdg_current_desktop_picks_the_first_supported_desktop() {
        let detected = [
            "GNOME",
            "ubuntu:GNOME",
            "GNOME-Classic:GNOME",
            "KDE",
            "gnome",
            "X-Cinnamon",
            "",
        ]
        .map(DesktopProxy::from_xdg_current_desktop);
        assert_eq!(
            detected,
            [
                Some(gnome()),
                Some(gnome()),
                Some(gnome()),
                Some(kde()),
                Some(gnome()),
                None,
                None
            ]
        );
    }

    #[tokio::test]
    async fn a_restore_file_from_another_desktop_is_refused() {
        let snapshot = DesktopSnapshot::Kde(KdeSnapshot { entries: vec![] });
        let error = gnome().restore(&snapshot).await.unwrap_err();
        assert!(matches!(error, SysProxyError::SnapshotMismatch));
    }

    #[test]
    fn snapshots_are_tagged_with_their_backend_in_json() {
        let json =
            serde_json::to_string(&DesktopSnapshot::Kde(KdeSnapshot { entries: vec![] })).unwrap();
        assert_eq!(json, r#"{"backend":"kde","entries":[]}"#);
    }
}
