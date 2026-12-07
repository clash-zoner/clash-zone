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
        // Another member of a shared directory delivering meanwhile would reload the core on the
        // mode in its file after the switch, while this one writes the new mode into the file: the
        // switch and the file it is kept in go together, from before the core is switched.
        let _members = match &self.settings.core.source {
            CoreSource::Attach {
                delivery: ConfigDelivery::SharedDir { path },
                ..
            } => Some(shared_dir::lock(path).await?),
            CoreSource::Managed { .. } | CoreSource::Attach { .. } => None,
        };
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mihomo_client::Mode;

    use super::super::{DesktopIntegration, Session, shared_dir};
    use crate::{
        AppPaths,
        fake_http::{FakeResponse, FakeServer},
        settings::{AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings},
    };

    /// A mode change while another member of the shared directory delivers: the core is switched
    /// only once that delivery is done, so its reload cannot undo the switch while `config.yaml`
    /// keeps the new mode.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_mode_change_waits_for_another_members_delivery() {
        let server = FakeServer::start(|request| {
            match (request.method.as_str(), request.target.split('?').next()) {
                ("GET", Some("/version")) => FakeResponse::new(200, r#"{"version":"fake"}"#),
                ("GET", Some("/configs")) => FakeResponse::new(
                    200,
                    r#"{"mixed-port":7890,"mode":"rule","log-level":"info"}"#,
                ),
                ("PATCH", Some("/configs")) => FakeResponse::new(204, ""),
                ("PUT", Some("/configs")) => FakeResponse::new(204, ""),
                (_, _) => FakeResponse::new(404, ""),
            }
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::write(shared.join("config.yaml"), "mode: rule\n").unwrap();
        let paths = AppPaths::at(dir.path().join("home"));
        Settings {
            core: CoreSettings {
                source: CoreSource::Attach {
                    endpoint: AttachEndpoint::Http {
                        url: server.url(""),
                        secret: None,
                    },
                    delivery: ConfigDelivery::SharedDir {
                        path: shared.clone(),
                    },
                },
                ..CoreSettings::default()
            },
            ..Settings::default()
        }
        .save(&paths.settings_file())
        .unwrap();
        let mut session = Session::start(paths, DesktopIntegration::Disabled)
            .await
            .unwrap();
        // This member handed the service a config before: a mode change rewrites the file.
        let profile = session
            .profiles()
            .add_local(
                "P",
                "proxies:\n  - { name: node, type: direct }\nrules:\n  - MATCH,node\n",
            )
            .unwrap()
            .id;
        session.activate_profile(&profile).await.unwrap();
        let patched = || {
            server
                .requests()
                .iter()
                .any(|request| request.method == "PATCH")
        };
        let delivering = shared_dir::lock(&shared).await.unwrap();
        let changing = session.set_mode(Mode::Global);
        tokio::pin!(changing);
        let waited = tokio::time::timeout(Duration::from_millis(300), &mut changing).await;
        let (finished_meanwhile, patched_meanwhile) = (waited.is_ok(), patched());
        drop(delivering);
        let changed = match waited {
            Ok(changed) => changed,
            Err(_) => changing.await,
        }
        .map_err(|error| error.to_string());
        let file = std::fs::read_to_string(shared.join("config.yaml")).unwrap();
        assert_eq!(
            (
                finished_meanwhile,
                patched_meanwhile,
                changed,
                patched(),
                file.contains("mode: global")
            ),
            (false, false, Ok(()), true, true)
        );
    }
}
