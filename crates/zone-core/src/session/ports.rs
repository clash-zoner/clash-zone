//! The core's listeners the app's own traffic goes through: the unlock and exit-IP checks, the
//! fallback of profile fetches, and the system proxy.

use super::{Session, SessionError};
use crate::{profiles::FetchRoute, settings::CoreSource, unlock::Route};

impl Session {
    /// The mixed port the core serves: the settings' one, which every config the app hands a
    /// core opens, or for an attached core that runs its own config, the one that config opens,
    /// which the settings need not match. Fails with [`SessionError::NoMixedPort`] when that
    /// config opens none.
    pub async fn mixed_port(&self) -> Result<u16, SessionError> {
        match (&self.settings.core.source, self.profiles.active()) {
            (CoreSource::Attach { .. }, None) => match self.client().configs().await?.mixed_port {
                0 => Err(SessionError::NoMixedPort),
                port => Ok(port),
            },
            (CoreSource::Managed { .. }, _) | (CoreSource::Attach { .. }, Some(_)) => {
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
