//! Switching the routing mode, in the core and in the copies of its config the app keeps.

use mihomo_client::{ConfigPatch, Mode};

use super::{Session, SessionError, shared_dir};
use crate::{
    atomic::{Readers, write_atomic_for},
    runtime,
    settings::{ConfigDelivery, CoreSource},
};

impl Session {
    /// Switch the routing mode at once and remember it for the next start.
    ///
    /// The copy of the config the core runs that the app keeps, to start the core on or to put
    /// it back on after a reload that failed, gets the mode and nothing else
    /// (`runtime::with_mode`); a profile edited since the core loaded it reaches the core only
    /// through a reload, which checks it first. That copy is `runtime.yaml` for a managed core
    /// ([`runtime::set_mode`]). For an attached core that took a config from the app, it is the
    /// config it took, which a payload reload puts back, and the shared `config.yaml` the service
    /// is put back and starts on again. An attached core that runs a config of its own keeps the
    /// mode until it restarts, and its config file is left as it is.
    pub async fn set_mode(&mut self, mode: Mode) -> Result<(), SessionError> {
        self.client()
            .patch_configs(&ConfigPatch {
                mode: Some(mode),
                ..ConfigPatch::default()
            })
            .await?;
        self.settings.core.mode = mode;
        self.settings.save(&self.paths.settings_file())?;
        match (&self.settings.core.source, self.supervisor.last_config()) {
            (CoreSource::Managed { .. }, _) => Ok(runtime::set_mode(&self.paths, mode)?),
            (CoreSource::Attach { .. }, None) => Ok(()),
            (CoreSource::Attach { delivery, .. }, Some(last)) => {
                self.supervisor
                    .took_config(&runtime::with_mode(&last, mode)?);
                match delivery {
                    ConfigDelivery::Payload => Ok(()),
                    // The file, rather than the copy of it: another member of the directory's
                    // group may have delivered since. Its group reads it too, as every config
                    // delivered there.
                    ConfigDelivery::SharedDir { path } => {
                        // Read and written back with no other member's delivery in between.
                        let _members = shared_dir::lock(path).await?;
                        let file = path.join("config.yaml");
                        let config = runtime::with_mode(&std::fs::read_to_string(&file)?, mode)?;
                        Ok(write_atomic_for(
                            &file,
                            config.as_bytes(),
                            Readers::DirectoryGroup,
                        )?)
                    }
                }
            }
        }
    }
}
