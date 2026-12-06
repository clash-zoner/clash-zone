//! Replacing the running core with one from another source, or a managed one with one that opens
//! another TCP controller or sets another secret, as a change that takes effect whole or leaves the
//! previous core running on the previous settings.

use super::{Session, SessionError, compose};
use crate::{
    runtime,
    settings::{CoreSource, Settings},
    supervisor::{self, Supervisor},
};

impl Session {
    /// Start the core described by the current settings in place of the running one (a managed core
    /// again for a changed TCP controller or secret, which mihomo only reads as it starts); if any step
    /// fails, go back to `previous` settings, on disk too, and their core. The session and the
    /// core go back even when the file cannot be written; that error is returned then, ahead of
    /// one from starting the previous core again.
    ///
    /// The config a new managed core is to run is built and checked with `mihomo -t` first, using
    /// the binary it runs, while the old core still runs: a config it would refuse leaves the old
    /// core untouched. An attached core checks the config against its own files as it takes it. Then the old core
    /// stops, since two managed cores would fight over the ports and the socket, and the new one
    /// starts and takes the config. If it does not start or does not take the config, it is
    /// stopped and the previous core runs again on the config it ran: a managed one starts on the
    /// last good config, which every config it runs is promoted to; an attached one, which never
    /// stopped, keeps its supervisor and with it the config it took last.
    pub(super) async fn relaunch(&mut self, previous: Settings) -> Result<(), SessionError> {
        // A managed core always runs the app's config; an attached one only once a profile is
        // active, as `apply_config` has it.
        let wanted = match (&self.settings.core.source, self.profiles.active()) {
            (CoreSource::Managed { .. }, _) | (CoreSource::Attach { .. }, Some(_)) => Some(
                compose::compose(&self.paths, &self.settings, &self.profiles),
            ),
            (CoreSource::Attach { .. }, None) => None,
        };
        // An attached core checks the config against its own files as it takes it: a path in its
        // home would be outside the app's, where a check here would run.
        let binary = match &self.settings.core.source {
            CoreSource::Managed { binary } => supervisor::locate_binary(binary.as_deref()),
            CoreSource::Attach { .. } => None,
        };
        let checked = match (wanted.transpose(), binary) {
            (Ok(Some(yaml)), Some(binary)) => compose::validate(&self.paths, &binary, &yaml)
                .await
                .map(|()| Some(yaml)),
            // Without a binary there is nothing to check with: an attached core checks it itself,
            // and the launch of a managed one reports a missing one.
            (Ok(yaml), None) | (Ok(yaml @ None), Some(_)) => Ok(yaml),
            (Err(error), _) => Err(error),
        };
        let yaml = match checked {
            Ok(yaml) => yaml,
            // The old core never stopped; only the settings go back.
            Err(error) => {
                tracing::warn!(%error, "the new core cannot run the config");
                let kept = previous.save(&self.paths.settings_file());
                self.settings = previous;
                return kept.map_err(SessionError::from).and(Err(error));
            }
        };
        self.supervisor.stop().await;
        let (paths, settings) = (&self.paths, &self.settings);
        let started = async {
            match (&settings.core.source, &yaml) {
                (CoreSource::Managed { .. }, Some(yaml)) => runtime::write(paths, yaml)?,
                (CoreSource::Managed { .. }, None) | (CoreSource::Attach { .. }, _) => {}
            }
            let supervisor = Supervisor::launch(paths, &settings.core).await?;
            let taken = match (&settings.core.source, &yaml) {
                (CoreSource::Managed { .. }, _) => {
                    runtime::promote_last_good(paths).map_err(SessionError::from)
                }
                (CoreSource::Attach { .. }, Some(yaml)) => {
                    compose::deliver(paths, settings, &supervisor, yaml).await
                }
                (CoreSource::Attach { .. }, None) => Ok(()),
            };
            match taken {
                Ok(()) => Ok(supervisor),
                Err(error) => {
                    supervisor.shutdown().await;
                    Err(error)
                }
            }
        }
        .await;
        match started {
            Ok(supervisor) => {
                self.supervisor = supervisor;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "the new core did not take over; going back");
                let kept = previous.save(&self.paths.settings_file());
                self.settings = previous;
                let recovered = match &self.settings.core.source {
                    // A managed core goes back to the config it ran, which is the last good one;
                    // one built again from the profile and its overlay would bring in edits made
                    // since, which nothing checked and which it may not start on.
                    CoreSource::Managed { .. } => match runtime::restore_last_good(&self.paths) {
                        Ok(()) => Supervisor::launch(&self.paths, &self.settings.core)
                            .await
                            .map(|supervisor| self.supervisor = supervisor)
                            .map_err(SessionError::from),
                        Err(restore) => Err(restore.into()),
                    },
                    // An attached core never stopped. Its supervisor stays, with the config the
                    // core took last, which a later reload that fails puts it back on; one
                    // attached afresh would hold none.
                    CoreSource::Attach { .. } => Ok(()),
                }
                .inspect_err(|recovery| {
                    tracing::warn!(%recovery, "the previous core did not come back");
                });
                // Settings that did not go back on disk are what the next start runs, so that
                // is the error to tell, then a core that did not come back.
                kept.map_err(SessionError::from)
                    .and(recovered)
                    .and(Err(error))
            }
        }
    }
}
