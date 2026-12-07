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

#[cfg(test)]
mod tests {
    use mihomo_client::{Client, Endpoint};

    use super::{of, opened};
    use crate::fake_http::{FakeResponse, FakeServer};

    /// A config that opens nothing, and ones that turn TUN on with two stacks.
    const OFF: &str = "mixed-port: 0\n";
    const ON: &str = "tun:\n  enable: true\n  stack: system\n";
    const ON_GVISOR: &str = "tun:\n  enable: true\n  stack: gvisor\n";

    /// Check a reload from `running` to `next` on a core whose `/configs` shows TUN as `shown`;
    /// returns what the check came to and how many requests it sent.
    async fn check(running: &str, next: &str, shown: bool) -> (Result<(), String>, usize) {
        let server = FakeServer::start(move |request| {
            match (request.method.as_str(), request.target.as_str()) {
                ("GET", "/configs") => FakeResponse::new(
                    200,
                    format!(r#"{{"mode":"rule","log-level":"info","tun":{{"enable":{shown}}}}}"#),
                ),
                (_, _) => FakeResponse::new(404, ""),
            }
        })
        .await;
        let client = Client::new(Endpoint::Http {
            base: server.url("").parse().unwrap(),
            secret: None,
        })
        .unwrap();
        let outcome = opened(&client, &of(running), &of(next))
            .await
            .map_err(|error| error.to_string());
        (outcome, server.requests().len())
    }

    #[tokio::test]
    async fn tun_a_reload_turns_on_or_changes_has_to_show_as_on() {
        let not_open = || Err("the core did not open the TUN device; its log says why".to_owned());
        assert_eq!(
            [
                check(OFF, ON, true).await,
                check(OFF, ON, false).await,
                check(ON, ON_GVISOR, false).await,
                // The running config had it already: the reload leaves it as it is.
                check(ON, ON, false).await,
                check(ON, OFF, false).await,
            ],
            [
                (Ok(()), 1),
                (not_open(), 1),
                (not_open(), 1),
                (Ok(()), 0),
                (Ok(()), 0),
            ]
        );
    }
}
