//! The TUN switch, which changes what the core runs rather than only what the settings say.

use mihomo_client::Configs;

use super::{Session, SessionError, Switch, own_config};
use crate::settings::{CoreSettings, CoreSource, Settings, TunSettings};

impl Session {
    /// Turn TUN on or off in the core, and remember it for the next start.
    ///
    /// The switch shows what the core reports, which need not be what the settings say: an
    /// attached core that runs its own config ([`Session::apply_config`]) runs TUN as its config
    /// file has it, and a core may not have opened the device its config asks for. So the core
    /// gets the requested state even when the settings already hold it.
    ///
    /// The core that runs its own config gets `tun.enable` patched in, measured against what it
    /// reports, so that nothing else of the app's settings reaches it. Any other core runs the
    /// app's config: a change of the settings builds it again ([`Session::save_settings`]); where
    /// they hold the requested state already and the core does not run it, it gets the config
    /// again and has to show that state afterwards, or this fails as a reload whose device did
    /// not open does.
    pub async fn set_tun(&mut self, switch: Switch) -> Result<(), SessionError> {
        let enable = match switch {
            Switch::On => true,
            Switch::Off => false,
        };
        let next = Settings {
            core: CoreSettings {
                tun: TunSettings {
                    enable,
                    ..self.settings.core.tun.clone()
                },
                ..self.settings.core.clone()
            },
            ..self.settings.clone()
        };
        let runs = |configs: Configs| configs.tun.enable == enable;
        match (
            &self.settings.core.source,
            self.profiles.active(),
            self.supervisor.last_config(),
        ) {
            (CoreSource::Attach { .. }, None, None) => {
                let running = CoreSettings {
                    tun: TunSettings {
                        enable: self.client().configs().await?.tun.enable,
                        ..next.core.tun.clone()
                    },
                    ..next.core.clone()
                };
                own_config::apply(self.client(), &running, &next.core).await?;
                next.save(&self.paths.settings_file())?;
                self.settings = next;
                Ok(())
            }
            (CoreSource::Managed { .. }, _, _)
            | (CoreSource::Attach { .. }, Some(_), _)
            | (CoreSource::Attach { .. }, None, Some(_)) => match next.core == self.settings.core {
                false => self.save_settings(next).await,
                true => match runs(self.client().configs().await?) {
                    true => Ok(()),
                    false => {
                        self.reload_config().await?;
                        match runs(self.client().configs().await?) {
                            true => Ok(()),
                            false => Err(SessionError::NotListening("the TUN device".into())),
                        }
                    }
                },
            },
        }
    }
}
