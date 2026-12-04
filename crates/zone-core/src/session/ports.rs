//! The core's listeners the app's own traffic goes through: the unlock and exit-IP checks, the
//! fallback of profile fetches, and the system proxy.

use super::{Session, SessionError};
use crate::{profiles::FetchRoute, unlock::Route};

impl Session {
    /// The mixed port the core serves, as its `/configs` reports it, for a managed and an
    /// attached core alike. An active profile is no proof that its config runs: its delivery may
    /// have failed, and an attached core that restarts goes back to its own config, whose port
    /// the settings need not match. Fails with [`SessionError::NoMixedPort`] when the core
    /// reports none open. Only a core that does not answer falls back to the settings' port,
    /// which every config the app hands a core opens.
    pub async fn mixed_port(&self) -> Result<u16, SessionError> {
        match self.client().configs().await {
            Ok(configs) => match configs.mixed_port {
                0 => Err(SessionError::NoMixedPort),
                port => Ok(port),
            },
            Err(error) => {
                tracing::debug!(%error, "the core does not answer; taking the settings' mixed port");
                Ok(self.settings.core.mixed_port)
            }
        }
    }

    /// The port of the listener unlock checks on `route` go through: the mixed port the core
    /// serves ([`Session::mixed_port`]), or the unlock listener from the settings, which only a
    /// config the app hands the core opens.
    pub async fn probe_port(&self, route: Route) -> Result<u16, SessionError> {
        match route {
            Route::CoreRouting => self.mixed_port().await,
            Route::ChosenNode => Ok(self.settings.core.unlock_port),
        }
    }

    /// Fetch subscriptions directly, then through the mixed port the core serves; only directly
    /// when the core has no mixed port or does not answer.
    pub(super) async fn fetch_route(&self) -> FetchRoute {
        match self.mixed_port().await {
            Ok(port) => FetchRoute::ThenViaMixedPort(port),
            Err(error) => {
                tracing::debug!(%error, "no mixed port to fall back through");
                FetchRoute::Direct
            }
        }
    }
}
