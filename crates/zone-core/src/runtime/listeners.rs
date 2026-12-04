//! The addresses a runtime config makes mihomo listen on, so that a taken port is reported before
//! the core starts instead of being logged by a core that runs without that listener.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};

use serde_yaml_ng::Value;

/// A transport mihomo binds a listener's port on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transport {
    Tcp,
    Udp,
}

const TCP: &[Transport] = &[Transport::Tcp];
const UDP: &[Transport] = &[Transport::Udp];
const TCP_AND_UDP: &[Transport] = &[Transport::Tcp, Transport::Udp];

/// Inbound port keys at the top level of a config, with the listener each opens and its
/// transports. The mixed and SOCKS ports also take UDP, for SOCKS's UDP relay, and mihomo opens
/// neither half of a mixed port when its UDP port is taken. TProxy takes both by design; `port`
/// (HTTP) and `redir-port` are TCP only.
const INBOUND_PORTS: [(&str, ListenerKey, &[Transport]); 5] = [
    ("mixed-port", ListenerKey::MixedPort, TCP_AND_UDP),
    ("port", ListenerKey::Port, TCP),
    ("socks-port", ListenerKey::SocksPort, TCP_AND_UDP),
    ("redir-port", ListenerKey::RedirPort, TCP),
    ("tproxy-port", ListenerKey::TproxyPort, TCP_AND_UDP),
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
    /// The DNS server, `dns.listen`.
    Dns,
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
            Self::Dns => formatter.write_str("dns.listen"),
            Self::Listener(name) => write!(formatter, "listener {name}"),
        }
    }
}

/// One address mihomo binds for `key`, on each of `transports`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listener {
    pub key: ListenerKey,
    pub address: SocketAddr,
    pub transports: &'static [Transport],
}

/// The listeners `yaml` opens: the inbound ports, the TCP controller, the DNS server and the
/// `listeners` list. Ports that are 0 or absent open nothing.
///
/// The addresses are the ones mihomo picks:
/// - inbound ports listen on 127.0.0.1, or with `allow-lan` on `bind-address`, whose default
///   `*` means every interface;
/// - `external-controller` and `dns.listen` as written, `:port` meaning every interface; a host
///   name is skipped. The DNS server listens only while `dns.enable` is on, on TCP and UDP;
/// - a `listeners` entry on its `listen`, every interface when it has none. `socks` and `mixed`
///   entries also take UDP unless `udp: false`, like `tproxy` ones, and a `tunnel` takes the
///   transports its `network` names.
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
    // `host:port`, or `:port` for every interface.
    let written = |value: Option<&Value>| {
        value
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
    };
    let inbound = match config.get("allow-lan").and_then(Value::as_bool) {
        Some(true) => ip(config.get("bind-address")).unwrap_or(every),
        Some(false) | None => IpAddr::V4(Ipv4Addr::LOCALHOST),
    };
    let ports = INBOUND_PORTS
        .into_iter()
        .filter_map(|(name, key, transports)| {
            port(config.get(name)?).map(|port| Listener {
                key,
                address: SocketAddr::new(inbound, port),
                transports,
            })
        });
    let controller = written(config.get("external-controller")).map(|address| Listener {
        key: ListenerKey::ExternalController,
        address,
        transports: TCP,
    });
    let dns = config
        .get("dns")
        .and_then(|dns| match dns.get("enable").and_then(Value::as_bool) {
            Some(true) => written(dns.get("listen")).map(|address| Listener {
                key: ListenerKey::Dns,
                address,
                transports: TCP_AND_UDP,
            }),
            Some(false) | None => None,
        });
    let listed = config
        .get("listeners")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let kind = entry.get("type").and_then(Value::as_str);
            let names = |network: &str| {
                entry
                    .get("network")
                    .and_then(Value::as_sequence)
                    .is_some_and(|names| names.iter().any(|name| name.as_str() == Some(network)))
            };
            let transports = match (kind, entry.get("udp").and_then(Value::as_bool)) {
                (Some("socks" | "mixed" | "tproxy"), Some(false)) => TCP,
                (Some("socks" | "mixed" | "tproxy"), Some(true) | None) => TCP_AND_UDP,
                (Some("tunnel"), _) => match (names("tcp"), names("udp")) {
                    (true, true) => TCP_AND_UDP,
                    (false, true) => UDP,
                    (true, false) | (false, false) => TCP,
                },
                (Some(_) | None, _) => TCP,
            };
            Some(Listener {
                key: ListenerKey::Listener(entry.get("name")?.as_str()?.to_owned()),
                address: SocketAddr::new(
                    ip(entry.get("listen")).unwrap_or(every),
                    port(entry.get("port")?)?,
                ),
                transports,
            })
        });
    Ok(ports.chain(controller).chain(dns).chain(listed).collect())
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
    use super::{Listener, ListenerKey, TCP, TCP_AND_UDP, Transport, UDP, listeners};

    fn listener(key: ListenerKey, address: &str, transports: &'static [Transport]) -> Listener {
        Listener {
            key,
            address: address.parse().unwrap(),
            transports,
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
                listener(ListenerKey::MixedPort, "127.0.0.1:7890", TCP_AND_UDP),
                listener(ListenerKey::SocksPort, "127.0.0.1:7891", TCP_AND_UDP),
                listener(ListenerKey::ExternalController, "127.0.0.1:9090", TCP),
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
                listener(ListenerKey::MixedPort, "0.0.0.0:7890", TCP_AND_UDP),
                listener(ListenerKey::ExternalController, "0.0.0.0:9090", TCP),
                listener(
                    ListenerKey::Listener("extra".into()),
                    "0.0.0.0:1080",
                    TCP_AND_UDP
                ),
                listener(ListenerKey::Listener("lan".into()), "192.168.1.2:8080", TCP),
            ]
        );
    }

    #[test]
    fn lan_access_honours_the_bind_address() {
        assert_eq!(
            listeners("mixed-port: 7890\nallow-lan: true\nbind-address: 127.0.0.2\n").unwrap(),
            vec![listener(
                ListenerKey::MixedPort,
                "127.0.0.2:7890",
                TCP_AND_UDP
            )]
        );
    }

    /// As mihomo 1.19 binds them, seen in `/proc/net/{tcp,udp}{,6}`.
    #[test]
    fn the_dns_server_and_listeners_take_the_transports_mihomo_binds() {
        assert_eq!(
            listeners(
                "dns: {enable: true, listen: ':1053'}
listeners:
  - { name: m, type: mixed, port: 1, udp: false }
  - { name: u, type: tunnel, port: 2, network: [udp], target: 127.0.0.1:9 }
  - { name: t, type: tunnel, port: 3, network: [tcp, udp], target: 127.0.0.1:9 }
"
            )
            .unwrap(),
            vec![
                listener(ListenerKey::Dns, "0.0.0.0:1053", TCP_AND_UDP),
                listener(ListenerKey::Listener("m".into()), "0.0.0.0:1", TCP),
                listener(ListenerKey::Listener("u".into()), "0.0.0.0:2", UDP),
                listener(ListenerKey::Listener("t".into()), "0.0.0.0:3", TCP_AND_UDP),
            ]
        );
        // A DNS server that is off listens nowhere.
        assert_eq!(
            listeners("dns: {enable: false, listen: '127.0.0.1:1053'}\n").unwrap(),
            vec![]
        );
    }
}
