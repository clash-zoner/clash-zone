//! An attached core back from a restart, whether the app asked for it (Restart Core) or not (a
//! crash, systemd): the process the app handed a config to is gone.

use super::{Session, SessionError};
use crate::settings::{ConfigDelivery, CoreSource};

impl Session {
    /// Whether the attached core came back from a restart the app did not ask for since this
    /// was last asked; [`Session::follow_core_restart`] is due then.
    pub fn take_core_restart(&self) -> bool {
        self.supervisor.take_restart()
    }

    /// Bring a core that restarted without the app's asking in line again, as after Restart Core:
    /// hand it the active profile it lost, and point a system proxy that is on at its mixed port.
    pub async fn follow_core_restart(&mut self) -> Result<(), SessionError> {
        self.back_from_restart().await
    }

    /// An attached core comes back on the config it was started with: a shared-directory service
    /// on the `config.yaml` the app wrote, a core that took payloads on its own, and with its own
    /// mixed port. That one is handed the active profile again, built as at a start. A system
    /// proxy that is on follows the mixed port the core reports then, whether the profile reached
    /// it or not. A managed core starts again on `runtime.yaml`, the config it ran.
    pub(super) async fn back_from_restart(&mut self) -> Result<(), SessionError> {
        match &self.settings.core.source {
            CoreSource::Managed { .. } => Ok(()),
            CoreSource::Attach {
                delivery: ConfigDelivery::SharedDir { .. },
                ..
            } => {
                self.follow_core_port().await;
                Ok(())
            }
            CoreSource::Attach {
                delivery: ConfigDelivery::Payload,
                ..
            } => {
                // A payload is lost with the process: a mode change or a rollback must not take
                // the one before the restart for what the core runs.
                self.supervisor.forget_config();
                let delivered = self.apply_config().await;
                self.follow_core_port().await;
                delivered
            }
        }
    }
}
