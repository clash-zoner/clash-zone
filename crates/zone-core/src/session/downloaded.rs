//! Running the core the app downloaded, just installed at `<home>/bin/mihomo` (`core_download`),
//! in place of the one running.

use super::{Session, SessionError};
use crate::{
    core_download::Installed,
    settings::{CoreSettings, CoreSource, Settings},
    supervisor::Supervisor,
};

/// What came of a downloaded core that took over: it runs, and the settings name it.
#[derive(Debug)]
pub enum TookOver {
    Cleanly,
    /// The system proxy did not follow the new core, which a failure there does not undo.
    ButNotTheSystemProxy(SessionError),
}

impl Session {
    /// Run the downloaded core, which `installed` just put at `<home>/bin/mihomo`, in place of
    /// the one running, and name it in the settings from now on. A new core that does not take
    /// over puts the file it replaced back ([`Installed::roll_back`]), and the core that ran
    /// before runs again.
    ///
    /// Settings that named another core are saved naming this one, which relaunches the core as
    /// any change of source does ([`Session::use_downloaded_core`]). Settings that named it already
    /// stay, since only its file changed: the core stops and starts again on the config it ran,
    /// and again on the file put back if it does not come up.
    pub async fn run_downloaded_core(
        &mut self,
        installed: &Installed,
    ) -> Result<TookOver, SessionError> {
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
                        Ok(TookOver::Cleanly)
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
    /// ([`Session::save_settings`]): a core that does not come up brings the previous settings
    /// and their core back. Once the new core runs, a system proxy that cannot follow it is no
    /// reason to go back.
    pub async fn use_downloaded_core(&mut self) -> Result<TookOver, SessionError> {
        let source = CoreSource::Managed {
            binary: Some(self.paths.downloaded_core()),
        };
        let next = Settings {
            core: CoreSettings {
                source: source.clone(),
                ..self.settings.core.clone()
            },
            ..self.settings.clone()
        };
        match self.save_settings(next).await {
            Ok(()) => Ok(TookOver::Cleanly),
            // Only pointing the system proxy at the new core follows its relaunch; a change
            // that failed before put the previous settings back.
            Err(error) if self.settings.core.source == source => {
                Ok(TookOver::ButNotTheSystemProxy(error))
            }
            Err(error) => Err(error),
        }
    }
}
