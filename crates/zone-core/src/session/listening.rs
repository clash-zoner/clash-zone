//! The listeners a config reload opens.
//!
//! mihomo only logs a listener it could not open, answers the reload as a success and runs on
//! without it. A mixed port moved onto a port another program holds leaves the core with no mixed
//! port at all, and with it the system proxy and the app's checks. So the ports a new config opens
//! that the running core does not hold already are bound once before the reload, as before a
//! start (`supervisor::preflight`), and afterwards the core's `/configs` has to show every inbound
//! port the reload opened or moved, before the config counts as one that works.

use mihomo_client::{Client, Configs};

use super::SessionError;
use crate::runtime::{self, Listener, ListenerKey};

/// Reads the port of one inbound listener out of what `/configs` reports.
type Shown = fn(&Configs) -> u16;

/// The listeners `yaml` opens; none for a config that does not parse, which the app never wrote.
pub(super) fn of(yaml: &str) -> Vec<Listener> {
    runtime::listeners(yaml).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read the listeners of a config");
        Vec::new()
    })
}

/// Check that the core behind `client` opened each inbound port of `next`, the config it just
/// loaded, that is not in `running`, the one it ran before; `Err` names those it did not open.
///
/// A listener `running` has as well is left alone by the reload, so one the core never opened,
/// such as a TProxy port without the rights for it, does not hold up every later change. Only the
/// inbound ports show in `/configs`; the DNS server and the `listeners` list are not checked.
pub(super) async fn opened(
    client: &Client,
    running: &[Listener],
    next: &[Listener],
) -> Result<(), SessionError> {
    let moved: Vec<(&Listener, Shown)> = next
        .iter()
        .filter(|listener| !running.contains(listener))
        .filter_map(|listener| {
            let shown: Shown = match listener.key {
                ListenerKey::MixedPort => |configs| configs.mixed_port,
                ListenerKey::Port => |configs| configs.port,
                ListenerKey::SocksPort => |configs| configs.socks_port,
                ListenerKey::RedirPort => |configs| configs.redir_port,
                ListenerKey::TproxyPort => |configs| configs.tproxy_port,
                ListenerKey::ExternalController | ListenerKey::Dns | ListenerKey::Listener(_) => {
                    return None;
                }
            };
            Some((listener, shown))
        })
        .collect();
    let configs = match moved.as_slice() {
        [] => return Ok(()),
        [_, ..] => client.configs().await?,
    };
    let closed: Vec<String> = moved
        .into_iter()
        .filter(|(listener, shown)| shown(&configs) != listener.address.port())
        .map(|(listener, _)| format!("{} {}", listener.key, listener.address.port()))
        .collect();
    match closed.as_slice() {
        [] => Ok(()),
        [_, ..] => Err(SessionError::NotListening(closed.join(", "))),
    }
}
