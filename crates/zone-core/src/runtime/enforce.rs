use mihomo_client::Mode;
use serde_yaml_ng::{Mapping, Value};

use crate::{overlay::Overlay, paths::AppPaths, settings::CoreSettings};

/// The keys the app owns, as an overlay applied after the user's so that it always wins.
///
/// - `external-controller-unix` is the app's own socket, the way it talks to a managed core.
/// - `external-controller` is the optional TCP controller for dashboards: set from the settings,
///   removed otherwise, and `secret` likewise. A profile must not be able to open a network
///   controller by itself, so `external-controller-tls` is always removed.
/// - `mixed-port`, `allow-lan`, `mode`, `log-level` and `ipv6` come straight from the settings.
/// - `tun` merges the settings' keys over whatever else the profile configures there (`device`,
///   `mtu`, `strict-route`, ...).
pub(super) fn enforced(core: &CoreSettings, paths: &AppPaths) -> Overlay {
    let tun = &core.tun;
    let optional = [
        (
            "external-controller",
            core.controller
                .tcp
                .map(|addr| Value::from(addr.to_string())),
        ),
        (
            "secret",
            core.controller
                .secret
                .as_deref()
                .filter(|secret| !secret.is_empty())
                .map(Value::from),
        ),
    ];
    let removed = optional
        .iter()
        .filter(|(_, value)| value.is_none())
        .map(|(key, _)| *key);
    let set = [
        (
            "external-controller-unix",
            Value::from(paths.controller_socket().to_string_lossy().into_owned()),
        ),
        ("mixed-port", Value::from(core.mixed_port)),
        ("allow-lan", Value::from(core.allow_lan)),
        (
            "mode",
            Value::from(match core.mode {
                Mode::Rule => "rule",
                Mode::Global => "global",
                Mode::Direct => "direct",
            }),
        ),
        ("log-level", Value::from(core.log_level.as_str())),
        ("ipv6", Value::from(core.ipv6)),
        (
            "tun",
            Value::Mapping(
                [
                    ("enable", Value::from(tun.enable)),
                    ("stack", Value::from(tun.stack.as_str())),
                    ("auto-route", Value::from(tun.auto_route)),
                    (
                        "auto-detect-interface",
                        Value::from(tun.auto_detect_interface),
                    ),
                    (
                        "dns-hijack",
                        Value::Sequence(tun.dns_hijack.iter().cloned().map(Value::from).collect()),
                    ),
                ]
                .into_iter()
                .map(|(key, value)| (Value::from(key), value))
                .collect::<Mapping>(),
            ),
        ),
    ];
    Overlay {
        overrides: set
            .into_iter()
            .chain(
                optional
                    .iter()
                    .cloned()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .map(|(key, value)| (Value::from(key), value))
            .collect(),
        remove: ["external-controller-tls"]
            .into_iter()
            .chain(removed)
            .map(String::from)
            .collect(),
        ..Overlay::default()
    }
}
