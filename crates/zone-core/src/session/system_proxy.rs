//! The desktop's system proxy, kept pointed at the mixed port the core serves.
//!
//! That port ([`Session::mixed_port`]) and the address it is reached at move with the core: with
//! a new mixed port or core source, when LAN access turns on or off, and when an attached core
//! goes from its own config to a profile's or back. After any change of the core's settings, and
//! wherever one of the others happens, a proxy that is on is pointed again, or turned off when
//! the core serves no mixed port or none this machine can reach, and the session records where
//! it points so that a change that moves nothing writes nothing to the desktop.

use super::{Session, SessionError, Switch};
use crate::{
    events::CoreEvent,
    sysproxy::{ManualProxy, disable_system_proxy, enable_system_proxy},
};

impl Session {
    pub fn system_proxy(&self) -> Switch {
        match self.system_proxy {
            Some(_) => Switch::On,
            None => Switch::Off,
        }
    }

    /// Turn the system proxy on or off and remember the choice.
    pub async fn set_system_proxy(&mut self, switch: Switch) -> Result<(), SessionError> {
        self.apply_system_proxy(switch).await?;
        self.settings.system_proxy.enable = switch == Switch::On;
        Ok(self.settings.save(&self.paths.settings_file())?)
    }

    /// Turn the desktop's proxy on or off.
    pub(super) async fn apply_system_proxy(&mut self, switch: Switch) -> Result<(), SessionError> {
        match switch {
            Switch::On => {
                let proxy = self.manual_proxy().await?;
                self.point_desktop_at(proxy).await
            }
            Switch::Off => {
                if let Some(backend) = &self.desktop {
                    disable_system_proxy(&self.paths, backend).await?;
                }
                self.system_proxy = None;
                Ok(())
            }
        }
    }

    /// Point a system proxy that is on at the core's mixed port and the settings' bypass list
    /// again, if either moved since it was set; nothing is written otherwise.
    ///
    /// A core that now serves no mixed port, or none this machine can reach, leaves the desktop
    /// pointing at an address nothing may listen on any more, such as that of a managed core an
    /// attached one replaced: the desktop gets its own settings back, as when the user turns the
    /// proxy off, and the error says so.
    /// The settings keep the proxy on, so the next start points it at the core again, as after
    /// a desktop that refused to follow.
    pub(super) async fn repoint_system_proxy(&mut self) -> Result<(), SessionError> {
        match self.system_proxy.clone() {
            Some(current) => match self.manual_proxy().await {
                Ok(proxy) => match proxy == current {
                    true => Ok(()),
                    false => self.point_desktop_at(proxy).await,
                },
                Err(SessionError::NoMixedPort | SessionError::CoreNotReachable { .. }) => {
                    self.apply_system_proxy(Switch::Off).await?;
                    Err(SessionError::SystemProxyOff)
                }
                Err(error) => Err(error),
            },
            None => Ok(()),
        }
    }

    /// [`Session::repoint_system_proxy`] after a change that already took effect, which a
    /// failure here must not undo: the user gets a notice instead.
    pub(super) async fn follow_core_port(&mut self) {
        if let Err(error) = self.repoint_system_proxy().await {
            let _ = self.events.send(CoreEvent::Notice {
                message: format!(
                    "The system proxy could not follow the core's mixed port: {error}"
                ),
            });
        }
    }

    /// Where the desktop's proxy should point: the mixed port the core serves, bypassing the
    /// settings' list.
    async fn manual_proxy(&self) -> Result<ManualProxy, SessionError> {
        Ok(ManualProxy {
            address: self.mixed_address().await?,
            bypass: self.settings.system_proxy.bypass.clone(),
        })
    }

    /// Point the desktop at `proxy`, and record what the desktop has afterwards.
    ///
    /// When the desktop refuses part way, [`enable_system_proxy`] puts the user's own settings
    /// back and deletes the restore file, even over a proxy that was on before: the desktop then
    /// has none of this app's, and the session says so. A restore file still there means the
    /// desktop was not put back, or never changed, so it may still carry the proxy that was on.
    async fn point_desktop_at(&mut self, proxy: ManualProxy) -> Result<(), SessionError> {
        let backend = self
            .desktop
            .as_ref()
            .ok_or(SessionError::NoDesktopProxy(proxy.address.clone()))?;
        match enable_system_proxy(&self.paths, backend, &proxy).await {
            Ok(()) => {
                self.system_proxy = Some(proxy);
                Ok(())
            }
            Err(error) => {
                match self.paths.sysproxy_restore_file().exists() {
                    true => {}
                    false => self.system_proxy = None,
                }
                Err(error.into())
            }
        }
    }
}
