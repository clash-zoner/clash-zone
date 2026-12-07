//! The core's listeners the app's own traffic goes through: the unlock and exit-IP checks, the
//! fallback of profile fetches, and the system proxy.
//!
//! Every one of them connects to a [`ProxyAddress`] from here, not to a bare port: an attached
//! core may run on another machine, whose listeners are not on this one's loopback.

use super::{
    Session, SessionError,
    reach::{self, Accepts},
};
use crate::{ProxyAddress, profiles::FetchRoute, unlock::Route};

impl Session {
    /// The mixed port the core serves and who it accepts connections from, as its `/configs`
    /// reports them, for a managed and an attached core alike. An active profile is no proof
    /// that its config runs: its delivery may have failed, and an attached core that restarts
    /// goes back to its own config, whose port the settings need not match. Fails with
    /// [`SessionError::NoMixedPort`] when the core reports none open. Only a core that does not
    /// answer falls back to the settings' port and LAN access, which every config the app hands
    /// a core opens.
    async fn mixed_listener(&self) -> Result<(u16, Accepts), SessionError> {
        match self.client().configs().await {
            Ok(configs) => match configs.mixed_port {
                0 => Err(SessionError::NoMixedPort),
                port => Ok((
                    port,
                    Accepts::from_core(configs.allow_lan, &configs.bind_address),
                )),
            },
            Err(error) => {
                tracing::debug!(%error, "the core does not answer; taking the settings' mixed port");
                // The configs the app hands a core leave `bind-address` at its default, every
                // interface, unless the profile or its overlay sets one; a core that does not
                // answer cannot say.
                let core = &self.settings.core;
                Ok((core.mixed_port, Accepts::from_core(core.allow_lan, "*")))
            }
        }
    }

    /// The mixed port the core serves ([`Session::mixed_listener`]'s port).
    pub async fn mixed_port(&self) -> Result<u16, SessionError> {
        Ok(self.mixed_listener().await?.0)
    }

    /// Where this machine reaches the core's mixed listener: `127.0.0.1` for a managed core and
    /// one attached over a unix socket, or the one address they bind when LAN access is on and
    /// a profile or overlay set one; for one attached over HTTP the host it is attached at
    /// (or the address it binds), provided it accepts LAN connections or is on this machine.
    /// Fails with [`SessionError::CoreNotReachable`] for a core on another machine that does
    /// not, so that nothing is pointed at an unrelated local port.
    pub async fn mixed_address(&self) -> Result<ProxyAddress, SessionError> {
        let (port, accepts) = self.mixed_listener().await?;
        let host = reach::host(&self.settings.core.source, &accepts)?;
        Ok(ProxyAddress::new(&host, port))
    }

    /// The address of the listener unlock checks on `route` go through: the mixed listener the
    /// core serves ([`Session::mixed_address`]), or the unlock listener from the settings, which
    /// only a config the app hands the core opens and which is always on the core's loopback, so
    /// a core on another machine has none this one can reach.
    pub async fn probe_address(&self, route: Route) -> Result<ProxyAddress, SessionError> {
        match route {
            Route::CoreRouting => self.mixed_address().await,
            Route::ChosenNode => reach::host(&self.settings.core.source, &Accepts::ThisMachine)
                .map(|host| ProxyAddress::new(&host, self.settings.core.unlock_port)),
        }
    }

    /// Fetch subscriptions, and a core download the user set no proxy for, directly, then through
    /// the mixed listener the core serves; only directly when the core has none this machine can
    /// reach, or does not answer.
    pub async fn fetch_route(&self) -> FetchRoute {
        match self.mixed_address().await {
            Ok(address) => FetchRoute::ThenViaMixedPort(address),
            Err(error) => {
                tracing::debug!(%error, "no mixed listener to fall back through");
                FetchRoute::Direct
            }
        }
    }
}
