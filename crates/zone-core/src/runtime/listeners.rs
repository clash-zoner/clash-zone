//! The TCP addresses a runtime config makes mihomo listen on, so that a taken port is reported
//! before the core starts instead of being logged by a core that runs without that listener.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};

use serde_yaml_ng::Value;

/// Inbound port keys at the top level of a config, with the listener each opens.
const INBOUND_PORTS: [(&str, ListenerKey); 5] = [
    ("mixed-port", ListenerKey::MixedPort),
    ("port", ListenerKey::Port),
    ("socks-port", ListenerKey::SocksPort),
    ("redir-port", ListenerKey::RedirPort),
    ("tproxy-port", ListenerKey::TproxyPort),
];

/// What in the config asks for a listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ListenerKey {
    MixedPort,
    Port,
    SocksPort,
    RedirPort,
    TproxyPort,
    ExternalController,
    /// An entry of the `listeners` list, by its `name`.
    Listener(String),
}

impl fmt::Display for ListenerKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MixedPort => formatter.write_str("mixed-port"),
            Self::Port => formatter.write_str("port"),
            Self::SocksPort => formatter.write_str("socks-port"),
            Self::RedirPort => formatter.write_str("redir-port"),
            Self::TproxyPort => formatter.write_str("tproxy-port"),
            Self::ExternalController => formatter.write_str("external-controller"),
            Self::Listener(name) => write!(formatter, "listener {name}"),
        }
    }
}

/// One TCP address mihomo binds for `key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listener {
    pub key: ListenerKey,
    pub address: SocketAddr,
}

/// The TCP listeners `yaml` opens: the inbound ports, the TCP controller and the `listeners`
/// list. Ports that are 0 or absent open nothing.
///
/// The addresses are the ones mihomo picks:
/// - inbound ports listen on 127.0.0.1, or with `allow-lan` on `bind-address`, whose default
///   `*` means every interface;
/// - `external-controller` as written, `:port` meaning every interface; a host name is skipped;
/// - a `listeners` entry on its `listen`, every interface when it has none.
///
/// Every interface is `0.0.0.0`, which any host can bind. mihomo binds `[::]` there, which on a
/// dual-stack host also needs the port free on IPv6, so the preflight checks `[::]` as well.
pub(crate) fn listeners(yaml: &str) -> Result<Vec<Listener>, serde_yaml_ng::Error> {
    let config = serde_yaml_ng::from_str::<Value>(yaml)?;
    let every = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    let ip = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .and_then(|text| text.parse::<IpAddr>().ok())
    };
    let inbound = match config.get("allow-lan").and_then(Value::as_bool) {
        Some(true) => ip(config.get("bind-address")).unwrap_or(every),
        Some(false) | None => IpAddr::V4(Ipv4Addr::LOCALHOST),
    };
    let ports = INBOUND_PORTS.into_iter().filter_map(|(name, key)| {
        port(config.get(name)?).map(|port| Listener {
            key,
            address: SocketAddr::new(inbound, port),
        })
    });
    let controller = config
        .get("external-controller")
        .and_then(Value::as_str)
        .and_then(|address| {
            address.parse::<SocketAddr>().ok().or_else(|| {
                address
                    .strip_prefix(':')?
                    .parse::<u16>()
                    .ok()
                    .map(|port| SocketAddr::new(every, port))
            })
        })
        .filter(|address| address.port() != 0)
        .map(|address| Listener {
            key: ListenerKey::ExternalController,
            address,
        });
    let listed = config
        .get("listeners")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(Listener {
                key: ListenerKey::Listener(entry.get("name")?.as_str()?.to_owned()),
                address: SocketAddr::new(
                    ip(entry.get("listen")).unwrap_or(every),
                    port(entry.get("port")?)?,
                ),
            })
        });
    Ok(ports.chain(controller).chain(listed).collect())
}

/// A port written as a number or as a numeric string; `None` for 0, a range or a list.
fn port(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|number| u16::try_from(number).ok())
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|port| *port != 0)
}

#[cfg(test)]
mod tests {
    use super::{Listener, ListenerKey, listeners};

    fn listener(key: ListenerKey, address: &str) -> Listener {
        Listener {
            key,
            address: address.parse().unwrap(),
        }
    }

    #[test]
    fn inbound_ports_stay_on_loopback_without_lan_access() {
        assert_eq!(
            listeners(
                "mixed-port: 7890\nport: 0\nsocks-port: 7891\nexternal-controller: 127.0.0.1:9090\n"
            )
            .unwrap(),
            vec![
                listener(ListenerKey::MixedPort, "127.0.0.1:7890"),
                listener(ListenerKey::SocksPort, "127.0.0.1:7891"),
                listener(ListenerKey::ExternalController, "127.0.0.1:9090"),
            ]
        );
    }

    #[test]
    fn lan_access_and_listeners_bind_wider_addresses() {
        assert_eq!(
            listeners(
                "mixed-port: 7890
allow-lan: true
external-controller: ':9090'
listeners:
  - { name: extra, type: socks, port: 1080 }
  - { name: lan, type: http, port: '8080', listen: 192.168.1.2 }
  - { name: tun-in, type: tun }
"
            )
            .unwrap(),
            vec![
                listener(ListenerKey::MixedPort, "0.0.0.0:7890"),
                listener(ListenerKey::ExternalController, "0.0.0.0:9090"),
                listener(ListenerKey::Listener("extra".into()), "0.0.0.0:1080"),
                listener(ListenerKey::Listener("lan".into()), "192.168.1.2:8080"),
            ]
        );
    }

    #[test]
    fn lan_access_honours_the_bind_address() {
        assert_eq!(
            listeners("mixed-port: 7890\nallow-lan: true\nbind-address: 127.0.0.2\n").unwrap(),
            vec![listener(ListenerKey::MixedPort, "127.0.0.2:7890")]
        );
    }
}
