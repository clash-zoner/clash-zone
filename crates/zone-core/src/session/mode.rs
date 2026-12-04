//! Switching the routing mode, in the core and in the copies of its config the app keeps.

use std::io;

use mihomo_client::{ConfigPatch, Mode};

use super::{Session, SessionError};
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
    /// ([`runtime::set_mode`]), the last payload an attached core took, and the shared
    /// `config.yaml` while a profile is active, as the app wrote it there and the service starts
    /// on it again. An attached core that runs its own config keeps the mode until it restarts.
    pub async fn set_mode(&mut self, mode: Mode) -> Result<(), SessionError> {
        self.client()
            .patch_configs(&ConfigPatch {
                mode: Some(mode),
                ..ConfigPatch::default()
            })
            .await?;
        self.settings.core.mode = mode;
        self.settings.save(&self.paths.settings_file())?;
        match (&self.settings.core.source, self.profiles.active()) {
            (CoreSource::Managed { .. }, _) => Ok(runtime::set_mode(&self.paths, mode)?),
            (
                CoreSource::Attach {
                    delivery: ConfigDelivery::Payload,
                    ..
                },
                _,
            ) => match self.supervisor.last_payload() {
                Some(last) => {
                    self.supervisor
                        .took_payload(&runtime::with_mode(&last, mode)?);
                    Ok(())
                }
                // The core runs a config of its own, which the app has no copy of.
                None => Ok(()),
            },
            (
                CoreSource::Attach {
                    delivery: ConfigDelivery::SharedDir { path },
                    ..
                },
                Some(_),
            ) => {
                let file = path.join("config.yaml");
                match std::fs::read_to_string(&file) {
                    // The directory's group reads it too, as every config delivered there.
                    Ok(config) => Ok(write_atomic_for(
                        &file,
                        runtime::with_mode(&config, mode)?.as_bytes(),
                        Readers::DirectoryGroup,
                    )?),
                    // A first delivery that did not work leaves no file.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(error.into()),
                }
            }
            (
                CoreSource::Attach {
                    delivery: ConfigDelivery::SharedDir { .. },
                    ..
                },
                None,
            ) => Ok(()),
        }
    }
}
