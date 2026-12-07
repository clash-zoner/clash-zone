//! Running the core the app downloaded, just installed at `<home>/bin/mihomo` (`core_download`),
//! in place of the one running.

use super::{Session, SessionError};
use crate::{
    core_download::Installed,
    settings::{CoreSettings, CoreSource, Settings},
    supervisor::Supervisor,
};

impl Session {
    /// Run the downloaded core, which `installed` just put at `<home>/bin/mihomo`, in place of
    /// the one running, and name it in the settings from now on. A new core that does not come up
    /// puts the file it replaced back ([`Installed::roll_back`]), and the core that ran before
    /// runs again.
    ///
    /// Settings that named another core are saved naming this one, which relaunches the core as
    /// any change of source does ([`Session::save_settings`]): the config is checked with the new
    /// core first, and a new core that does not come up brings the previous settings and their
    /// core back. Settings that named it already stay, since only its file changed: the core stops
    /// and starts again on the config it ran, and again on the file put back if it does not come
    /// up.
    pub async fn run_downloaded_core(&mut self, installed: &Installed) -> Result<(), SessionError> {
        let source = CoreSource::Managed {
            binary: Some(self.paths.downloaded_core()),
        };
        match self.settings.core.source == source {
            false => {
                let switched = self.use_downloaded_core().await;
                if let Err(error) = &switched {
                    tracing::warn!(%error, "the downloaded core did not take over");
                    if let Err(restore) = installed.roll_back(&self.paths) {
                        tracing::warn!(%restore, "could not put the previous download back");
                    }
                }
                switched
            }
            true => {
                self.supervisor.stop().await;
                match Supervisor::launch(&self.paths, &self.settings.core).await {
                    Ok(supervisor) => {
                        self.supervisor = supervisor;
                        Ok(())
                    }
                    Err(error) => {
                        tracing::warn!(%error, "the downloaded core did not start; going back");
                        installed.roll_back(&self.paths)?;
                        self.supervisor = Supervisor::launch(&self.paths, &self.settings.core)
                            .await
                            .inspect_err(|recovery| {
                                tracing::warn!(%recovery, "the previous core did not come back");
                            })?;
                        Err(error.into())
                    }
                }
            }
        }
    }

    /// Name the downloaded core in the settings and run it, as a change of source does
    /// ([`Session::save_settings`]); a core that does not come up brings the previous settings
    /// and their core back.
    pub async fn use_downloaded_core(&mut self) -> Result<(), SessionError> {
        let next = Settings {
            core: CoreSettings {
                source: CoreSource::Managed {
                    binary: Some(self.paths.downloaded_core()),
                },
                ..self.settings.core.clone()
            },
            ..self.settings.clone()
        };
        self.save_settings(next).await
    }
}
