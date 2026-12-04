//! The listeners and the TUN device a config reload opens.
//!
//! mihomo only logs a listener it could not open, answers the reload as a success and runs on
//! without it. A mixed port moved onto a port another program holds leaves the core with no mixed
//! port at all, and with it the system proxy and the app's checks. So the ports a new config opens
//! that the running core does not hold already are bound once before the reload, as before a
//! start (`supervisor::preflight`), and afterwards the core's `/configs` has to show every inbound
//! port the reload opened or moved, before the config counts as one that works.
//!
//! TUN is the same: a core without the rights to open the device logs it, takes the rest of the
//! config and shows `tun.enable` off. Its stack is not checked: `/configs` shows the stack the
//! config names whether the device opened or not.

use mihomo_client::{Client, Configs};
use serde_yaml_ng::Value;

use super::SessionError;
use crate::runtime::{self, Listener, ListenerKey};

/// Reads the port of one inbound listener out of what `/configs` reports.
type Shown = fn(&Configs) -> u16;

/// What a config opens for connections to come in on.
#[derive(Debug, Default)]
pub(super) struct Inbound {
    pub(super) listeners: Vec<Listener>,
    /// The `tun` section, when it turns TUN on.
    tun: Option<Value>,
}

/// What `yaml` opens; nothing for a config that does not parse, which the app never wrote.
pub(super) fn of(yaml: &str) -> Inbound {
    let listeners = runtime::listeners(yaml).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read the listeners of a config");
        Vec::new()
    });
    let tun = serde_yaml_ng::from_str::<Value>(yaml)
        .ok()
        .and_then(|config| config.get("tun").cloned())
        .filter(|tun| tun.get("enable").and_then(Value::as_bool) == Some(true));
    Inbound { listeners, tun }
}

/// Check that the core behind `client` opened what `next`, the config it just loaded, opens and
/// `running`, the one it ran before, did not: each inbound port, and TUN where `next` turns it on
/// or changes it. `Err` names those it did not open.
///
/// A listener or a TUN section `running` has as well is left alone by the reload, so one the core
/// never opened, such as a TProxy port or TUN without the rights for it, does not hold up every
/// later change. Only the inbound ports and TUN show in `/configs`; the DNS server and the
/// `listeners` list are not checked.
pub(super) async fn opened(
    client: &Client,
    running: &Inbound,
    next: &Inbound,
) -> Result<(), SessionError> {
    let moved: Vec<(&Listener, Shown)> = next
        .listeners
        .iter()
        .filter(|listener| !running.listeners.contains(listener))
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
    let tun = next
        .tun
        .as_ref()
        .filter(|tun| running.tun.as_ref() != Some(*tun));
    let configs = match (moved.as_slice(), tun) {
        ([], None) => return Ok(()),
        ([_, ..], _) | ([], Some(_)) => client.configs().await?,
    };
    let closed: Vec<String> = moved
        .into_iter()
        .filter(|(listener, shown)| shown(&configs) != listener.address.port())
        .map(|(listener, _)| format!("{} {}", listener.key, listener.address.port()))
        .chain(
            tun.filter(|_| !configs.tun.enable)
                .map(|_| "the TUN device".to_owned()),
        )
        .collect();
    match closed.as_slice() {
        [] => Ok(()),
        [_, ..] => Err(SessionError::NotListening(closed.join(", "))),
    }
}
