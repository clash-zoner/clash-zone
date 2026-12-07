//! Which host of the core this machine reaches its listeners at.
//!
//! A managed core and one attached over a unix socket run on this machine: their listeners are on
//! `127.0.0.1`, or with LAN access on at the address they bind. One attached over HTTP may run on
//! another: its listeners are reachable from here only if the core accepts LAN connections, and
//! then at the address it binds, or at the host the app attached to when it binds every interface.
//! A loopback address it binds is reachable only when the app attached to it on this machine.

use std::net::{IpAddr, Ipv4Addr};

use url::Host;

use super::SessionError;
use crate::settings::{AttachEndpoint, CoreSource};

/// Who the core's listeners accept connections from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Accepts {
    /// Connections from this machine only: `allow-lan` is off, or the listener is the app's own
    /// unlock listener, which is always on `127.0.0.1`. A core attached at `localhost` or a
    /// loopback address is on this machine, so `127.0.0.1` reaches it; at any other host it is
    /// taken to be on another.
    ThisMachine,
    /// `allow-lan` is on and the listeners are on `bind_address`: an address, or `*` or empty
    /// for every interface.
    Lan { bind_address: String },
}

impl Accepts {
    pub(super) fn from_core(allow_lan: bool, bind_address: &str) -> Self {
        match allow_lan {
            true => Self::Lan {
                bind_address: bind_address.to_owned(),
            },
            false => Self::ThisMachine,
        }
    }
}

/// The host to connect to for a listener of the core from `source` that accepts connections
/// from `accepts`, or [`SessionError::CoreNotReachable`] when this machine cannot connect to it.
pub(super) fn host(source: &CoreSource, accepts: &Accepts) -> Result<String, SessionError> {
    let loopback = Ipv4Addr::LOCALHOST.to_string();
    // The one address the listeners are bound to, when they accept the LAN on one: anything else
    // (`*`, empty, an unspecified address, a name mihomo cannot bind) opens every interface.
    let bound = match accepts {
        Accepts::ThisMachine => None,
        Accepts::Lan { bind_address } => bind_address
            .parse::<IpAddr>()
            .ok()
            .filter(|address| !address.is_unspecified()),
    };
    match source {
        CoreSource::Managed { .. }
        | CoreSource::Attach {
            endpoint: AttachEndpoint::Unix { .. },
            ..
        } => Ok(bound.map_or(loopback, |address| address.to_string())),
        CoreSource::Attach {
            endpoint: AttachEndpoint::Http { url, .. },
            ..
        } => {
            // The host the app attached to, and whether it is this machine.
            let parsed = url::Url::parse(url).ok();
            let attached = parsed
                .as_ref()
                .and_then(url::Url::host)
                .map(|host| match host {
                    Host::Domain(name) => (name.to_owned(), name.eq_ignore_ascii_case("localhost")),
                    Host::Ipv4(address) => (address.to_string(), address.is_loopback()),
                    Host::Ipv6(address) => (address.to_string(), address.is_loopback()),
                });
            // A loopback address the listeners are bound to is the core's own machine: this one
            // only when the app attached to the core here.
            let bound = bound.map(|address| (address.to_string(), address.is_loopback()));
            match (accepts, attached, bound) {
                (Accepts::ThisMachine, Some((_, true)), _) => Ok(loopback),
                (Accepts::Lan { .. }, Some((host, false)), Some((_, true)))
                | (Accepts::ThisMachine, Some((host, false)), _) => {
                    Err(SessionError::CoreNotReachable { host })
                }
                (Accepts::Lan { .. }, Some((_, true)), Some((address, _)))
                | (Accepts::Lan { .. }, Some((_, false)), Some((address, false))) => Ok(address),
                (Accepts::Lan { .. }, Some((host, _)), None) => Ok(host),
                (Accepts::ThisMachine | Accepts::Lan { .. }, None, _) => {
                    Err(SessionError::CoreNotReachable { host: url.clone() })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Accepts, host};
    use crate::settings::{AttachEndpoint, ConfigDelivery, CoreSource};

    fn http(url: &str) -> CoreSource {
        CoreSource::Attach {
            endpoint: AttachEndpoint::Http {
                url: url.into(),
                secret: None,
            },
            delivery: ConfigDelivery::Payload,
        }
    }

    fn lan(bind_address: &str) -> Accepts {
        Accepts::Lan {
            bind_address: bind_address.into(),
        }
    }

    #[test]
    fn the_host_is_the_one_this_machine_reaches_the_listener_at() {
        let socket = CoreSource::Attach {
            endpoint: AttachEndpoint::Unix {
                path: PathBuf::from("/run/mihomo.sock"),
            },
            delivery: ConfigDelivery::Payload,
        };
        let shown = |source: &CoreSource, accepts: &Accepts| {
            host(source, accepts).map_err(|error| error.to_string())
        };
        let refused = |host: &str| {
            Err(format!(
                "the attached core at {host} does not accept connections from this machine"
            ))
        };
        assert_eq!(
            [
                shown(&CoreSource::default(), &Accepts::ThisMachine),
                shown(&socket, &Accepts::ThisMachine),
                shown(&http("http://127.0.0.1:9090"), &Accepts::ThisMachine),
                shown(&http("http://localhost:9090"), &Accepts::ThisMachine),
                shown(&http("http://[::1]:9090"), &Accepts::ThisMachine),
                shown(&http("http://192.168.1.20:9090"), &Accepts::ThisMachine),
                shown(&http("http://127.0.0.2:9090"), &Accepts::ThisMachine),
                shown(&http("http://[fd00::1]:9090"), &Accepts::ThisMachine),
                shown(&http("http://nas.lan:9090"), &Accepts::ThisMachine),
                shown(&http("http://nas.lan:9090"), &lan("*")),
                shown(&http("http://192.168.1.20:9090"), &lan("")),
                shown(&http("http://192.168.1.20:9090"), &lan("0.0.0.0")),
                shown(&http("http://nas.lan:9090"), &lan("10.0.0.7")),
                shown(&http("http://[fd00::1]:9090"), &lan("::")),
                shown(&CoreSource::default(), &lan("127.0.0.2")),
                shown(&socket, &lan("127.0.0.2")),
                shown(&CoreSource::default(), &lan("*")),
                shown(&CoreSource::default(), &lan("")),
                shown(&socket, &lan("0.0.0.0")),
                shown(&http("http://192.168.1.20:9090"), &lan("127.0.0.1")),
                shown(&http("http://nas.lan:9090"), &lan("::1")),
                shown(&http("http://127.0.0.1:9090"), &lan("127.0.0.2")),
            ],
            [
                Ok("127.0.0.1".to_owned()),
                Ok("127.0.0.1".to_owned()),
                Ok("127.0.0.1".to_owned()),
                Ok("127.0.0.1".to_owned()),
                Ok("127.0.0.1".to_owned()),
                refused("192.168.1.20"),
                Ok("127.0.0.1".to_owned()),
                refused("fd00::1"),
                refused("nas.lan"),
                Ok("nas.lan".to_owned()),
                Ok("192.168.1.20".to_owned()),
                Ok("192.168.1.20".to_owned()),
                Ok("10.0.0.7".to_owned()),
                Ok("fd00::1".to_owned()),
                Ok("127.0.0.2".to_owned()),
                Ok("127.0.0.2".to_owned()),
                Ok("127.0.0.1".to_owned()),
                Ok("127.0.0.1".to_owned()),
                Ok("127.0.0.1".to_owned()),
                refused("192.168.1.20"),
                refused("nas.lan"),
                Ok("127.0.0.2".to_owned()),
            ]
        );
    }
}
