//! Attaching to the clash-zone NixOS service by itself, so that a user who enabled
//! `programs.clash-zone.serviceMode` has nothing to set up in the app.

use std::{io, path::Path};

use mihomo_client::{Client, Endpoint};
use nix::unistd::{AccessFlags, access};

use super::SessionError;
use crate::settings::{
    AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings, SettingsError,
};

/// Where a service core listens, and the directory it reloads its config from.
pub(super) struct Service<'a> {
    pub socket: &'a str,
    pub config_dir: &'a str,
}

/// The core that `serviceMode` runs; see `nix/modules/clash-zone.nix`.
pub(super) const NIXOS_SERVICE: Service<'static> = Service {
    socket: "/run/clash-zone/mihomo.sock",
    config_dir: "/var/lib/clash-zone/config",
};

/// `settings` attached to `service` when the user has not chosen a core source and the service
/// is usable by this user; `settings` unchanged otherwise.
///
/// - Not chosen: `file` does not exist yet, or has no `[core.source]`. A source the user chose,
///   managed or attached, is never replaced.
/// - Usable: this user may write the config directory and the controller answers. The module
///   grants both to the `clash-zone` group only, so for anyone else the app runs its own core.
///
/// The detected source is not saved: the service is looked for at each start until the user
/// saves settings, which then keep it like any other value.
#[tracing::instrument(level = "debug", skip_all, fields(socket = service.socket))]
pub(super) async fn service_source(
    settings: Settings,
    file: &Path,
    service: &Service<'_>,
) -> Result<Settings, SessionError> {
    let unset = match std::fs::read_to_string(file) {
        Ok(text) => toml::from_str::<toml::Table>(&text)
            .map_err(SettingsError::from)?
            .get("core")
            .and_then(|core| core.get("source"))
            .is_none(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(SettingsError::from(error).into()),
    };
    let writable = access(service.config_dir, AccessFlags::W_OK | AccessFlags::X_OK).is_ok();
    let usable = match (unset, writable) {
        (true, true) => match Client::new(Endpoint::Unix(service.socket.into())) {
            Ok(client) => client.version().await.is_ok(),
            Err(_) => false,
        },
        (true, false) | (false, _) => false,
    };
    Ok(match usable {
        true => {
            tracing::info!(
                socket = service.socket,
                "attaching to the clash-zone service"
            );
            Settings {
                core: CoreSettings {
                    source: CoreSource::Attach {
                        endpoint: AttachEndpoint::Unix {
                            path: service.socket.into(),
                        },
                        delivery: ConfigDelivery::SharedDir {
                            path: service.config_dir.into(),
                        },
                    },
                    ..settings.core
                },
                ..settings
            }
        }
        false => settings,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::UnixListener,
    };

    use super::{Service, service_source};
    use crate::settings::{AttachEndpoint, ConfigDelivery, CoreSettings, CoreSource, Settings};

    /// A controller that answers every request with a version, as mihomo does on `/version`.
    fn answering(socket: &Path) -> tokio::task::JoinHandle<()> {
        let listener = UnixListener::bind(socket).unwrap();
        tokio::spawn(async move {
            let body = r#"{"meta":true,"version":"test"}"#;
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let _ = stream.read(&mut request).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        })
    }

    async fn detected(file: &Path, service: &Service<'_>) -> Settings {
        let settings = Settings::load(file).unwrap();
        service_source(settings, file, service).await.unwrap()
    }

    #[tokio::test]
    async fn attaches_only_when_no_source_is_chosen_and_the_service_is_usable() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        std::fs::create_dir(&config_dir).unwrap();
        let socket = dir.path().join("mihomo.sock");
        let controller = answering(&socket);
        let paths = [socket, config_dir].map(|path| path.to_str().unwrap().to_owned());
        let service = Service {
            socket: &paths[0],
            config_dir: &paths[1],
        };
        let file = |name: &str, text: Option<&str>| {
            let path = dir.path().join(name);
            if let Some(text) = text {
                std::fs::write(&path, text).unwrap();
            }
            path
        };
        let fresh = file("fresh.toml", None);
        let no_source = file("no-source.toml", Some("[core]\nmixed-port = 7899\n"));
        let managed = file("managed.toml", Some("[core.source]\nkind = \"managed\"\n"));
        let found = [
            detected(&fresh, &service).await,
            detected(&no_source, &service).await,
            detected(&managed, &service).await,
            detected(
                &fresh,
                &Service {
                    socket: &format!("{}/absent.sock", dir.path().display()),
                    ..service
                },
            )
            .await,
            detected(
                &fresh,
                &Service {
                    config_dir: &format!("{}/absent", dir.path().display()),
                    ..service
                },
            )
            .await,
        ];
        controller.abort();
        let attached = CoreSource::Attach {
            endpoint: AttachEndpoint::Unix {
                path: paths[0].clone().into(),
            },
            delivery: ConfigDelivery::SharedDir {
                path: paths[1].clone().into(),
            },
        };
        let with = |source: CoreSource, mixed_port: u16| Settings {
            core: CoreSettings {
                source,
                mixed_port,
                ..CoreSettings::default()
            },
            ..Settings::default()
        };
        assert_eq!(
            found,
            [
                with(attached.clone(), 7890),
                with(attached, 7899),
                Settings::default(),
                Settings::default(),
                Settings::default(),
            ]
        );
    }
}
