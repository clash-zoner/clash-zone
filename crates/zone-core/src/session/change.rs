//! How the running core takes a change of its settings.

use super::SessionError;
use crate::settings::{CoreSettings, CoreSource};

/// What a change of core settings asks of the running core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// The core settings are the ones it runs.
    Nothing,
    /// The core is replaced ([`Session::relaunch`](super::Session::relaunch)).
    Relaunch,
    /// The core takes the config again, or the keys that changed.
    Reload,
}

impl Change {
    /// What taking `next` in place of `previous` asks of the core.
    ///
    /// mihomo opens its TCP controller and sets its secret only when it starts, and a config
    /// reload leaves both as they are, so a managed core is relaunched for either. An attached
    /// core is not the app's to restart, and what it starts with is its own config's: the
    /// change is refused rather than reported as done. Its `core.controller` reaches it only as
    /// keys of the config the app delivers, which the core ignores on a reload. Where the core is
    /// downloaded from is no running core's business ([`CoreSettings::runs_alike`]).
    pub(super) fn of(previous: &CoreSettings, next: &CoreSettings) -> Result<Self, SessionError> {
        match (
            previous.source == next.source,
            previous.controller == next.controller,
            previous.runs_alike(next),
        ) {
            (false, _, _) => Ok(Self::Relaunch),
            (true, false, _) => match &next.source {
                CoreSource::Managed { .. } => Ok(Self::Relaunch),
                CoreSource::Attach { .. } => Err(SessionError::AttachedController),
            },
            (true, true, false) => Ok(Self::Reload),
            (true, true, true) => Ok(Self::Nothing),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::PathBuf;

    use super::Change;
    use mihomo_client::LogLevel;

    use crate::{
        core_download::{DownloadMirror, DownloadProxy},
        settings::{
            AttachEndpoint, ConfigDelivery, ControllerSettings, CoreDownloadSettings, CoreSettings,
            CoreSource,
        },
    };

    #[test]
    fn the_controller_relaunches_a_managed_core_and_is_refused_by_an_attached_one() {
        let attached = |settings: CoreSettings| CoreSettings {
            source: CoreSource::Attach {
                endpoint: AttachEndpoint::Unix {
                    path: PathBuf::from("/run/core.sock"),
                },
                delivery: ConfigDelivery::Payload,
            },
            ..settings
        };
        let controller = |tcp: Option<SocketAddr>, secret: Option<&str>| CoreSettings {
            controller: ControllerSettings {
                tcp,
                secret: secret.map(str::to_owned),
            },
            ..CoreSettings::default()
        };
        let address = Some(SocketAddr::from(([127, 0, 0, 1], 9090)));
        let verdict = |previous: &CoreSettings, next: &CoreSettings| {
            Change::of(previous, next).map_err(|error| error.to_string())
        };
        let refused = Err(
            "an attached core opens its TCP controller and takes its secret when it \
                           starts, so the app cannot change them; set them in that core's own \
                           config"
                .to_owned(),
        );
        assert_eq!(
            [
                verdict(&controller(None, None), &controller(address, None)),
                verdict(&controller(address, None), &controller(address, Some("s"))),
                verdict(
                    &attached(controller(None, None)),
                    &attached(controller(address, None))
                ),
                verdict(
                    &controller(None, None),
                    &CoreSettings {
                        log_level: LogLevel::Debug,
                        ..controller(None, None)
                    }
                ),
                verdict(&controller(None, None), &controller(None, None)),
                verdict(
                    &controller(None, None),
                    &CoreSettings {
                        download: CoreDownloadSettings {
                            mirror: Some(DownloadMirror::try_new("https://gh-proxy.org/").unwrap()),
                            proxy: Some(DownloadProxy::try_new("http://127.0.0.1:7890").unwrap()),
                        },
                        ..controller(None, None)
                    }
                ),
            ],
            [
                Ok(Change::Relaunch),
                Ok(Change::Relaunch),
                refused,
                Ok(Change::Reload),
                Ok(Change::Nothing),
                Ok(Change::Nothing),
            ]
        );
    }
}
