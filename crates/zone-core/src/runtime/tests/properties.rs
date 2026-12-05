//! Properties of the runtime config as the rest of the app relies on it: the controller the app
//! reaches the core on, the route unlock checks take, and the ports the preflight checks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::*;
use crate::{
    runtime::listeners::{Listener, Transport},
    settings::{AttachEndpoint, ConfigDelivery, CoreSource},
};

/// Every kind of core source. HTTP endpoints have a host, and a port or the scheme's default.
fn source() -> impl Strategy<Value = CoreSource> {
    let delivery = prop_oneof![
        Just(ConfigDelivery::Payload),
        Just(ConfigDelivery::SharedDir {
            path: "/var/lib/zone-shared".into()
        }),
    ];
    let http = (
        select(vec!["127.0.0.1", "localhost", "[::1]", "10.1.2.3"]),
        proptest::option::of(1..=u16::MAX),
        proptest::option::of("[a-z0-9]{0,6}"),
    )
        .prop_map(|(host, port, secret)| AttachEndpoint::Http {
            url: match port {
                Some(port) => format!("http://{host}:{port}"),
                None => format!("http://{host}"),
            },
            secret,
        });
    let unix = "[a-z]{1,8}".prop_map(|name| AttachEndpoint::Unix {
        path: format!("/run/{name}/mihomo.sock").into(),
    });
    prop_oneof![
        Just(CoreSource::Managed { binary: None }),
        (prop_oneof![unix, http], delivery)
            .prop_map(|(endpoint, delivery)| CoreSource::Attach { endpoint, delivery }),
    ]
}

/// A named entry of `proxy-groups` or `listeners`; the app's own name comes up often.
fn named_entry() -> impl Strategy<Value = Value> {
    (select(vec!["a", "b", UNLOCK_GROUP]), any::<u8>()).prop_map(|(name, mark)| {
        Value::Mapping(Mapping::from_iter([
            (Value::from("name"), Value::from(name)),
            (Value::from("mark"), Value::from(mark)),
        ]))
    })
}

/// Which of a section's entries [`entries`] returns.
#[derive(Debug, Clone, Copy)]
enum Keep {
    /// The entries with the name asked for.
    Named,
    /// Every other entry.
    Others,
}

/// `config`'s entries at `key` that `keep` asks for, by whether their `name` is `name`.
fn entries(config: &Mapping, key: &str, name: &str, keep: Keep) -> Vec<Value> {
    config
        .get(key)
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter(|entry| {
            let named = entry.get("name") == Some(&Value::from(name));
            match keep {
                Keep::Named => named,
                Keep::Others => !named,
            }
        })
        .cloned()
        .collect()
}

proptest! {
    #![proptest_config(cases())]

    /// The config handed to a core keeps the controller the app talks to it on: reloading it
    /// must not move the controller away and cut the app off.
    #[test]
    fn the_config_keeps_the_controller_the_app_reaches_the_core_on(
        profile in mapping(),
        overrides in mapping(),
        remove in vec(key(), 0..4),
        core in core_settings(),
        source in source(),
    ) {
        let core = CoreSettings { source, ..core };
        let overlay = Overlay { overrides, remove, ..Overlay::default() };
        let yaml = build(&serde_yaml_ng::to_string(&profile).unwrap(), &overlay, &core, &paths()).unwrap();
        let built: Mapping = serde_yaml_ng::from_str(&yaml).unwrap();
        let reached: Vec<(&str, Option<Value>)> = match &core.source {
            CoreSource::Managed { .. } => vec![(
                "external-controller-unix",
                Some(Value::from(paths().controller_socket().to_string_lossy().into_owned())),
            )],
            CoreSource::Attach { endpoint: AttachEndpoint::Unix { path }, .. } => vec![(
                "external-controller-unix",
                Some(Value::from(path.to_string_lossy().into_owned())),
            )],
            CoreSource::Attach { endpoint: AttachEndpoint::Http { url, secret }, .. } => {
                let url = url::Url::parse(url).unwrap();
                vec![
                    (
                        "external-controller",
                        Some(Value::from(format!(
                            "{}:{}",
                            url.host_str().unwrap(),
                            url.port_or_known_default().unwrap()
                        ))),
                    ),
                    // The client sends this secret, so the core must expect exactly it.
                    ("secret", secret.clone().filter(|secret| !secret.is_empty()).map(Value::from)),
                ]
            }
        };
        prop_assert_eq!(
            reached.iter().map(|(key, _)| (*key, built.get(*key).cloned())).collect::<Vec<_>>(),
            reached
        );
    }

    /// Unlock checks reach the chosen node through one group and one listener of the app's own,
    /// whatever groups and listeners the profile has, also under the app's names; the profile's
    /// others stay as they were, in their order.
    #[test]
    fn unlock_checks_get_one_route_and_the_profiles_own_stay(
        profile in mapping(),
        groups in vec(prop_oneof![3 => named_entry(), 1 => value()], 0..5),
        listeners in proptest::option::of(vec(prop_oneof![3 => named_entry(), 1 => value()], 0..5)),
        unlock_port in 1..=u16::MAX,
    ) {
        let mut profile = profile;
        profile.insert(Value::from("proxy-groups"), Value::Sequence(groups));
        profile.insert(
            Value::from("listeners"),
            listeners.map_or(Value::Null, Value::Sequence),
        );
        let core = CoreSettings { unlock_port, ..CoreSettings::default() };
        let yaml = build(&serde_yaml_ng::to_string(&profile).unwrap(), &Overlay::default(), &core, &paths()).unwrap();
        let built: Mapping = serde_yaml_ng::from_str(&yaml).unwrap();
        let group: Value = serde_yaml_ng::from_str(&format!(
            "{{name: {UNLOCK_GROUP}, type: select, include-all: true, hidden: true}}"
        )).unwrap();
        let listener: Value = serde_yaml_ng::from_str(&format!(
            "{{name: {UNLOCK_GROUP}, type: mixed, listen: 127.0.0.1, port: {unlock_port}, proxy: {UNLOCK_GROUP}, users: []}}"
        )).unwrap();
        prop_assert_eq!(
            ["proxy-groups", "listeners"].map(|key| (
                entries(&built, key, UNLOCK_GROUP, Keep::Named),
                entries(&built, key, UNLOCK_GROUP, Keep::Others),
            )),
            [
                (vec![group], entries(&profile, "proxy-groups", UNLOCK_GROUP, Keep::Others)),
                (vec![listener], entries(&profile, "listeners", UNLOCK_GROUP, Keep::Others)),
            ]
        );
    }

    /// The preflight sees every listener the app puts in the config itself: the mixed port, the
    /// unlock checks' listener and the TCP controller.
    #[test]
    fn the_preflight_checks_every_listener_the_app_adds(
        profile in mapping(),
        core in core_settings(),
        unlock_port in 1..=u16::MAX,
        // Addresses that read back as written; `any::<SocketAddr>()` has IPv6 flow labels.
        tcp in proptest::option::of((
            select(vec![IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST), IpAddr::V4(Ipv4Addr::UNSPECIFIED)]),
            any::<u16>(),
        )),
    ) {
        let core = CoreSettings {
            unlock_port,
            controller: ControllerSettings {
                tcp: tcp.map(|(ip, port)| SocketAddr::new(ip, port)),
                ..core.controller.clone()
            },
            ..core
        };
        let yaml = build(&serde_yaml_ng::to_string(&profile).unwrap(), &Overlay::default(), &core, &paths()).unwrap();
        let checked = listeners(&yaml).unwrap();
        let inbound = match core.allow_lan {
            true => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            false => IpAddr::V4(Ipv4Addr::LOCALHOST),
        };
        let added = [
            (core.mixed_port != 0).then(|| Listener {
                key: ListenerKey::MixedPort,
                address: SocketAddr::new(inbound, core.mixed_port),
                transports: &[Transport::Tcp, Transport::Udp],
            }),
            core.controller.tcp.filter(|address| address.port() != 0).map(|address| Listener {
                key: ListenerKey::ExternalController,
                address,
                transports: &[Transport::Tcp],
            }),
            Some(Listener {
                key: ListenerKey::Listener(UNLOCK_GROUP.to_owned()),
                address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), unlock_port),
                transports: &[Transport::Tcp, Transport::Udp],
            }),
        ];
        let added: Vec<Listener> = added.into_iter().flatten().collect();
        prop_assert_eq!(
            added.iter().filter(|listener| checked.contains(listener)).cloned().collect::<Vec<_>>(),
            added
        );
    }
}
